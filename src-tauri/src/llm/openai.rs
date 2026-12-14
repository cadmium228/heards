//! OpenAI-совместимый протокол Chat Completions: работает с OpenAI,
//! OpenRouter, DeepSeek, vLLM, Ollama, LM Studio и любым другим шлюзом.

use futures_util::StreamExt;
use serde_json::{json, Value};

use super::{
    arguments_string, failure, split_query, with_custom_headers, with_detail, ChatMessage, Http,
    LlmError, LlmRequest, Protocol, Role, StreamItem, ToolAccumulator, ToolCall, Usage,
};
use crate::{downloader::read_limited, net::SseDecoder, util::CancelFlag};

/// Адреса `chat/completions` и `models` по base URL.
///
/// Достаточно указать `https://api.example.com` — суффикс `/v1` добавится сам.
/// Адрес, который уже заканчивается на `/v1`, `/chat/completions` или `/models`,
/// используется как есть.
pub fn endpoints(base_url: &str) -> (String, String) {
    let trimmed = base_url.trim().trim_end_matches('/');
    let source = if trimmed.is_empty() {
        Protocol::OpenAi.default_base_url()
    } else {
        trimmed
    };
    let (path, query) = split_query(source);
    let root = if let Some(root) = path
        .strip_suffix("/chat/completions")
        .or_else(|| path.strip_suffix("/models"))
    {
        root.trim_end_matches('/').to_string()
    } else {
        // Голому хосту без пути добавляем `/v1`: так работают OpenAI, DeepSeek, Ollama, LM Studio.
        let after_scheme = path.split_once("://").map(|(_, rest)| rest).unwrap_or(path);
        if !after_scheme.contains('/') {
            format!("{path}/v1")
        } else {
            path.to_string()
        }
    };
    (
        format!("{root}/chat/completions?{query}"),
        format!("{root}/models?{query}"),
    )
}

fn clean(url: &str) -> String {
    url.trim_end_matches('?').to_string()
}

fn text_of(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Array(parts) => {
            let text: String = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

fn message_of(error: &Value) -> String {
    error
        .pointer("/message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .unwrap_or("неизвестная ошибка")
        .to_string()
}

fn messages_json(messages: &[ChatMessage]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|message| match message.role {
                Role::Tool => json!({
                    "role": "tool",
                    "tool_call_id": message.tool_call_id,
                    "content": message.content,
                }),
                Role::Assistant if !message.tool_calls.is_empty() => json!({
                    "role": "assistant",
                    "content": if message.content.trim().is_empty() {
                        Value::Null
                    } else {
                        Value::String(message.content.clone())
                    },
                    "tool_calls": message.tool_calls.iter().map(|call| json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments },
                    })).collect::<Vec<_>>(),
                }),
                _ => json!({ "role": message.role, "content": message.content }),
            })
            .collect::<Vec<_>>(),
    )
}

fn tools_json(request: &LlmRequest) -> Option<Value> {
    if request.tools.is_empty() {
        return None;
    }
    Some(json!(request
        .tools
        .iter()
        .map(|tool| json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
            },
        }))
        .collect::<Vec<_>>()))
}

fn request_body(request: &LlmRequest, with_usage: bool) -> Value {
    let mut body = json!({
        "model": request.model.trim(),
        "messages": messages_json(&request.messages),
        "stream": request.stream,
    });
    if request.stream && with_usage {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if let Some(tools) = tools_json(request) {
        body["tools"] = tools;
    }
    let object = body.as_object_mut().expect("тело запроса — объект");
    if let Some(value) = request.temperature {
        object.insert("temperature".into(), super::number(value));
    }
    if let Some(value) = request.top_p {
        object.insert("top_p".into(), super::number(value));
    }
    if let Some(value) = request.max_tokens {
        object.insert("max_tokens".into(), json!(value));
    }
    if let Some(value) = request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        object.insert("reasoning_effort".into(), json!(value));
    }
    body
}

async fn send(
    http: &Http<'_>,
    request: &LlmRequest,
    body: &Value,
) -> Result<reqwest::Response, LlmError> {
    let (chat_url, _) = endpoints(&request.provider.base_url);
    let mut builder = http.client.post(clean(&chat_url)).json(body);
    if !http.api_key.is_empty() {
        builder = builder.bearer_auth(http.api_key);
    }
    with_custom_headers(builder, &request.provider)
        .send()
        .await
        .map_err(LlmError::from)
}

fn usage_of(value: &Value, input: &str, output: &str) -> Option<Usage> {
    let usage = value.get("usage")?;
    let count = |key: &str| {
        usage
            .get(key)
            .and_then(Value::as_u64)
            .map(|v| v.min(u32::MAX as u64) as u32)
    };
    Some(Usage {
        input_tokens: count(input)?,
        output_tokens: count(output).unwrap_or(0),
    })
}

