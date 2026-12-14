//! Перенос настроек из Fish.audio Wrapper (репозиторий fish-audio-wrapper).
//! Читаются только параметры синтеза; API-ключ переносится отдельно и только
//! по явному запросу пользователя.

use std::path::PathBuf;

use serde::Deserialize;

use crate::{
    secrets::{WRAPPER_ACCOUNT, WRAPPER_SERVICE},
    settings::TtsSettings,
};

fn config_dir() -> Option<PathBuf> {
    // Go-приложение кладёт настройки в `os.UserConfigDir()`: на Windows это `%APPDATA%`.
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("FishAudioWrapper"))
}

fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.json"))
}

/// Установлены ли рядом Fish.audio Wrapper с сохранёнными настройками.
pub fn settings_available() -> bool {
    settings_path().is_some_and(|path| path.is_file())
}

fn read() -> Result<Wrapper, String> {
    let path = settings_path().ok_or("Не удалось найти каталог настроек Fish.audio Wrapper.")?;
    let bytes = std::fs::read(&path)
        .map_err(|error| format!("Не удалось прочитать настройки Fish.audio Wrapper: {error}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("Настройки Fish.audio Wrapper повреждены: {error}"))
}

#[derive(Default, Deserialize)]
struct Wrapper {
    #[serde(default)]
    preferences: Preferences,
    #[serde(default)]
    models: Vec<Model>,
    #[serde(default)]
    default_model: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preferences {
    model: String,
    voice_id: String,
    voice_title: String,
    voice_cover_image: String,
    format: String,
    instructions: String,
}

#[derive(Default, Deserialize)]
struct Model {
    id: String,
}

/// Что перенесено из Fish.audio Wrapper.
pub struct Imported {
    pub voice_title: String,
    pub model: String,
}

/// Переносит голос, модель, формат и указания. Свои настройки не трогает
/// только в том случае, если в Wrapper пусто.
pub fn import_tts(settings: &mut TtsSettings) -> Result<Imported, String> {
    let wrapper = read()?;
    let preferences = wrapper.preferences;
    let models: Vec<String> = wrapper
        .models
        .into_iter()
        .map(|model| model.id)
        .filter(|id| !id.is_empty())
        .collect();
    if !models.is_empty() {
        settings.models = models;
    }
    if !wrapper.default_model.is_empty() {
        settings.default_model = wrapper.default_model;
    }
    if !preferences.model.trim().is_empty() {
        settings.model = preferences.model.trim().to_string();
    }
    if !preferences.voice_id.trim().is_empty() {
        settings.voice_id = preferences.voice_id.trim().to_string();
        settings.voice_title = preferences.voice_title.trim().to_string();
        settings.voice_cover_image = preferences.voice_cover_image.trim().to_string();
    }
    if !preferences.format.is_empty() {
        settings.format = preferences.format.to_ascii_lowercase();
    }
    settings.instructions = preferences.instructions.trim().to_string();
    Ok(Imported {
        voice_title: settings.voice_title.clone(),
        model: settings.model.clone(),
    })
}

/// Сохранён ли в Wrapper ключ Fish Audio (сам ключ не читается).
pub fn key_available() -> bool {
    keyring::Entry::new(WRAPPER_SERVICE, WRAPPER_ACCOUNT)
        .and_then(|entry| entry.get_password().map(|secret| !secret.trim().is_empty()))
        .unwrap_or(false)
}

/// Есть ли что переносить из Fish.audio Wrapper.
pub fn summary() -> WrapperSummary {
    WrapperSummary {
        settings: settings_available(),
        key: key_available(),
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrapperSummary {
    pub settings: bool,
    pub key: bool,
}
