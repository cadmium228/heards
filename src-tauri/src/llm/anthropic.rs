//! Anthropic Messages API.

use futures_util::StreamExt;
use serde_json::{json, Value};

use super::{
    arguments_string, failure, split_query, with_custom_headers, with_detail, ChatMessage, Http,
    LlmError, LlmRequest, Protocol, Role, StreamItem, ToolAccumulator, ToolCall, Usage,
};
use crate::{
    downloader::read_limited,
    net::{SseDecoder, SseEvent},
    util::CancelFlag,
};

const VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Адреса `messages` и `models` по base URL.
pub fn endpoints(base_url: &str) -> (String, String) {
    let trimmed = base_url.trim().trim_end_matches('/');
    let source = if trimmed.is_empty() {
        Protocol::Anthropic.default_base_url()
    } else {
        trimmed
    };
    let (path, query) = split_query(source);
    let root = ["/v1/messages", "/v1/models", "/v1"]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .map(|root| root.trim_end_matches('/').to_string())
        .unwrap_or_else(|| path.to_string());
    (
        format!("{root}/v1/messages?{query}"),
        format!("{root}/v1/models?{query}"),
    )
}

/// Блоки Anthropic: текст, вызов инструмента или результат его работы.
fn content_blocks(message: &ChatMessage) -> Vec<Value> {
    match message.role {
        Role::Tool => vec![json!({
            "type": "tool_result",
            "tool_use_id": message.tool_call_id,
            "content": message.content,
            "is_error": false,
        })],
        Role::Assistant => {
            let mut blocks = Vec::new();
            if !message.content.trim().is_empty() {
                blocks.push(json!({ "type": "text", "text": message.content }));
            }
            for call in &message.tool_calls {
                let input: Value =
                    serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
                blocks.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": input,
                }));
            }
            blocks
        }
        _ => {
            if message.content.trim().is_empty() {
                Vec::new()
            } else {
                vec![json!({ "type": "text", "text": message.content })]
            }
        }
    }
}

/// Anthropic требует чередования ролей: соседние сообщения одной роли
/// склеиваются в один блок контента.
fn merge_adjacent(messages: &[ChatMessage]) -> Vec<(Role, Vec<Value>)> {
    let mut merged: Vec<(Role, Vec<Value>)> = Vec::with_capacity(messages.len());
    for message in messages {
        if message.role == Role::System {
            continue;
        }
        let blocks = content_blocks(message);
        if blocks.is_empty() {
            continue;
        }
        match merged.last_mut() {
            Some((role, last)) if *role == message.role => last.extend(blocks),
            _ => merged.push((message.role, blocks)),
        }
    }
    merged
}

fn tools_json(request: &LlmRequest) -> Option<Value> {
    if request.tools.is_empty() {
        return None;
    }
    Some(json!(request
        .tools
        .iter()
        .map(|tool| json!({
            "name": tool.name,
            "description": tool.description,
            "input_schema": tool.parameters,
        }))
        .collect::<Vec<_>>()))
}