fn handle_event(
    data: &str,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
    tools: &mut ToolAccumulator,
) -> Result<(), LlmError> {
    if data.trim() == "[DONE]" {
        return Ok(());
    }
    let value: Value = serde_json::from_str(data).map_err(|error| {
        with_detail(
            "Провайдер прислал в потоке фрагмент не в формате JSON:",
            error,
        )
    })?;
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        return Err(with_detail(
            "Провайдер прислал ошибку в потоке:",
            message_of(error),
        ));
    }
    if let Some(usage) = usage_of(&value, "prompt_tokens", "completion_tokens") {
        on_item(StreamItem::Usage(usage));
    }
    if let Some(delta) = value.pointer("/choices/0/delta") {
        if let Some(text) = text_of(delta.get("content")) {
            on_item(StreamItem::Text(text));
        }
        let reasoning = ["reasoning_content", "reasoning", "thinking"]
            .into_iter()
            .find_map(|key| text_of(delta.get(key)));
        if let Some(text) = reasoning {
            on_item(StreamItem::Reasoning(text));
        }
        for (position, call) in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let index = call
                .get("index")
                .and_then(Value::as_u64)
                .map(|index| index as usize)
                .unwrap_or(position);
            let id = call.get("id").and_then(Value::as_str);
            let function = call.get("function");
            let name = function
                .and_then(|function| function.get("name"))
                .and_then(Value::as_str);
            let arguments = function
                .and_then(|function| function.get("arguments"))
                .filter(|arguments| !arguments.is_null())
                .map(|arguments| {
                    arguments
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| arguments_string(Some(arguments)))
                });
            tools.apply(index, id, name, arguments.as_deref());
        }
    }
    Ok(())
}

async fn parse_stream(
    response: reqwest::Response,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let is_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/event-stream"));
    if !is_stream {
        // Некоторые серверы игнорируют stream=true и отвечают обычным JSON.
        return parse_once(response, on_item).await;
    }
    let mut decoder = SseDecoder::new();
    let mut tools = ToolAccumulator::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(LlmError::from)?;
        if cancel.is_cancelled() {
            return Ok(tools.finish());
        }
        for event in decoder.push(&chunk) {
            if event.data.trim() == "[DONE]" {
                return Ok(tools.finish());
            }
            handle_event(&event.data, on_item, &mut tools)?;
        }
    }
    for event in decoder.finish() {
        handle_event(&event.data, on_item, &mut tools)?;
    }
    Ok(tools.finish())
}

async fn parse_once(
    response: reqwest::Response,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let body = read_limited(response, 64 << 20)
        .await
        .map_err(|detail| LlmError {
            message: detail,
            status: None,
        })?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| with_detail("Провайдер прислал ответ не в формате JSON.", error))?;
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        return Err(with_detail("Провайдер вернул ошибку:", message_of(error)));
    }
    if let Some(usage) = usage_of(&value, "prompt_tokens", "completion_tokens") {
        on_item(StreamItem::Usage(usage));
    }
    if let Some(message) = value.pointer("/choices/0/message") {
        if let Some(text) = text_of(message.get("content")) {
            on_item(StreamItem::Text(text));
        }
        let reasoning = ["reasoning_content", "reasoning", "thinking"]
            .into_iter()
            .find_map(|key| text_of(message.get(key)));
        if let Some(text) = reasoning {
            on_item(StreamItem::Reasoning(text));
        }
    }
    Ok(tool_calls_of(value.pointer("/choices/0/message/tool_calls")))
}

fn tool_calls_of(value: Option<&Value>) -> Vec<ToolCall> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|call| {
            let function = call.get("function")?;
            let name = function.get("name").and_then(Value::as_str)?;
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("golos_{}", crate::util::new_id()));
            let arguments = arguments_string(function.get("arguments"));
            Some(ToolCall {
                id,
                name: name.to_string(),
                arguments,
            })
        })
        .collect()
}

pub(crate) async fn complete(
    http: &Http<'_>,
    request: &LlmRequest,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let body = request_body(request, true);
    let response = send(http, request, &body).await?;
    if !response.status().is_success() {
        let error = failure(response).await;
        // Не все OpenAI-совместимые серверы принимают описание инструментов.
        let rejects_tools = !request.tools.is_empty()
            && matches!(error.status, Some(400) | Some(404) | Some(422))
            && {
                let message = error.message.to_ascii_lowercase();
                message.contains("tool") || message.contains("function")
            };
        if rejects_tools {
            log::warn!("провайдер не принял инструменты, продолжаю без них: {error}");
            let mut plain = request.clone();
            plain.tools.clear();
            return Box::pin(complete(http, &plain, cancel, on_item)).await;
        }
        // Не все OpenAI-совместимые серверы знают stream_options.
        let rejects_usage = matches!(error.status, Some(400) | Some(404) | Some(422))
            && (error.message.contains("stream_options")
                || error.message.contains("include_usage"));
        if !rejects_usage {
            return Err(error);
        }
        let retry = send(http, request, &request_body(request, false)).await?;
        if !retry.status().is_success() {
            return Err(failure(retry).await);
        }
        return if request.stream {
            parse_stream(retry, cancel, on_item).await
        } else {
            parse_once(retry, on_item).await
        };
    }
    if request.stream {
        parse_stream(response, cancel, on_item).await
    } else {
        parse_once(response, on_item).await
    }
}

