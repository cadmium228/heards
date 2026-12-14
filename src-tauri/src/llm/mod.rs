//! Потоковые и обычные ответы моделей. Формат запроса определяется по пути API.

mod endpoint;
mod responses;
use endpoint::{endpoint_url, models_url};
pub mod anthropic;
pub mod gemini;
pub mod openai;

use std::{fmt, time::Duration};

use serde_json::Value;

use crate::{
    downloader::read_limited,
    settings::{Protocol, Provider},
    util::CancelFlag,
};

/// Общие данные HTTP-запроса для любого протокола.
pub(crate) struct Http<'a> {
    pub client: &'a reqwest::Client,
    pub api_key: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Инструмент, который модель может вызвать. `parameters` — JSON Schema.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Один вызов инструмента. Аргументы остаются JSON-строкой: так их проще
/// передавать между протоколами и хранить в истории.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
}

impl ChatMessage {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        ChatMessage {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
        }
    }

    pub fn assistant_tool_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        ChatMessage {
            tool_calls,
            ..ChatMessage::new(Role::Assistant, content)
        }
    }

    pub fn tool_result(call: &ToolCall, content: impl Into<String>) -> Self {
        ChatMessage {
            tool_call_id: Some(call.id.clone()),
            tool_name: Some(call.name.clone()),
            ..ChatMessage::new(Role::Tool, content)
        }
    }
}

/// Сборка потоковых вызовов: провайдеры присылают имя, id и аргументы
/// кусками, а инструменту нужен один готовый вызов.
#[derive(Default)]
pub(crate) struct ToolAccumulator {
    calls: Vec<ToolCall>,
}

impl ToolAccumulator {
    fn slot(&mut self, index: usize) -> &mut ToolCall {
        while self.calls.len() <= index {
            self.calls.push(ToolCall::default());
        }
        &mut self.calls[index]
    }

    pub fn apply(&mut self, index: usize, id: Option<&str>, name: Option<&str>, arguments: Option<&str>) {
        let slot = self.slot(index);
        if let Some(id) = id.filter(|value| !value.is_empty()) {
            slot.id = id.to_string();
        }
        if let Some(name) = name.filter(|value| !value.is_empty()) {
            slot.name = name.to_string();
        }
        if let Some(arguments) = arguments {
            slot.arguments.push_str(arguments);
        }
    }

    pub fn finish(self) -> Vec<ToolCall> {
        self.calls
            .into_iter()
            .filter(|call| !call.name.trim().is_empty())
            .map(|mut call| {
                if call.id.trim().is_empty() {
                    call.id = format!("golos_{}", crate::util::new_id());
                }
                if call.arguments.trim().is_empty() {
                    call.arguments = "{}".to_string();
                }
                call
            })
            .collect()
    }
}

/// Превращает `input` из JSON-объекта (Anthropic, Gemini) в строку аргументов.
pub(crate) fn arguments_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
        Some(Value::Null) | None => "{}".to_string(),
        Some(value) => value.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

#[derive(Debug)]
pub enum StreamItem {
    Text(String),
    Reasoning(String),
    Usage(Usage),
}

#[derive(Clone)]
pub struct LlmRequest {
    pub provider: Provider,
    pub api_key: String,
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<String>,
    pub stream: bool,
    pub tools: Vec<ToolSpec>,
}

#[derive(Clone, Debug, Default)]
pub struct LlmReply {
    pub content: String,
    pub reasoning: String,
    pub usage: Usage,
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Debug, Clone)]
pub struct LlmError {
    pub message: String,
    pub status: Option<u16>,
}

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<reqwest::Error> for LlmError {
    fn from(error: reqwest::Error) -> Self {
        let message = if error.is_timeout() {
            "Время ожидания истекло: провайдер не ответил вовремя.".to_string()
        } else if error.is_connect() {
            "Не удалось подключиться к провайдеру. Проверьте base URL и доступ к сети.".to_string()
        } else {
            format!("Ошибка сети: {error}")
        };
        LlmError {
            message,
            status: None,
        }
    }
}

pub(crate) fn client(provider: &Provider) -> Result<reqwest::Client, LlmError> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(300))
        .timeout(Duration::from_secs(900))
        .user_agent(concat!("Heards/", env!("CARGO_PKG_VERSION")));
    if !provider.verify_tls {
        builder = builder.danger_accept_invalid_certs(true);
    }
    builder.build().map_err(LlmError::from)
}

pub(crate) fn with_custom_headers(
    mut request: reqwest::RequestBuilder,
    provider: &Provider,
) -> reqwest::RequestBuilder {
    for header in &provider.custom_headers {
        let key = header.key.trim();
        if !key.is_empty() {
            request = request.header(key, header.value.trim());
        }
    }
    request
}

