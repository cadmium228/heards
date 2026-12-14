//! OpenAI Responses API: сообщения, вызовы функций и потоковые события.

use std::collections::{BTreeMap, HashSet};

use futures_util::StreamExt;
use serde_json::{json, Value};

use super::{
    arguments_string, failure, with_custom_headers, with_detail, ChatMessage, Http, LlmError,
    LlmRequest, Role, StreamItem, ToolAccumulator, ToolCall, Usage,
};
use crate::{
    downloader::read_limited,
    net::{SseDecoder, SseEvent},
    util::CancelFlag,
};

fn input_items(messages: &[ChatMessage]) -> Vec<Value> {
    let mut input = Vec::new();
    for message in messages {
        if message.role == Role::Tool {
            input.push(json!({
                "type": "function_call_output",
                "call_id": message.tool_call_id,
                "output": message.content,
            }));
            continue;
        }
        if message.tool_calls.is_empty() || !message.content.trim().is_empty() {
            input.push(json!({ "role": message.role, "content": message.content }));
        }
        for call in &message.tool_calls {
            input.push(json!({
                "type": "function_call",
                "call_id": call.id,
                "name": call.name,
                "arguments": call.arguments,
            }));
        }
    }
    input
}

fn request_body(request: &LlmRequest) -> Value {
    let mut body = json!({
        "model": request.model.trim(),
        "input": input_items(&request.messages),
        "stream": request.stream,
    });
    if !request.tools.is_empty() {
        body["tools"] = Value::Array(
            request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                        "strict": false,
                    })
                })
                .collect(),
        );
    }
    if let Some(value) = request.temperature {
        body["temperature"] = super::number(value);
    }
    if let Some(value) = request.top_p {
        body["top_p"] = super::number(value);
    }
    if let Some(value) = request.max_tokens {
        body["max_output_tokens"] = json!(value);
    }
    if let Some(effort) = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body["reasoning"] = json!({ "effort": effort });
    }
    body
}

fn usage_of(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?;
    let count = |key: &str| {
        usage
            .get(key)
            .and_then(Value::as_u64)
            .map(|v| v.min(u32::MAX as u64) as u32)
    };
    Some(Usage {
        input_tokens: count("input_tokens")?,
        output_tokens: count("output_tokens").unwrap_or(0),
    })
}

fn check_error(value: &Value, kind: &str) -> Result<(), LlmError> {
    let response = value.get("response").unwrap_or(value);
    let error = response
        .get("error")
        .filter(|error| !error.is_null())
        .or_else(|| value.get("error").filter(|error| !error.is_null()));
    let status = response["status"].as_str().unwrap_or_default();
    if error.is_some()
        || matches!(
            kind,
            "error" | "response.failed" | "response.incomplete" | "response.cancelled"
        )
        || matches!(status, "failed" | "incomplete" | "cancelled")
    {
        let detail = error
            .and_then(|error| error["message"].as_str().or_else(|| error.as_str()))
            .or_else(|| {
                response
                    .pointer("/incomplete_details/reason")
                    .and_then(Value::as_str)
            })
            .or_else(|| response["message"].as_str())
            .or_else(|| value["message"].as_str())
            .unwrap_or(if status.is_empty() { kind } else { status });
        return Err(with_detail("Провайдер вернул ошибку:", detail));
    }
    Ok(())
}

#[derive(Default)]
struct Output {
    calls: BTreeMap<u64, ToolCall>,
    emitted: HashSet<(u64, u64, bool)>,
}

impl Output {
    fn text(
        &mut self,
        index: (u64, u64),
        text: &Value,
        delta: bool,
        reasoning: bool,
        on_item: &mut (dyn FnMut(StreamItem) + Send),
    ) {
        let Some(text) = text.as_str().filter(|text| !text.is_empty()) else {
            return;
        };
        // События done и completed повторяют уже переданные части целиком.
        if self.emitted.insert((index.0, index.1, reasoning)) || delta {
            on_item(if reasoning {
                StreamItem::Reasoning(text.to_string())
            } else {
                StreamItem::Text(text.to_string())
            });
        }
    }

