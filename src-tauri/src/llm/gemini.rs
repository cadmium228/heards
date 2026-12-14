//! Google Gemini generateContent (REST, SSE-поток).

use futures_util::StreamExt;
use serde_json::{json, Value};

use super::{
    arguments_string, failure, split_query, with_custom_headers, with_detail, Http, LlmError,
    LlmRequest, Protocol, Role, StreamItem, ToolCall, Usage,
};
use crate::{downloader::read_limited, net::SseDecoder, util::CancelFlag};

/// Корень API Gemini по base URL (без суффикса `/models/...`).
pub fn api_root(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let source = if trimmed.is_empty() {
        Protocol::Gemini.default_base_url()
    } else {
        trimmed
    };
    let (path, _) = split_query(source);
    if let Some(root) = path
        .strip_suffix("/models")
        .map(|root| root.trim_end_matches('/'))
    {
        return root.to_string();
    }
    let after_scheme = path.split_once("://").map(|(_, rest)| rest).unwrap_or(path);
    if !after_scheme.contains('/') {
        format!("{path}/v1beta")
    } else {
        path.to_string()
    }
}

fn content_of(message: &super::ChatMessage) -> Option<(String, Vec<Value>)> {
    match message.role {
        Role::Assistant => {
            let mut parts = Vec::new();
            if !message.content.trim().is_empty() {
                parts.push(json!({ "text": message.content }));
            }
            for call in &message.tool_calls {
                let args: Value =
                    serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
                parts.push(json!({
                    "functionCall": { "name": call.name, "args": args },
                }));
            }
            (!parts.is_empty()).then(|| ("model".to_string(), parts))
        }
        Role::Tool => Some((
            "user".to_string(),
            vec![json!({
                "functionResponse": {
                    "name": message.tool_name.clone().unwrap_or_default(),
                    "response": { "result": message.content },
                },
            })],
        )),
        Role::System => None,
        _ => {
            if message.content.trim().is_empty() {
                None
            } else {
                Some((
                    "user".to_string(),
                    vec![json!({ "text": message.content })],
                ))
            }
        }
    }
}

fn request_body(request: &LlmRequest) -> Value {
    let system: Vec<Value> = request
        .messages
        .iter()
        .filter(|message| message.role == super::Role::System)
        .map(|message| json!({ "text": message.content }))
        .collect();
    // Gemini ждёт чередование ролей; соседние куски одной роли склеиваются.
    let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
    for message in &request.messages {
        let Some((role, parts)) = content_of(message) else {
            continue;
        };
        match contents.last_mut() {
            Some((last_role, last_parts)) if *last_role == role => last_parts.extend(parts),
            _ => contents.push((role, parts)),
        }
    }
    let contents: Vec<Value> = contents
        .into_iter()
        .map(|(role, parts)| json!({ "role": role, "parts": parts }))
        .collect();
    let mut body = json!({ "contents": contents });
    if !system.is_empty() {
        body["system_instruction"] = json!({ "parts": system });
    }
    if !request.tools.is_empty() {
        body["tools"] = json!([{
            "functionDeclarations": request.tools.iter().map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
            })).collect::<Vec<_>>(),
        }]);
    }
    let mut config = json!({});
    let object = config.as_object_mut().expect("generationConfig — объект");
    if let Some(value) = request.temperature {
        object.insert("temperature".into(), super::number(value));
    }
    if let Some(value) = request.top_p {
        object.insert("topP".into(), super::number(value));
    }
    if let Some(value) = request.max_tokens {
        object.insert("maxOutputTokens".into(), json!(value));
    }
    if !object.is_empty() {
        body["generationConfig"] = config;
    }
    body
}

