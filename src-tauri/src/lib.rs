//! «heards» — голосовой ассистент для рабочего стола: чат с любой моделью,
//! распознавание речи GigaAM, синтез Fish Audio и wake word. Всё распознавание
//! работает локально; наружу уходят только запросы к выбранному провайдеру и Fish Audio.

pub mod audio;
pub mod chat;
pub mod commands;
pub mod downloader;
pub mod fish;
pub mod llm;
pub mod logging;
pub mod net;
pub mod search;
pub mod secrets;
pub mod settings;
pub mod speech_text;
pub mod state;
pub mod stt;
pub mod util;
pub mod vad;
pub mod voice;
pub mod wakeword;

use std::sync::Arc;

use tauri::Manager;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

/// Запасное сочетание, если в настройках пусто или строка не разобралась.
const DEFAULT_PUSH_TO_TALK: &str = "Control+Alt+Space";

/// Иконка окна: та же, что встроена в exe. Без неё панель задач может
/// показать стандартный значок Tauri вместо пигги.
fn window_icon() -> Option<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png")).ok()
}

/// Перевешивает запись-по-удержанию на новое сочетание. Пустая строка —
/// выключить. Старое сочетание снимается, чтобы не осталось двух активных.
pub(crate) fn bind_push_to_talk(app: &tauri::AppHandle, accelerator: &str) -> Result<(), String> {
    let manager = app.global_shortcut();
    manager
        .unregister_all()
        .map_err(|error| format!("не удалось снять старую клавишу: {error}"))?;
    let accelerator = accelerator.trim();
    if accelerator.is_empty() {
        return Ok(());
    }
    manager
        .on_shortcut(accelerator, push_to_talk_handler)
        .map_err(|error| format!("не удалось разобрать «{accelerator}»: {error}"))
}

fn push_to_talk_handler(app: &tauri::AppHandle, _shortcut: &Shortcut, event: ShortcutEvent) {
    let Some(state) = app.try_state::<Arc<state::AppState>>() else {
        return;
    };
    let mode = state.settings().voice.hotkey_mode;
    match mode {
        settings::HotkeyMode::Hold => {
            if event.state == ShortcutState::Pressed {
                if let Err(error) = state.voice.start_hold_listening() {
                    log::warn!("горячая клавиша: {error}");
                }
            } else {
                state.voice.stop_listening();
            }
        }
        settings::HotkeyMode::Toggle => {
            if event.state == ShortcutState::Pressed {
                if let Err(error) = state.voice.toggle_listening() {
                    log::warn!("горячая клавиша: {error}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Одиночная клавиша — законное сочетание; проверяем, что парсер её ест.
    #[test]
    fn single_key_hotkeys_parse() {
        for shortcut in ["Backslash", "F8", "Control+Alt+Space", "Shift+F9"] {
            shortcut
                .parse::<Shortcut>()
                .unwrap_or_else(|error| panic!("{shortcut}: {error}"));
        }
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .on_window_event(|window, event| {
            // Маскот — отдельное окно. Закрываем всё приложение целиком,
            // иначе главное окно закрывается, а прозрачное окно остаётся
            // и продолжает ловить клики.
            if matches!(event, tauri::WindowEvent::CloseRequested { .. })
                && window.label() == "main"
            {
                window.app_handle().exit(0);
            }
        })
        .setup(|app| {
            let state =
                state::AppState::new(app.handle().clone()).map_err(std::io::Error::other)?;
            app.manage(Arc::clone(&state));
            // Главное окно создаётся только после регистрации состояния. Иначе
            // вебвью успевает вызвать get_state раньше .manage() и показывает
            // «state not managed» вместо интерфейса.
            let main = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "main")
                .cloned()
                .ok_or_else(|| std::io::Error::other("в конфигурации нет главного окна"))?;
            let mut builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &main)
                .map_err(std::io::Error::other)?;
            if let Some(icon) = window_icon() {
                builder = builder.icon(icon).map_err(std::io::Error::other)?;
            }
            builder.build().map_err(std::io::Error::other)?;
            let configured = state.settings().voice.push_to_talk.clone();
            if let Err(error) = bind_push_to_talk(app.handle(), &configured) {
                log::warn!("горячая клавиша «{configured}»: {error}");
                if configured != DEFAULT_PUSH_TO_TALK {
                    let _ = state.update_settings(|settings| {
                        settings.voice.push_to_talk = DEFAULT_PUSH_TO_TALK.to_string();
                    });
                    if let Err(fallback) = bind_push_to_talk(app.handle(), DEFAULT_PUSH_TO_TALK) {
                        log::warn!("запасная горячая клавиша: {fallback}");
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::subscribe,
            commands::get_state,
            commands::save_settings,
            commands::set_llm_key,
            commands::forget_llm_key,
            commands::llm_fetch_models,
            commands::llm_test,
            commands::set_fish_key,
            commands::forget_fish_key,
            commands::fish_ping,
            commands::tts_models,
            commands::tts_voices,
            commands::tts_voice_languages,
            commands::tts_preview,
            commands::tts_speak_text,
            commands::tts_speak_message,
            commands::tts_stop,
            commands::tts_save_audio,
            commands::tts_pick_clone_files,
            commands::tts_clone_voice,
            commands::stt_models,
            commands::stt_install,
            commands::stt_cancel_install,
            commands::stt_remove,
            commands::stt_load,
            commands::stt_transcribe_file,
            commands::wakeword_models,
            commands::wakeword_install,
            commands::wakeword_cancel_install,
            commands::wakeword_remove,
            commands::wakeword_import,
            commands::wakeword_probe,
            commands::audio_devices,
            commands::pick_audio_file,
            commands::audio_test_output,
            commands::audio_test_input,
            commands::chats_list,
            commands::chat_create,
            commands::chat_set_active,
            commands::chat_get,
            commands::chat_rename,
            commands::chat_delete,
            commands::chats_clear,
            commands::chat_send,
            commands::chat_regenerate,
            commands::chat_stop,
            commands::voice_start,
            commands::voice_stop,
            commands::voice_cancel,
            commands::open_external,
            commands::open_folder
        ])
        .build(tauri::generate_context!())
        .expect("не удалось запустить приложение")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app_handle.try_state::<Arc<state::AppState>>() {
                    state.shutdown_search();
                }
            }
        });
}