    fn item(&mut self, index: u64, item: &Value, on_item: &mut (dyn FnMut(StreamItem) + Send)) {
        match item["type"].as_str() {
            Some("function_call") => {
                let call = self.calls.entry(index).or_default();
                if let Some(id) = item["call_id"].as_str().filter(|id| !id.is_empty()) {
                    call.id = id.to_string();
                } else if call.id.is_empty() {
                    call.id = item["id"].as_str().unwrap_or_default().to_string();
                }
                if let Some(name) = item["name"].as_str() {
                    call.name = name.to_string();
                }
                if let Some(args) = item.get("arguments").filter(|v| !v.is_null() && *v != "") {
                    call.arguments = arguments_string(Some(args));
                }
            }
            Some("message" | "reasoning") => {
                let reasoning = item["type"] == "reasoning";
                let parts = if reasoning {
                    &item["summary"]
                } else {
                    &item["content"]
                };
                for (position, part) in parts.as_array().into_iter().flatten().enumerate() {
                    let text = match part["type"].as_str() {
                        Some("output_text" | "summary_text") => &part["text"],
                        Some("refusal") => &part["refusal"],
                        _ => continue,
                    };
                    self.text((index, position as u64), text, false, reasoning, on_item);
                }
            }
            _ => {}
        }
    }

    fn response(&mut self, value: &Value, on_item: &mut (dyn FnMut(StreamItem) + Send)) {
        if let Some(usage) = usage_of(value) {
            on_item(StreamItem::Usage(usage));
        }
        if let Some(items) = value["output"].as_array() {
            for (index, item) in items.iter().enumerate() {
                self.item(index as u64, item, on_item);
            }
        }
        if self.emitted.iter().all(|&(_, _, reasoning)| reasoning) {
            self.text((0, 0), &value["output_text"], false, false, on_item);
        }
    }

    fn handle_event(
        &mut self,
        event: &SseEvent,
        on_item: &mut (dyn FnMut(StreamItem) + Send),
    ) -> Result<bool, LlmError> {
        match event.data.trim() {
            "[DONE]" => return Ok(true),
            "" => return Ok(false),
            _ => {}
        }
        let value: Value = serde_json::from_str(&event.data).map_err(|error| {
            with_detail(
                "Провайдер прислал в потоке фрагмент не в формате JSON:",
                error,
            )
        })?;
        let kind = value["type"].as_str().unwrap_or(&event.event);
        check_error(&value, kind)?;
        let index = value["output_index"].as_u64().unwrap_or(0);
        match kind {
            "response.output_text.delta"
            | "response.output_text.done"
            | "response.refusal.delta"
            | "response.refusal.done"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_summary_text.done" => {
                let part = value["content_index"]
                    .as_u64()
                    .or_else(|| value["summary_index"].as_u64())
                    .unwrap_or(0);
                let delta = kind.ends_with(".delta");
                let text = if delta {
                    &value["delta"]
                } else if kind == "response.refusal.done" {
                    &value["refusal"]
                } else {
                    &value["text"]
                };
                self.text(
                    (index, part),
                    text,
                    delta,
                    kind.starts_with("response.reasoning"),
                    on_item,
                );
            }
            "response.output_item.added" | "response.output_item.done" => {
                self.item(index, &value["item"], on_item);
            }
            "response.function_call_arguments.delta" => {
                if let Some(delta) = value["delta"].as_str() {
                    self.calls
                        .entry(index)
                        .or_default()
                        .arguments
                        .push_str(delta);
                }
            }
            "response.function_call_arguments.done" => {
                if let Some(arguments) = value.get("arguments") {
                    self.calls.entry(index).or_default().arguments =
                        arguments_string(Some(arguments));
                }
            }
            "response.completed" => {
                self.response(value.get("response").unwrap_or(&value), on_item);
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn finish(self) -> Vec<ToolCall> {
        ToolAccumulator {
            calls: self.calls.into_values().collect(),
        }
        .finish()
    }
}

async fn parse_stream(
    response: reqwest::Response,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let mut decoder = SseDecoder::new();
    let mut output = Output::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.is_cancelled() {
            return Ok(Vec::new());
        }
        for event in decoder.push(&chunk?) {
            if output.handle_event(&event, on_item)? {
                return Ok(output.finish());
            }
        }
    }
    for event in decoder.finish() {
        if output.handle_event(&event, on_item)? {
            break;
        }
    }
    Ok(output.finish())
}

async fn parse_once(
    response: reqwest::Response,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let body = read_limited(response, 64 << 20)
        .await
        .map_err(|message| LlmError {
            message,
            status: None,
        })?;
    parse_body(&body, on_item)
}

fn parse_body(
    body: &[u8],
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|error| with_detail("Провайдер прислал ответ не в формате JSON.", error))?;
    let kind = value["type"].as_str().unwrap_or_default();
    check_error(&value, kind)?;
    let mut output = Output::default();
    output.response(&value, on_item);
    Ok(output.finish())
}