async fn send(
    http: &Http<'_>,
    request: &LlmRequest,
    action: &str,
    query: &str,
) -> Result<reqwest::Response, LlmError> {
    let template = super::endpoint_url(&request.provider)?;
    let (path, extra) = split_query(&template);
    let path = path.trim_end_matches('/').rsplit_once(':').map(|(path, _)| path).unwrap_or(path);
    let mut url = format!("{}:{action}", path.replace("{model}", request.model.trim()));
    if !extra.is_empty() {
        url.push('?');
        url.push_str(extra);
    }
    if !query.is_empty() {
        url.push(if extra.is_empty() { '?' } else { '&' });
        url.push_str(query.trim_start_matches('?'));
    }
    let mut builder = http.client.post(url).json(&request_body(request));
    if !http.api_key.is_empty() {
        builder = builder.header("x-goog-api-key", http.api_key);
    }
    with_custom_headers(builder, &request.provider)
        .send()
        .await
        .map_err(LlmError::from)
}

fn check_error(value: &Value) -> Result<(), LlmError> {
    match value.get("error").filter(|error| error.is_object()) {
        Some(error) => {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("неизвестная ошибка");
            Err(with_detail("Провайдер вернул ошибку:", message))
        }
        None => Ok(()),
    }
}

fn emit(
    value: &Value,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
    calls: &mut Vec<ToolCall>,
) -> Result<(), LlmError> {
    check_error(value)?;
    if let Some(usage) = value.get("usageMetadata") {
        let count = |key: &str| {
            usage
                .get(key)
                .and_then(Value::as_u64)
                .map(|v| v.min(u32::MAX as u64) as u32)
        };
        if let Some(input_tokens) = count("promptTokenCount") {
            on_item(StreamItem::Usage(Usage {
                input_tokens,
                output_tokens: count("candidatesTokenCount").unwrap_or(0),
            }));
        }
    }
    let parts = value
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array);
    for part in parts.into_iter().flatten() {
        if let Some(call) = part.get("functionCall") {
            let Some(name) = call.get("name").and_then(Value::as_str) else {
                continue;
            };
            let arguments = arguments_string(call.get("args"));
            // Поток может повторить тот же вызов в соседнем фрагменте.
            if !calls
                .iter()
                .any(|existing| existing.name == name && existing.arguments == arguments)
            {
                calls.push(ToolCall {
                    id: format!("golos_{}", crate::util::new_id()),
                    name: name.to_string(),
                    arguments,
                });
            }
            continue;
        }
        let Some(text) = part
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        if part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            on_item(StreamItem::Reasoning(text.to_string()));
        } else {
            on_item(StreamItem::Text(text.to_string()));
        }
    }
    Ok(())
}

async fn parse_stream(
    response: reqwest::Response,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let mut decoder = SseDecoder::new();
    let mut calls = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(LlmError::from)?;
        if cancel.is_cancelled() {
            return Ok(calls);
        }
        for event in decoder.push(&chunk) {
            let value: Value = serde_json::from_str(&event.data).map_err(|error| {
                with_detail(
                    "Провайдер прислал в потоке фрагмент не в формате JSON:",
                    error,
                )
            })?;
            emit(&value, on_item, &mut calls)?;
        }
    }
    for event in decoder.finish() {
        let value: Value = serde_json::from_str(&event.data).map_err(|error| {
            with_detail(
                "Провайдер прислал в потоке фрагмент не в формате JSON:",
                error,
            )
        })?;
        emit(&value, on_item, &mut calls)?;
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
    let mut calls = Vec::new();
    emit(&value, on_item, &mut calls)?;
    Ok(calls)
}

