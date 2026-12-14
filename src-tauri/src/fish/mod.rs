//! Неофициальный клиент Fish Audio. Логика перенесена из Fish.audio Wrapper:
//! модели читаются из OpenAPI-схемы, голоса — из библиотеки, синтез идёт
//! потоком SSE вместе с таймингами слов.

pub mod cloning;
pub mod tts;
pub mod voices;

pub use tts::{StreamCallbacks, Synthesis, SynthesizeRequest, WordTiming};

use std::{sync::Mutex, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{downloader::read_limited, settings::FISH_DEFAULT_BASE_URL};

pub const PUBLIC_ASSET_BASE: &str = "https://public-platform.r2.fish.audio";
const USER_AGENT: &str = concat!("heards/", env!("CARGO_PKG_VERSION"));
const MAX_SCHEMA_BYTES: usize = 4 << 20;
const MAX_JSON_BYTES: usize = 16 << 20;
const MAX_ERROR_BYTES: usize = 1 << 20;
pub const MAX_AUDIO_BYTES: usize = 64 << 20;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceSample {
    pub title: String,
    pub text: String,
    pub audio_url: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Voice {
    pub id: String,
    pub title: String,
    pub description: String,
    pub cover_image: String,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub task_count: u32,
    /// `trained`, `training` и т. п.
    pub state: String,
    pub samples: Vec<VoiceSample>,
    pub author_id: String,
    pub author_name: String,
    pub source: String,
    pub licensed: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceFilter {
    /// `public`, `mine`, `liked` или `bookmarked`.
    pub scope: String,
    pub query: String,
    pub page: u32,
    pub page_size: u32,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePage {
    pub items: Vec<Voice>,
    pub total: u64,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TtsModel {
    pub id: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub models: Vec<TtsModel>,
    pub default_model: String,
}

pub struct FishClient {
    pub base_url: String,
    api_key: String,
    http: reqwest::Client,
    user_id: Mutex<Option<String>>,
    official_author: Mutex<Option<String>>,
}

impl FishClient {
    pub fn new(base_url: &str, api_key: &str) -> Self {
        let base_url = base_url.trim().trim_end_matches('/');
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5 * 60))
            .user_agent(USER_AGENT)
            .build()
            .unwrap_or_default();
        FishClient {
            base_url: if base_url.is_empty() {
                FISH_DEFAULT_BASE_URL.to_string()
            } else {
                base_url.to_string()
            },
            api_key: api_key.trim().to_string(),
            http,
            user_id: Mutex::new(None),
            official_author: Mutex::new(None),
        }
    }

    pub fn with_key(mut self, api_key: &str) -> Self {
        self.api_key = api_key.trim().to_string();
        self
    }

    pub fn has_key(&self) -> bool {
        !self.api_key.is_empty()
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .http
            .request(method, format!("{}{path}", self.base_url))
            .header(reqwest::header::USER_AGENT, USER_AGENT);
        if !self.api_key.is_empty() {
            builder = builder.bearer_auth(&self.api_key);
        }
        builder
    }

    /// Ключ не должен попадать в сообщения об ошибках и журналы.
    fn redact(&self, text: &str) -> String {
        if self.api_key.is_empty() {
            return text.to_string();
        }
        text.replace(&self.api_key, "[redacted]")
    }

    async fn failure(&self, response: reqwest::Response) -> String {
        let status = response.status();
        let body = read_limited(response, MAX_ERROR_BYTES)
            .await
            .unwrap_or_default();
        let mut detail = error_detail(&body);
        if detail.is_empty() {
            detail = "без пояснений".to_string();
        }
        let hint = match status.as_u16() {
            401 => " Проверьте API-ключ Fish Audio.",
            402 => " На балансе Fish Audio закончились кредиты.",
            403 => " У ключа нет доступа к этому действию.",
            404 => " Проверьте адрес API и выбранные модель или голос.",
            429 => " Превышен лимит запросов, повторите позже.",
            _ => "",
        };
        self.redact(&format!("Fish Audio: status {status}.{hint} {detail}"))
    }

    async fn check(&self, response: reqwest::Response) -> Result<reqwest::Response, String> {
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(self.failure(response).await)
        }
    }

    async fn get_json(&self, path: &str, limit: usize) -> Result<Value, String> {
        let response = self
            .check(
                self.request(reqwest::Method::GET, path)
                    .send()
                    .await
                    .map_err(|e| self.redact(&e.to_string()))?,
            )
            .await?;
        let body = read_limited(response, limit)
            .await
            .map_err(|e| self.redact(&e))?;
        serde_json::from_slice(&body)
            .map_err(|error| format!("Fish Audio прислал ответ не в формате JSON: {error}"))
    }

    /// Проверяет, что ключ действителен.
    pub async fn ping(&self) -> Result<(), String> {
        let response = self
            .request(reqwest::Method::GET, "/apikey/self")
            .send()
            .await
            .map_err(|error| format!("Не удалось подключиться к Fish Audio: {error}"))?;
        self.check(response).await.map(|_| ())
    }

    /// Читает список TTS-моделей и модель по умолчанию из актуальной OpenAPI-схемы.
    pub async fn discover_models(&self) -> Result<ModelCatalog, String> {
        let schema = self.get_json("/openapi.json", MAX_SCHEMA_BYTES).await?;
        models_from_schema(&schema)
    }
}

/// Достаёт из OpenAPI-схемы список TTS-моделей и модель по умолчанию.
fn models_from_schema(schema: &Value) -> Result<ModelCatalog, String> {
    let parameter = schema
        .pointer("/paths/~1v1~1tts/post/parameters")
        .and_then(Value::as_array)
        .and_then(|parameters| {
            parameters
                .iter()
                .find(|parameter| parameter.get("name").and_then(Value::as_str) == Some("model") && parameter.get("in").and_then(Value::as_str) == Some("header"))
        })
        .ok_or("В OpenAPI-схеме Fish Audio нет параметра model для POST /v1/tts. Введите ID модели вручную.")?;
    let values = parameter
        .pointer("/schema/enum")
        .and_then(Value::as_array)
        .ok_or("У параметра model в схеме нет списка значений. Введите ID модели вручную.")?;
    let default_model = parameter
        .pointer("/schema/default")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok(ModelCatalog {
        models: values
            .iter()
            .filter_map(|value| value.as_str().map(|id| TtsModel { id: id.to_string() }))
            .collect(),
        default_model,
    })
}

/// Достаёт из тела ошибки статус, сообщение и причину.
fn error_detail(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return text.trim().chars().take(300).collect();
    };
    let mut parts = Vec::new();
    if let Some(status) = value.get("status").filter(|status| !status.is_null()) {
        parts.push(format!("status {status}"));
    }
    if let Some(message) = value
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        parts.push(message.to_string());
    }
    if let Some(reason) = value
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
    {
        parts.push(format!("reason: {reason}"));
    }
    if parts.is_empty() {
        text.trim().chars().take(300).collect()
    } else {
        parts.join("; ")
    }
}

