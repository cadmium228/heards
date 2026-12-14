//! Общие типы настроек. Все поля имеют значения по умолчанию, поэтому файл
//! настроек переживёт добавление новых полей в следующих версиях.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::util::new_id;

fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.max(min).min(max)
    } else {
        min
    }
}

pub const FISH_DEFAULT_BASE_URL: &str = "https://api.fish.audio";
pub const STT_DEFAULT_ENGINE: &str = "gigaam-v4-ctc-e2e";
pub const SEARCH_DEFAULT_URL: &str = "http://127.0.0.1:29483";

pub const DEFAULT_SYSTEM_PROMPT: &str = "Ты — «heards», голосовой ассистент на компьютере пользователя. \
Отвечай на языке запроса, чаще всего по-русски. Говори кратко и по существу: ответы часто не читают, а слушают. \
Избегай таблиц, эмодзи и сложной разметки. Если без кода или списка не обойтись — оформи их аккуратно.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    #[default]
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "responses")]
    Responses,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "gemini")]
    Gemini,
}

impl Protocol {
    pub fn default_base_url(self) -> &'static str {
        match self {
            Protocol::OpenAi | Protocol::Responses => "https://api.openai.com/v1",
            Protocol::Anthropic => "https://api.anthropic.com",
            Protocol::Gemini => "https://generativelanguage.googleapis.com",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomHeader {
    pub key: String,
    pub value: String,
}

/// Один LLM-провайдер: протокол, адрес и список известных моделей.
/// API-ключ в настройках не хранится — он лежит в системном хранилище.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub endpoint: Option<String>,
    pub models: Vec<String>,
    pub custom_headers: Vec<CustomHeader>,
    #[serde(alias = "verifyTLS")]
    pub verify_tls: bool,
}

impl Default for Provider {
    fn default() -> Self {
        Provider {
            id: new_id(),
            name: String::new(),
            protocol: Protocol::OpenAi,
            endpoint: None,
            base_url: String::new(),
            models: Vec::new(),
            custom_headers: Vec::new(),
            verify_tls: true,
        }
    }
}

impl Provider {
    pub fn openai_named(name: &str, base_url: &str) -> Self {
        Provider {
            name: name.to_string(),
            base_url: base_url.to_string(),
            ..Provider::default()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LlmSettings {
    pub providers: Vec<Provider>,
    pub active_provider: String,
    pub model: String,
    pub system_prompt: String,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub max_tokens: Option<u32>,
    pub context_messages: u32,
    pub reasoning_effort: Option<String>,
    pub stream: bool,
    pub auto_titles: bool,
}

impl Default for LlmSettings {
    fn default() -> Self {
        let provider = Provider::openai_named("OpenAI", Protocol::OpenAi.default_base_url());
        LlmSettings {
            active_provider: provider.id.clone(),
            providers: vec![provider],
            model: String::new(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            temperature: None,
            top_p: None,
            max_tokens: None,
            context_messages: 0,
            reasoning_effort: None,
            stream: true,
            auto_titles: true,
        }
    }
}

impl LlmSettings {
    pub fn provider(&self) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == self.active_provider)
    }

    pub fn provider_mut(&mut self) -> Option<&mut Provider> {
        self.providers
            .iter_mut()
            .find(|p| p.id == self.active_provider)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SttSettings {
    /// Идентификатор пакета моделей, например `gigaam-v4-ctc-e2e`.
    pub engine: String,
    /// `auto` или код языка для моделей со многими языками.
    pub language: String,
    /// Потоки ONNX Runtime; 0 — выбрать автоматически.
    pub threads: u8,
}

impl Default for SttSettings {
    fn default() -> Self {
        SttSettings {
            engine: STT_DEFAULT_ENGINE.to_string(),
            language: "auto".to_string(),
            threads: 0,
        }
    }
}

/// Настройки синтеза Fish Audio: модель, голос, формат и манера речи.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TtsSettings {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub voice_id: String,
    pub voice_title: String,
    pub voice_cover_image: String,
    pub format: String,
    pub latency: String,
    pub instructions: String,
    pub temperature: f32,
    pub top_p: f32,
    /// Последний список моделей, полученный от Fish Audio: запасной, когда сети нет.
    pub models: Vec<String>,
    pub default_model: String,
}

impl Default for TtsSettings {
    fn default() -> Self {
        TtsSettings {
            enabled: true,
            base_url: FISH_DEFAULT_BASE_URL.to_string(),
            model: "s3-pro".to_string(),
            voice_id: String::new(),
            voice_title: String::new(),
            voice_cover_image: String::new(),
            format: "wav".to_string(),
            latency: "balanced".to_string(),
            instructions: String::new(),
            temperature: 0.7,
            top_p: 0.7,
            models: Vec::new(),
            default_model: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceSettings {
    pub wake_word_enabled: bool,
    pub wake_word_model: String,
    pub wake_word_threshold: f32,
    pub auto_send: bool,
    pub silence_ms: u32,
    pub input_device: String,
    pub output_device: String,
    pub volume: f32,
    pub barge_in: bool,
    pub sounds: bool,
    /// Шумоподавление RNNoise до распознавания и wake word.
    pub noise_suppression: bool,
    /// Автоматическая подстройка громкости микрофона.
    pub auto_gain: bool,
    /// Подсвечивать произносимые слова в строке озвучивания.
    pub karaoke: bool,
    /// Глобальное сочетание для записи по удержанию.
    pub push_to_talk: String,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        VoiceSettings {
            wake_word_enabled: false,
            wake_word_model: String::new(),
            wake_word_threshold: 0.5,
            auto_send: true,
            silence_ms: 700,
            input_device: String::new(),
            output_device: String::new(),
            volume: 1.0,
            barge_in: true,
            sounds: true,
            noise_suppression: true,
            auto_gain: true,
            karaoke: true,
            push_to_talk: "Control+Alt+Space".to_string(),
        }
    }
}

/// Поведение чатов: когда начинать новый разговор после долгой паузы.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatsSettings {
    /// Секунды простоя, после которых следующее сообщение начнёт новый чат.
    /// `0` — продолжать текущий чат при любой паузе.
    pub new_chat_after_seconds: u32,
    /// Старое значение в минутах: переносим его при загрузке, чтобы настройка не потерялась.
    #[serde(rename = "newChatAfterMinutes", default, skip_serializing)]
    legacy_minutes: Option<u32>,
}

impl Default for ChatsSettings {
    fn default() -> Self {
        ChatsSettings {
            new_chat_after_seconds: 0,
            legacy_minutes: None,
        }
    }
}

/// Насколько строго агент спрашивает перед разрушительными действиями.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SafetyLevel {
    /// Голосом запрещать опасные команды, текстом спрашивать (прежнее поведение).
    Strict,
    /// Спрашивать перед опасным действием в любом режиме.
    #[default]
    Confirm,
    /// Выполнять сразу, без окна подтверждения.
    Off,
}

/// Агентский режим: модель может вызывать инструменты на этом компьютере.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentSettings {
    pub enabled: bool,
    /// Разрешить выполнение команд в терминале. Опасные команды всё равно
    /// проходят через выбранный уровень защиты.
    pub terminal: bool,
    pub safety: SafetyLevel,
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            enabled: false,
            terminal: true,
            safety: SafetyLevel::Confirm,
        }
    }
}

/// Поиск агента: локальный RustXNG/SearXNG, JSON API.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchSettings {
    /// Адрес SearXNG-совместимого сервера. Пусто — прямой запасной поиск.
    pub rustxng_url: String,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings {
            rustxng_url: SEARCH_DEFAULT_URL.to_string(),
        }
    }
}