pub(crate) async fn complete(
    http: &Http<'_>,
    request: &LlmRequest,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<Vec<ToolCall>, LlmError> {
    let response = if request.stream {
        send(http, request, "streamGenerateContent", "?alt=sse").await?
    } else {
        send(http, request, "generateContent", "").await?
    };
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
    let mut models = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..20 {
        let mut url = super::models_url(provider)?;
        url.push_str(if url.contains('?') { "&pageSize=1000" } else { "?pageSize=1000" });
        if let Some(token) = &page_token {
            url.push_str("&pageToken=");
            url.push_str(token);
        }
        let mut builder = http.client.get(url);
        if !http.api_key.is_empty() {
            builder = builder.header("x-goog-api-key", http.api_key);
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
        check_error(&value)?;
        let page = value
            .get("models")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for model in &page {
            let generates = model
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .map(|methods| {
                    methods.iter().any(|method| {
                        matches!(
                            method.as_str(),
                            Some("generateContent") | Some("generateMessage")
                        )
                    })
                })
                .unwrap_or(true);
            if generates {
                if let Some(name) = model.get("name").and_then(Value::as_str) {
                    models.push(name.trim_start_matches("models/").to_string());
                }
            }
        }
        page_token = value
            .get("nextPageToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if page_token.is_none() || page.is_empty() {
            break;
        }
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ChatMessage, Role};

    #[test]
    fn api_root_strips_known_suffixes() {
        assert_eq!(
            api_root("https://generativelanguage.googleapis.com"),
            "https://generativelanguage.googleapis.com/v1beta"
        );
        assert_eq!(
            api_root("https://proxy.example/v1beta/"),
            "https://proxy.example/v1beta"
        );
        assert_eq!(
            api_root("https://proxy.example/v1beta/models"),
            "https://proxy.example/v1beta"
        );
        assert_eq!(
            api_root("https://proxy.example/gemini"),
            "https://proxy.example/gemini"
        );
        assert_eq!(
            api_root("  "),
            "https://generativelanguage.googleapis.com/v1beta"
        );
    }

    #[test]
    fn body_uses_gemini_roles_and_config() {
        let request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: "gemini-test".into(),
            messages: vec![
                ChatMessage::new(Role::System, "правила"),
                ChatMessage::new(Role::User, "вопрос"),
                ChatMessage::new(Role::Assistant, "ответ"),
            ],
            temperature: Some(0.2),
            top_p: None,
            max_tokens: Some(100),
            reasoning_effort: None,
            stream: false,
            tools: Vec::new(),
        };
        let body = request_body(&request);
        assert_eq!(body["system_instruction"]["parts"][0]["text"], "правила");
        assert_eq!(body["contents"].as_array().unwrap().len(), 2);
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(body["generationConfig"]["temperature"], 0.2);
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 100);
        assert!(body["generationConfig"].get("topP").is_none());
    }

    #[test]
    fn stream_event_separates_thoughts_and_usage() {
        let mut text = String::new();
        let mut thoughts = String::new();
        let mut usage = None;
        let mut on_item = |item: StreamItem| match item {
            StreamItem::Text(value) => text.push_str(&value),
            StreamItem::Reasoning(value) => thoughts.push_str(&value),
            StreamItem::Usage(value) => usage = Some(value),
        };
        let value = json!({
            "candidates": [{"content": {"role": "model", "parts": [{"text": "размышление", "thought": true}, {"text": "Ответ"}]}}],
            "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 4, "totalTokenCount": 9}
        });
        emit(&value, &mut on_item, &mut Vec::new()).unwrap();
        assert_eq!(text, "Ответ");
        assert_eq!(thoughts, "размышление");
        assert_eq!(
            usage,
            Some(Usage {
                input_tokens: 5,
                output_tokens: 4
            })
        );
    }

    #[test]
    fn function_call_becomes_tool_call() {
        let value = json!({
            "candidates": [{"content": {"role": "model", "parts": [
                {"functionCall": {"name": "open_app", "args": {"name": "discord"}}}
            ]}}]
        });
        let mut calls = Vec::new();
        emit(&value, &mut |_| {}, &mut calls).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "open_app");
        assert_eq!(calls[0].arguments, r#"{"name":"discord"}"#);
    }

    #[test]
    fn tool_results_go_back_as_user_parts() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "open_app".into(),
            arguments: r#"{"name":"discord"}"#.into(),
        };
        let request = LlmRequest {
            provider: crate::settings::Provider::default(),
            api_key: String::new(),
            model: "gemini-test".into(),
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
            tools: Vec::new(),
        };
        let body = request_body(&request);
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(body["contents"][1]["parts"][0]["functionCall"]["name"], "open_app");
        assert_eq!(body["contents"][2]["role"], "user");
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["name"],
            "open_app"
        );
    }

    #[test]
    fn api_error_becomes_message() {
        let value =
            json!({"error": {"code": 400, "message": "bad key", "status": "INVALID_ARGUMENT"}});
        assert!(emit(&value, &mut |_| {}, &mut Vec::new())
            .unwrap_err()
            .message
            .contains("bad key"));
    }
}