pub(crate) async fn list_models(
    http: &Http<'_>,
    provider: &super::Provider,
) -> Result<Vec<String>, LlmError> {
    let (_, models_url) = endpoints(&provider.base_url);
    let mut builder = http.client.get(clean(&models_url));
    if !http.api_key.is_empty() {
        builder = builder.bearer_auth(http.api_key);
    }
    let response = with_custom_headers(builder, provider)
        .send()
        .await
        .map_err(LlmError::from)?;
    if !response.status().is_success() {
        return Err(failure(response).await);
    }
    let body = read_limited(response, 16 << 20)
        .await
        .map_err(|detail| LlmError {
            message: detail,
            status: None,
        })?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| with_detail("Список моделей пришёл не в формате JSON.", error))?;
    let items = value
        .pointer("/data")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| LlmError {
            message: "Провайдер не вернул список моделей. Добавьте модель вручную.".to_string(),
            status: None,
        })?;
    Ok(items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Role;

    #[test]
    fn endpoints_add_v1_to_bare_host() {
        let (chat, models) = endpoints("https://api.openai.com");
        assert_eq!(chat, "https://api.openai.com/v1/chat/completions?");
        assert_eq!(models, "https://api.openai.com/v1/models?");
    }

    #[test]
    fn endpoints_keep_user_suffix_and_query() {
        let (chat, _) = endpoints("https://openrouter.ai/api/v1/");
        assert_eq!(chat, "https://openrouter.ai/api/v1/chat/completions?");
        let (chat, models) = endpoints("https://example.com/v1/chat/completions");
        assert_eq!(chat, "https://example.com/v1/chat/completions?");
        assert_eq!(models, "https://example.com/v1/models?");
        let (chat, _) =
            endpoints("https://res.example.net/openai/deployments/gpt?api-version=2024-06-01");
        assert_eq!(chat, "https://res.example.net/openai/deployments/gpt/chat/completions?api-version=2024-06-01");
    }

    #[test]
    fn empty_base_uses_default() {
        let (chat, _) = endpoints("  ");
        assert_eq!(clean(&chat), "https://api.openai.com/v1/chat/completions");
    }

    #[test]
    fn text_accepts_string_and_parts() {
        assert_eq!(text_of(Some(&json!("hi"))), Some("hi".to_string()));
        assert_eq!(text_of(Some(&json!(""))), None);
        assert_eq!(
            text_of(Some(&json!([{"type": "text", "text": "a"}, {"text": "b"}]))),
            Some("ab".to_string())
        );
        assert_eq!(text_of(Some(&json!(null))), None);
    }

    #[test]
    fn request_body_skips_empty_fields() {
        let mut request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: "m".into(),
            messages: vec![ChatMessage::new(Role::User, "привет")],
            temperature: None,
            top_p: None,
            max_tokens: None,
            reasoning_effort: None,
            stream: true,
            tools: Vec::new(),
        };
        let body = request_body(&request, true);
        assert!(body.get("temperature").is_none());
        assert_eq!(body["messages"][0]["content"], "привет");
        assert_eq!(body["stream_options"]["include_usage"], true);
        request.reasoning_effort = Some("low".into());
        request.max_tokens = Some(512);
        let body = request_body(&request, false);
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["max_tokens"], 512);
        assert!(body.get("stream_options").is_none());
    }

    #[test]
    fn streamed_tool_call_assembles() {
        let mut tools = ToolAccumulator::default();
        let mut on_item = |_item: StreamItem| {};
        handle_event(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"open_app","arguments":"{\"name\":"}}]}}]}"#,
            &mut on_item,
            &mut tools,
        )
        .unwrap();
        handle_event(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"discord\"}"}}]}}]}"#,
            &mut on_item,
            &mut tools,
        )
        .unwrap();
        let calls = tools.finish();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "open_app");
        assert_eq!(calls[0].arguments, r#"{"name":"discord"}"#);
    }

    #[test]
    fn tools_and_tool_history_serialize() {
        use crate::llm::{ToolCall, ToolSpec};
        let call = ToolCall {
            id: "call_1".into(),
            name: "open_app".into(),
            arguments: r#"{"name":"discord"}"#.into(),
        };
        let mut request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: "m".into(),
            messages: vec![
                ChatMessage::new(Role::User, "открой дискорд"),
                ChatMessage::assistant_tool_calls("", vec![call.clone()]),
                ChatMessage::tool_result(&call, "открыл"),
            ],
            temperature: None,
            top_p: None,
            max_tokens: None,
            reasoning_effort: None,
            stream: false,
            tools: vec![ToolSpec {
                name: "open_app".into(),
                description: "Открывает приложение".into(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"]
                }),
            }],
        };
        let body = request_body(&request, false);
        assert_eq!(body["tools"][0]["function"]["name"], "open_app");
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(body["messages"][1]["content"], Value::Null);
        assert_eq!(body["messages"][2]["role"], "tool");
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
        request.tools.clear();
        let body = request_body(&request, false);
        assert!(body.get("tools").is_none());
    }
}