/// Запуск приложения вместе с Windows.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StartupSettings {
    pub autostart: bool,
}

impl Default for StartupSettings {
    fn default() -> Self {
        StartupSettings { autostart: false }
    }
}

/// Анимированный маскот на рабочем столе.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MascotSettings {
    pub enabled: bool,
    /// Сторона прозрачного окна маскота в логических пикселях.
    pub size: u32,
}

impl Default for MascotSettings {
    fn default() -> Self {
        MascotSettings {
            enabled: false,
            size: 320,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    pub active_chat_id: Option<String>,
    pub sidebar_collapsed: bool,
    /// Ширина развёрнутой панели чатов в логических пикселях.
    pub sidebar_width: u32,
    pub llm: LlmSettings,
    pub stt: SttSettings,
    pub tts: TtsSettings,
    pub voice: VoiceSettings,
    pub chats: ChatsSettings,
    pub agent: AgentSettings,
    pub search: SearchSettings,
    pub mascot: MascotSettings,
    pub startup: StartupSettings,
}

impl Settings {
    /// Приводит значения в допустимые пределы: интерфейс может прислать что угодно.
    pub fn normalize(&mut self) -> String {
        let warnings: Vec<String> = Vec::new();
        let voice = &mut self.voice;
        voice.wake_word_model = voice.wake_word_model.trim().to_string();
        voice.input_device = voice.input_device.trim().to_string();
        voice.output_device = voice.output_device.trim().to_string();
        voice.wake_word_threshold = clamp(voice.wake_word_threshold, 0.1, 0.99);
        voice.push_to_talk = voice.push_to_talk.trim().to_string();
        voice.silence_ms = voice.silence_ms.clamp(200, 3000);
        voice.volume = clamp(voice.volume, 0.0, 1.0);
        let tts = &mut self.tts;
        tts.base_url = tts.base_url.trim().trim_end_matches('/').to_string();
        if tts.base_url.is_empty() {
            tts.base_url = FISH_DEFAULT_BASE_URL.to_string();
        }
        tts.model = tts.model.trim().to_string();
        tts.voice_id = tts.voice_id.trim().to_string();
        tts.temperature = clamp(tts.temperature, 0.0, 2.0);
        if let Some(minutes) = self.chats.legacy_minutes.take() {
            if self.chats.new_chat_after_seconds == 0 {
                self.chats.new_chat_after_seconds = minutes.saturating_mul(60);
            }
        }
        self.chats.new_chat_after_seconds = self.chats.new_chat_after_seconds.clamp(0, 604_800);
        if self.sidebar_width == 0 {
            self.sidebar_width = 304;
        }
        self.sidebar_width = self.sidebar_width.clamp(220, 460);
        self.mascot.size = self.mascot.size.clamp(160, 640);
        self.search.rustxng_url = self
            .search
            .rustxng_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        tts.top_p = clamp(tts.top_p, 0.0, 1.0);
        let llm = &mut self.llm;
        llm.model = llm.model.trim().to_string();
        for provider in &mut llm.providers {
            provider.name = provider.name.trim().to_string();
            provider.normalize_endpoint();
            // Провайдер без названия не выбрасывается: его ключ хранится под этим идентификатором.
            if provider.name.is_empty() {
                provider.name = "Провайдер".to_string();
            }
        }
        if llm.provider().is_none() {
            if let Some(first) = llm.providers.first() {
                llm.active_provider = first.id.clone();
            }
        }
        warnings.join(" ")
    }

    pub fn load(path: &Path) -> (Settings, Option<String>) {
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(settings) => (settings, None),
                Err(error) => (
                    Settings::default(),
                    Some(format!("Файл настроек повреждён: {error}")),
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Settings::default(), None)
            }
            Err(error) => (
                Settings::default(),
                Some(format!("Не удалось прочитать настройки: {error}")),
            ),
        }
    }