/// Ссылка на обложку: абсолютная https или путь на публичном CDN.
pub fn public_cover_url(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with("https://") {
        return raw.to_string();
    }
    if raw.contains("://") {
        return String::new();
    }
    format!("{PUBLIC_ASSET_BASE}/{}", raw.trim_start_matches('/'))
}

/// Ссылка на готовый пример голоса: только абсолютный https без ключа.
pub fn public_audio_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    (raw.starts_with("https://")).then(|| raw.to_string())
}

pub(crate) fn unique_strings(values: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .iter()
        .filter_map(|value| {
            let value = value.trim();
            let fresh = !value.is_empty() && seen.insert(value.to_lowercase());
            fresh.then(|| value.to_string())
        })
        .collect()
}

pub(crate) fn contains_fold(values: &[String], wanted: &str) -> bool {
    values
        .iter()
        .any(|value| value.eq_ignore_ascii_case(wanted))
}

/// Формат вывода: MIME-тип и расширение.
pub fn format_info(format: &str) -> Option<(&'static str, &'static str)> {
    match format {
        "wav" => Some(("audio/wav", "wav")),
        "pcm" => Some(("application/octet-stream", "pcm")),
        "mp3" => Some(("audio/mpeg", "mp3")),
        "opus" => Some(("audio/ogg", "opus")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_models_from_openapi_schema() {
        let schema = serde_json::json!({
            "paths": {"/v1/tts": {"post": {"parameters": [
                {"name": "model", "in": "header", "schema": {"enum": ["s1", "s3-pro", "s3-pro-free"], "default": "s3-pro"}},
                {"name": "text", "in": "query", "schema": {"enum": ["x"]}}
            ]}}}
        });
        let catalog = models_from_schema(&schema).unwrap();
        let ids: Vec<&str> = catalog
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect();
        assert_eq!(ids, ["s1", "s3-pro", "s3-pro-free"]);
        assert_eq!(catalog.default_model, "s3-pro");
        let broken = serde_json::json!({ "paths": {} });
        assert!(models_from_schema(&broken)
            .unwrap_err()
            .contains("параметра model"));
    }

    #[test]
    fn builds_public_urls() {
        assert_eq!(
            public_cover_url("coverimage/abc"),
            "https://public-platform.r2.fish.audio/coverimage/abc"
        );
        assert_eq!(
            public_cover_url("https://x.example/a.png"),
            "https://x.example/a.png"
        );
        assert_eq!(public_cover_url("http://insecure/a.png"), "");
        assert_eq!(public_audio_url("samples/a.wav"), None);
        assert_eq!(
            public_audio_url("https://cdn/a.wav").as_deref(),
            Some("https://cdn/a.wav")
        );
    }

    #[test]
    fn extracts_error_details() {
        assert_eq!(
            error_detail(br#"{"status": 402, "message": "no credit", "reason": "quota"}"#),
            "status 402; no credit; reason: quota"
        );
        assert_eq!(error_detail(b"plain text"), "plain text");
        assert_eq!(error_detail(b""), "");
    }

    #[test]
    fn deduplicates_case_insensitively() {
        assert_eq!(
            unique_strings(&["RU".into(), "ru ".into(), "en".into(), " ".into()]),
            vec!["RU", "en"]
        );
    }

    #[test]
    fn client_redacts_key_in_errors() {
        let client = FishClient::new("", "sk-secret");
        assert_eq!(client.base_url, FISH_DEFAULT_BASE_URL);
        assert_eq!(
            client.redact("token sk-secret leaked"),
            "token [redacted] leaked"
        );
    }
}