/// Читает тело ошибки и превращает его в понятное сообщение.
pub async fn failure(response: reqwest::Response) -> LlmError {
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let body = read_limited(response, 64 * 1024).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&body);
    let parsed = if text.trim_start().starts_with('{') {
        serde_json::from_str::<Value>(&text).ok()
    } else {
        None
    };
    let detail = parsed.as_ref().and_then(|value| {
        ["/error/message", "/message", "/detail", "/error", "/msg"]
            .into_iter()
            .find_map(|pointer| {
                value
                    .pointer(pointer)
                    .filter(|item| item.is_string())
                    .and_then(|item| item.as_str())
            })
    });
    let detail = detail.map(str::to_string).unwrap_or_else(|| {
        if content_type.contains("html") {
            String::new()
        } else {
            text.trim().chars().take(300).collect()
        }
    });
    let hint = match status.as_u16() {
        401 | 403 => " Проверьте API-ключ.",
        404 => " Проверьте base URL и название модели.",
        429 => " Превышен лимит запросов, повторите позже.",
        502 | 503 | 504 => " Сервер провайдера сейчас недоступен.",
        _ => "",
    };
    let mut message = format!("Провайдер вернул {status}.{hint}");
    if !detail.is_empty() {
        message.push(' ');
        message.push_str(&detail);
    }
    LlmError {
        message,
        status: Some(status.as_u16()),
    }
}

/// Число одинарной точности в JSON без двоичного хвоста: `0.9`, а не `0.8999999761581421`.
pub(crate) fn number(value: f32) -> Value {
    serde_json::from_str(&value.to_string()).unwrap_or_else(|_| Value::from(value as f64))
}

/// Дописывает деталь ошибки через пробел.
pub(crate) fn with_detail(prefix: &str, detail: impl fmt::Display) -> LlmError {
    LlmError {
        message: format!("{prefix} {detail}"),
        status: None,
    }
}

/// Выполняет запрос к провайдеру. Потоковые фрагменты передаются в `on_item`
/// по мере прибытия; отмена проверяется перед каждым фрагментом.
pub async fn complete(
    request: &LlmRequest,
    cancel: &CancelFlag,
    on_item: &mut (dyn FnMut(StreamItem) + Send),
) -> Result<LlmReply, LlmError> {
    if request.model.trim().is_empty() {
        return Err(LlmError {
            message: "Не выбрана модель. Укажите её в настройках.".to_string(),
            status: None,
        });
    }
    let client = client(&request.provider)?;
    let http = Http {
        client: &client,
        api_key: request.api_key.trim(),
    };
    let mut reply = LlmReply::default();
    {
        let mut sink = |item: &StreamItem| match item {
            StreamItem::Text(text) => reply.content.push_str(text),
            StreamItem::Reasoning(text) => reply.reasoning.push_str(text),
            StreamItem::Usage(usage) => reply.usage = *usage,
        };
        let mut forward = |item: StreamItem| {
            sink(&item);
            on_item(item);
        };
        match request.provider.protocol {
            Protocol::OpenAi => {
                reply.tool_calls = openai::complete(&http, request, cancel, &mut forward).await?
            }
            Protocol::Responses => {
                reply.tool_calls = responses::complete(&http, request, cancel, &mut forward).await?
            }
            Protocol::Anthropic => {
                reply.tool_calls = anthropic::complete(&http, request, cancel, &mut forward).await?
            }
            Protocol::Gemini => {
                reply.tool_calls = gemini::complete(&http, request, cancel, &mut forward).await?
            }
        }
    }
    reply.content = reply.content.trim().to_string();
    Ok(reply)
}

/// Список моделей, который отдаёт сам провайдер.
pub async fn list_models(provider: &Provider, api_key: &str) -> Result<Vec<String>, LlmError> {
    let client = client(provider)?;
    let http = Http {
        client: &client,
        api_key: api_key.trim(),
    };
    let mut models = match provider.protocol {
        Protocol::OpenAi | Protocol::Responses => openai::list_models(&http, provider).await?,
        Protocol::Anthropic => anthropic::list_models(&http, provider).await?,
        Protocol::Gemini => gemini::list_models(&http, provider).await?,
    };
    models.sort();
    models.dedup();
    Ok(models)
}

/// Разделяет base URL на путь и строку запроса.
pub(crate) fn split_query(base: &str) -> (&str, &str) {
    match base.split_once('?') {
        Some((path, query)) => (path, query),
        None => (base, ""),
    }
}