    /// Атомарная запись: во временный файл и переименованием поверх старого.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp: PathBuf = path.with_extension("json.tmp");
        let mut json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        json.push(b'\n');
        fs::write(&temp, json)?;
        fs::rename(&temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let json =
            br#"{"theme":"dark","llm":{"model":"gpt-4o-mini"},"chats":{"newChatAfterMinutes":45}}"#;
        let mut settings: Settings = serde_json::from_slice(json).unwrap();
        settings.normalize();
        assert_eq!(settings.theme, Theme::Dark);
        assert_eq!(settings.llm.model, "gpt-4o-mini");
        assert_eq!(settings.llm.providers.len(), 1);
        assert_eq!(settings.chats.new_chat_after_seconds, 2_700);
        assert_eq!(settings.tts.model, "s3-pro");
        assert_eq!(settings.voice.silence_ms, 700);
        assert!(!settings.agent.enabled);
        assert!(settings.agent.terminal);
    }

    #[test]
    fn roundtrip_keeps_values() {
        let mut settings = Settings::default();
        settings.llm.providers.push(Provider::openai_named(
            "Ollama",
            "http://127.0.0.1:11434/v1",
        ));
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.llm.providers.len(), 2);
        assert_eq!(back.llm.providers[1].name, "Ollama");
    }
}