pub(crate) async fn complete(
    http: &Http<'_>,
    request: &LlmRequest,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let url = super::endpoint_url(&request.provider)?;
    let mut builder = http.client.post(url).json(&request_body(request));
    if !http.api_key.is_empty() {
        builder = builder.bearer_auth(http.api_key);
    }
    let response = with_custom_headers(builder, &request.provider)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(failure(response).await);
    }
    let is_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/event-stream"));
    if is_stream {
        parse_stream(response, cancel, on_item).await
    } else {
        parse_once(response, on_item).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ToolSpec;

    #[test]
    fn request_maps_messages_tools_and_options() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "lookup".into(),
            arguments: r#"{"id":1}"#.into(),
        };
        let mut request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: " m ".into(),
            messages: vec![
                ChatMessage::new(Role::System, "Инструкция"),
                ChatMessage::new(Role::User, "Найди"),
                ChatMessage::assistant_tool_calls("Ищу", vec![call.clone()]),
                ChatMessage::tool_result(&call, "Нашёл"),
            ],
            temperature: Some(0.9),
            top_p: Some(0.5),
            max_tokens: Some(512),
            reasoning_effort: Some(" low ".into()),
            stream: true,
            tools: vec![ToolSpec {
                name: "lookup".into(),
                description: "Поиск".into(),
                parameters: json!({"type":"object"}),
            }],
        };
        let body = request_body(&request);
        assert_eq!(body["model"], "m");
        assert_eq!(
            body["input"],
            json!([
                {"role":"system","content":"Инструкция"},
                {"role":"user","content":"Найди"},
                {"role":"assistant","content":"Ищу"},
                {"type":"function_call","call_id":"call_1","name":"lookup","arguments":call.arguments},
                {"type":"function_call_output","call_id":"call_1","output":"Нашёл"}
            ])
        );
        assert_eq!(body["tools"][0]["name"], "lookup");
        assert_eq!(body["tools"][0]["parameters"], json!({"type":"object"}));
        assert_eq!(body["temperature"], json!(0.9));
        assert_eq!(body["top_p"], json!(0.5));
        assert_eq!(body["max_output_tokens"], 512);
        assert_eq!(body["reasoning"]["effort"], "low");
        assert_eq!(body["stream"], true);
        assert!(body.get("stream_options").is_none());
        request.messages[2].content.clear();
        request.tools.clear();
        request.reasoning_effort = Some(" ".into());
        let body = request_body(&request);
        assert_eq!(body["input"][2]["type"], "function_call");
        assert!(body.get("tools").is_none());
        assert!(body.get("reasoning").is_none());
    }

    fn event(data: Value) -> SseEvent {
        SseEvent {
            event: String::new(),
            data: data.to_string(),
        }
    }

    #[test]
    fn streams_deltas_once_and_fills_missing_parts_on_completion() {
        let mut output = Output::default();
        let mut items = Vec::new();
        let mut sink = |item| items.push(item);
        for delta in ["При", "вет"] {
            let part = SseEvent {
                event: "response.output_text.delta".into(),
                data: json!({"delta":delta,"output_index":0,"content_index":0}).to_string(),
            };
            assert!(!output.handle_event(&part, &mut sink).unwrap());
        }
        let done = event(json!({"type":"response.output_text.done","text":"Привет"}));
        output.handle_event(&done, &mut sink).unwrap();
        let completed = event(json!({"type":"response.completed","response":{
            "output":[{"type":"message","content":[
                {"type":"output_text","text":"Привет"}, {"type":"output_text","text":"!"}
            ]}],
            "usage":{"input_tokens":12,"output_tokens":3}
        }}));
        assert!(output.handle_event(&completed, &mut sink).unwrap());
        assert!(matches!(items.as_slice(), [
            StreamItem::Text(a), StreamItem::Text(b),
            StreamItem::Usage(Usage { input_tokens: 12, output_tokens: 3 }), StreamItem::Text(c)
        ] if a == "При" && b == "вет" && c == "!"));
    }

    #[test]
    fn streamed_calls_keep_call_ids_order_and_complete_arguments() {
        let mut output = Output::default();
        let first = json!({"type":"function_call","id":"fc_1","call_id":"call_1","name":"one","arguments":""});
        let second =
            json!({"type":"function_call","call_id":"call_2","name":"two","arguments":"{}"});
        for data in [
            json!({"type":"response.output_item.added","output_index":2,"item":second}),
            json!({"type":"response.output_item.added","output_index":1,"item":first}),
            json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"x\":"}),
            json!({"type":"response.function_call_arguments.delta","output_index":1,"delta":"1}"}),
            json!({"type":"response.function_call_arguments.done","output_index":2,"arguments":"{}"}),
            json!({"type":"response.output_item.done","output_index":2,"item":second}),
        ] {
            output.handle_event(&event(data), &mut |_| {}).unwrap();
        }
        let calls = output.finish();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].arguments, r#"{"x":1}"#);
        assert_eq!(calls[1].id, "call_2");
        assert_eq!(calls[1].arguments, "{}");
    }

    #[test]
    fn json_fallback_reads_text_summary_usage_and_calls() {
        let mut items = Vec::new();
        let body = br#"{
            "error":null,"output_text":"hello",
            "output":[
                {"type":"reasoning","summary":[{"type":"summary_text","text":"summary"}]},
                {"type":"message","content":[{"type":"output_text","text":"hello"}]},
                {"type":"function_call","id":"fc_3","call_id":"call_3","name":"lookup","arguments":{"id":1}}
            ],
            "usage":{"input_tokens":2,"output_tokens":5}
        }"#;
        let calls = parse_body(body, &mut |item| items.push(item)).unwrap();
        assert!(matches!(items.as_slice(), [
            StreamItem::Usage(Usage { input_tokens: 2, output_tokens: 5 }),
            StreamItem::Reasoning(a), StreamItem::Text(b)
        ] if a == "summary" && b == "hello"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_3");
        assert_eq!(calls[0].name, "lookup");
        assert_eq!(calls[0].arguments, r#"{"id":1}"#);
    }

    #[test]
    fn summary_preserves_top_level_output_text() {
        let body = br#"{
            "output":[{"type":"reasoning","summary":[{"type":"summary_text","text":"summary"}]}],
            "output_text":"answer"
        }"#;
        let mut items = Vec::new();
        parse_body(body, &mut |item| items.push(item)).unwrap();
        assert!(
            matches!(items.as_slice(), [StreamItem::Reasoning(a), StreamItem::Text(b)]
            if a == "summary" && b == "answer")
        );
    }

    #[test]
    fn reports_provider_errors_and_malformed_json() {
        for (data, detail) in [
            (
                json!({"type":"error","message":"bad request"}),
                "bad request",
            ),
            (
                json!({"type":"response.failed","response":{"error":{"message":"overloaded"}}}),
                "overloaded",
            ),
            (
                json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}),
                "max_output_tokens",
            ),
        ] {
            let error = Output::default()
                .handle_event(&event(data), &mut |_| {})
                .unwrap_err();
            assert!(error.message.contains(detail));
        }
        let error = parse_body(br#"{"error":{"message":"bad model"}}"#, &mut |_| {}).unwrap_err();
        assert!(error.message.contains("bad model"));
        assert!(parse_body(b"{", &mut |_| {}).is_err());
    }
}