fn request_body(request: &LlmRequest) -> Value {
    let system: String = request
        .messages
        .iter()
        .filter(|message| message.role == super::Role::System)
        .map(|message| message.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let messages: Vec<Value> = merge_adjacent(&request.messages)
        .into_iter()
        .map(|(role, blocks)| {
            json!({
                "role": if role == Role::Assistant { "assistant" } else { "user" },
                "content": blocks,
            })
        })
        .collect();
    let mut body = json!({
        "model": request.model.trim(),
        "max_tokens": request.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": messages,
        "stream": request.stream,
    });
    if !system.is_empty() {
        body["system"] = json!(system);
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
    body
}

#[cfg(test)]
fn clean(url: &str) -> String {
    url.trim_end_matches('?').to_string()
}

fn authorize(
    builder: reqwest::RequestBuilder,
    http: &Http<'_>,
    provider: &super::Provider,
) -> reqwest::RequestBuilder {
    let builder = if http.api_key.is_empty() {
        builder
    } else {
        builder.header("x-api-key", http.api_key)
    };
    with_custom_headers(builder.header("anthropic-version", VERSION), provider)
}

fn usage_of(value: &Value, key: &str) -> Option<u32> {
    value
        .get("usage")
        .and_then(|usage| usage.get(key))
        .and_then(Value::as_u64)
        .map(|count| count.min(u32::MAX as u64) as u32)
}

fn handle_event(
    event: &SseEvent,
    input_tokens: &mut u32,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<bool, LlmError> {
    let value: Value = serde_json::from_str(&event.data).map_err(|error| {
        with_detail(
            "Провайдер прислал в потоке фрагмент не в формате JSON:",
            error,
        )
    })?;
    match value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "error" => {
            let message = value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("неизвестная ошибка");
            Err(with_detail("Провайдер прислал ошибку в потоке:", message))
        }
        "message_start" => {
            if let Some(count) = value
                .pointer("/message/usage/input_tokens")
                .and_then(Value::as_u64)
            {
                *input_tokens = count.min(u32::MAX as u64) as u32;
            }
            Ok(false)
        }
        "content_block_delta" => {
            let delta = value.get("delta");
            let text = delta
                .and_then(|delta| delta.get("text"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            let thinking = delta
                .and_then(|delta| delta.get("thinking"))
                .and_then(Value::as_str)
                .filter(|thinking| !thinking.is_empty());
            let kind = delta
                .and_then(|delta| delta.get("type"))
                .and_then(Value::as_str);
            if let Some(text) = text {
                on_item(StreamItem::Text(text.to_string()));
            } else if kind == Some("thinking_delta") {
                if let Some(thinking) = thinking {
                    on_item(StreamItem::Reasoning(thinking.to_string()));
                }
            }
            Ok(false)
        }
        "message_delta" => {
            let output_tokens = usage_of(&value, "output_tokens").unwrap_or(0);
            on_item(StreamItem::Usage(Usage {
                input_tokens: *input_tokens,
                output_tokens,
            }));
            Ok(false)
        }
        "message_stop" => Ok(true),
        _ => Ok(false),
    }
}

fn collect_tool_event(
    event: &SseEvent,
    tools: &mut ToolAccumulator,
) -> Result<bool, LlmError> {
    let value: Value = serde_json::from_str(&event.data).map_err(|error| {
        with_detail(
            "Провайдер прислал в потоке фрагмент не в формате JSON:",
            error,
        )
    })?;
    match value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "content_block_start" => {
            let block = value.get("content_block");
            if block
                .and_then(|block| block.get("type"))
                .and_then(Value::as_str)
                != Some("tool_use")
            {
                return Ok(false);
            }
            let index = value
                .get("index")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let id = block
                .and_then(|block| block.get("id"))
                .and_then(Value::as_str);
            let name = block
                .and_then(|block| block.get("name"))
                .and_then(Value::as_str);
            let input = block
                .and_then(|block| block.get("input"))
                .filter(|input| {
                    input
                        .as_object()
                        .map(|object| !object.is_empty())
                        .unwrap_or(false)
                });
            if let Some(input) = input {
                let arguments = arguments_string(Some(input));
                tools.apply(index, id, name, Some(&arguments));
            } else {
                tools.apply(index, id, name, None);
            }
            Ok(true)
        }
        "content_block_delta" => {
            let delta = value.get("delta");
            let partial = delta
                .filter(|delta| {
                    delta.get("type").and_then(Value::as_str) == Some("input_json_delta")
                })
                .and_then(|delta| delta.get("partial_json"))
                .and_then(Value::as_str);
            if let Some(partial) = partial {
                let index = value
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                tools.apply(index, None, None, Some(partial));
                return Ok(true);
            }
            Ok(false)
        }
        "content_block_stop" => Ok(true),
        _ => Ok(false),
    }
}

async fn parse_stream(
    response: reqwest::Response,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let mut decoder = SseDecoder::new();
    let mut input_tokens = 0_u32;
    let mut tools = ToolAccumulator::default();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(LlmError::from)?;
        if cancel.is_cancelled() {
            return Ok(tools.finish());
        }
        for event in decoder.push(&chunk) {
            if collect_tool_event(&event, &mut tools)? {
                continue;
            }
            if handle_event(&event, &mut input_tokens, on_item)? {
                return Ok(tools.finish());
            }
        }
    }
    for event in decoder.finish() {
        if collect_tool_event(&event, &mut tools)? {
            continue;
        }
        handle_event(&event, &mut input_tokens, on_item)?;
    }
    Ok(tools.finish())
}

fn parse_body(
    value: &Value,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("неизвестная ошибка");
        return Err(with_detail("Провайдер вернул ошибку:", message));
    }
    if value.get("usage").is_some() {
        on_item(StreamItem::Usage(Usage {
            input_tokens: usage_of(value, "input_tokens").unwrap_or(0),
            output_tokens: usage_of(value, "output_tokens").unwrap_or(0),
        }));
    }
    let mut calls = Vec::new();
    if let Some(blocks) = value.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        on_item(StreamItem::Text(text.to_string()));
                    }
                }
                Some("thinking") => {
                    if let Some(text) = block
                        .get("thinking")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        on_item(StreamItem::Reasoning(text.to_string()));
                    }
                }
                Some("tool_use") => {
                    if let (Some(name), Some(id)) = (
                        block.get("name").and_then(Value::as_str),
                        block.get("id").and_then(Value::as_str),
                    ) {
                        calls.push(ToolCall {
                            id: id.to_string(),
                            name: name.to_string(),
                            arguments: arguments_string(block.get("input")),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    Ok(calls)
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
    parse_body(&value, on_item)
}

pub(crate) async fn complete(
    http: &Http<'_>,
    request: &LlmRequest,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let messages_url = super::endpoint_url(&request.provider)?;
    let response = authorize(
        http.client
            .post(messages_url)
            .json(&request_body(request)),
        http,
        &request.provider,
    )
    .send()
    .await
    .map_err(LlmError::from)?;
    if !response.status().is_success() {
        return Err(failure(response).await);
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
    let models_url = super::models_url(provider)?;
    let mut models = Vec::new();
    let mut after_id: Option<String> = None;
    // Список постраничный: идём, пока сервер сообщает has_more.
    for _ in 0..20 {
        let mut url = models_url.clone();
        url.push_str(if url.contains('?') { "&limit=1000" } else { "?limit=1000" });
        if let Some(id) = &after_id {
            url.push_str("&after_id=");
            url.push_str(id);
        }
        let response = authorize(http.client.get(url), http, provider)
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
        let page = value
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for item in &page {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                models.push(id.to_string());
                after_id = Some(id.to_string());
            }
        }
        if !value
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || page.is_empty()
        {
            break;
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Role;

    #[test]
    fn endpoints_normalize_common_bases() {
        let (messages, models) = endpoints("https://api.anthropic.com");
        assert_eq!(clean(&messages), "https://api.anthropic.com/v1/messages");
        assert_eq!(clean(&models), "https://api.anthropic.com/v1/models");
        let (messages, _) = endpoints("https://proxy.example/anthropic/v1/");
        assert_eq!(
            clean(&messages),
            "https://proxy.example/anthropic/v1/messages"
        );
    }

    #[test]
    fn merges_adjacent_same_role_messages() {
        let messages = vec![
            ChatMessage::new(Role::User, "a"),
            ChatMessage::new(Role::User, "b"),
            ChatMessage::new(Role::Assistant, "c"),
            ChatMessage::new(Role::User, "d"),
        ];
        let merged = merge_adjacent(&messages);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].1.len(), 2);
        assert_eq!(merged[0].1[0]["text"], "a");
        assert_eq!(merged[0].1[1]["text"], "b");
    }

    #[test]
    fn tool_call_and_result_become_blocks() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "open_app".into(),
            arguments: r#"{"name":"discord"}"#.into(),
        };
        let messages = vec![
            ChatMessage::new(Role::User, "открой дискорд"),
            ChatMessage::assistant_tool_calls("", vec![call.clone()]),
            ChatMessage::tool_result(&call, "открыл"),
        ];
        let merged = merge_adjacent(&messages);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[1].1[0]["type"], "tool_use");
        assert_eq!(merged[1].1[0]["input"]["name"], "discord");
        assert_eq!(merged[2].0, Role::Tool);
        assert_eq!(merged[2].1[0]["tool_use_id"], "call_1");
    }

    #[test]
    fn body_moves_system_out_of_messages() {
        let request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: "claude".into(),
            messages: vec![
                ChatMessage::new(Role::System, "правила"),
                ChatMessage::new(Role::User, "вопрос"),
            ],
            temperature: None,
            top_p: Some(0.9),
            max_tokens: None,
            reasoning_effort: None,
            stream: false,
            tools: Vec::new(),
        };
        let body = request_body(&request);
        assert_eq!(body["system"], "правила");
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["messages"][0]["content"][0]["text"], "вопрос");
        assert_eq!(body["max_tokens"], DEFAULT_MAX_TOKENS);
        assert_eq!(body["top_p"], 0.9);
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn streamed_tool_call_assembles() {
        let start = SseEvent {
            event: "content_block_start".into(),
            data: r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"open_app","input":{}}}"#.into(),
        };
        let delta = SseEvent {
            event: "content_block_delta".into(),
            data: r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"name\":\"discord\"}"}}"#.into(),
        };
        let mut tools = ToolAccumulator::default();
        assert!(collect_tool_event(&start, &mut tools).unwrap());
        assert!(collect_tool_event(&delta, &mut tools).unwrap());
        let calls = tools.finish();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "toolu_1");
        assert_eq!(calls[0].arguments, r#"{"name":"discord"}"#);
    }

    #[test]
    fn stream_events_yield_text_thinking_and_usage() {
        let mut text = String::new();
        let mut thinking = String::new();
        let mut usage = None;
        let mut input = 0;
        let mut on_item = |item: StreamItem| match item {
            StreamItem::Text(value) => text.push_str(&value),
            StreamItem::Reasoning(value) => thinking.push_str(&value),
            StreamItem::Usage(value) => usage = Some(value),
        };
        let start = SseEvent { event: "message_start".into(), data: r#"{"type":"message_start","message":{"usage":{"input_tokens":12,"output_tokens":1}}}"#.into() };
        let think = SseEvent { event: "content_block_delta".into(), data: r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"думаю"}}"#.into() };
        let delta = SseEvent {
            event: "content_block_delta".into(),
            data: r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Привет"}}"#
                .into(),
        };
        let usage_event = SseEvent {
            event: "message_delta".into(),
            data: r#"{"type":"message_delta","usage":{"output_tokens":7}}"#.into(),
        };
        let stop = SseEvent {
            event: "message_stop".into(),
            data: r#"{"type":"message_stop"}"#.into(),
        };
        for event in [&start, &think, &delta, &usage_event] {
            assert!(!handle_event(event, &mut input, &mut on_item).unwrap());
        }
        assert!(handle_event(&stop, &mut input, &mut on_item).unwrap());
        assert_eq!(text, "Привет");
        assert_eq!(thinking, "думаю");
        assert_eq!(
            usage,
            Some(Usage {
                input_tokens: 12,
                output_tokens: 7
            })
        );
    }
}
