//! Команды для интерфейса. Здесь только проверка аргументов и вызовы ядра:
//! вся логика живёт в остальных модулях.
//!
//! Асинхронные команды получают `AppHandle`, а не `State`: так будущее команды
//! владеет собственным `Arc<AppState>` и ничего не заимствует на время `await`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::json;
use tauri::{ipc::Channel, AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::{
    audio::{devices, resample::Resampler, wav},
    chat::{Chat, ChatSummary, Message, MessageSource},
    downloader::DownloadProgress,
    fish::{
        self,
        cloning::{CloneRequest, CloneSample},
        FishClient, ModelCatalog, SynthesizeRequest, Voice, VoiceFilter, VoicePage,
    },
    llm::{self, ChatMessage, LlmRequest, Role},
    secrets::{SecretKind, SecretStatus},
    settings::{Provider, Settings},
    state::AppState,
    stt::ModelStatus,
    util::{CancelFlag, CmdResult},
    wakeword::WakeStatus,
    wrapper,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevicesView {
    inputs: Vec<devices::DeviceInfo>,
    outputs: Vec<devices::DeviceInfo>,
}

/// Всё, что интерфейсу нужно знать при старте.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    settings: Settings,
    first_run: bool,
    /// Наличие ключей по идентификатору провайдера и `fish` для Fish Audio; сами ключи не отдаются.
    secrets: HashMap<String, SecretStatus>,
    chats: Vec<ChatSummary>,
    stt_models: Vec<ModelStatus>,
    wake_models: Vec<WakeStatus>,
    devices: DevicesView,
    output_available: bool,
    stt_default_threads: usize,
    wrapper: wrapper::WrapperSummary,
}

fn secrets_view(state: &AppState) -> HashMap<String, SecretStatus> {
    let mut view: HashMap<String, SecretStatus> = state
        .settings()
        .llm
        .providers
        .iter()
        .map(|provider| {
            (
                provider.id.clone(),
                state.secrets.status(&SecretKind::Llm(provider.id.clone())),
            )
        })
        .collect();
    view.insert(
        "fish".to_string(),
        state.secrets.status(&SecretKind::FishAudio),
    );
    view
}

fn devices_view() -> DevicesView {
    DevicesView {
        inputs: devices::list_inputs(),
        outputs: devices::list_outputs(),
    }
}

fn snapshot(state: &AppState) -> Snapshot {
    Snapshot {
        settings: state.settings(),
        first_run: state.first_run,
        secrets: secrets_view(state),
        chats: state.chats.list(),
        stt_models: state.stt.status(),
        wake_models: state.wake.status(),
        devices: devices_view(),
        output_available: state.playback.is_available(),
        stt_default_threads: crate::stt::default_threads(),
        wrapper: wrapper::summary(),
    }
}

fn secret_view(state: &AppState, kind: &SecretKind) -> SecretStatus {
    state.secrets.status(kind)
}

/// Собственная ссылка на состояние для асинхронной команды.
fn app_state(app: &AppHandle) -> Arc<AppState> {
    Arc::clone(app.state::<Arc<AppState>>().inner())
}

fn with_default_base(mut provider: Provider) -> Provider {
    if provider.base_url.trim().is_empty() {
        provider.base_url = provider.protocol.default_base_url().to_string();
    }
    provider
}

/// Ключ провайдера: явный (ещё не сохранён) или сохранённый.
fn llm_key(state: &AppState, provider: &Provider, api_key: Option<String>) -> String {
    let supplied = api_key.unwrap_or_default();
    if !supplied.trim().is_empty() {
        return supplied.trim().to_string();
    }
    state
        .secrets
        .get(&SecretKind::Llm(provider.id.clone()))
        .unwrap_or_default()
}

fn supplied(api_key: Option<String>) -> Option<String> {
    api_key
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

/// Клиент Fish Audio и шаблон запроса синтеза по текущим настройкам.
pub(crate) fn fish_setup(
    state: &AppState,
    api_key: Option<String>,
) -> Result<(FishClient, SynthesizeRequest), String> {
    let tts = state.settings().tts;
    let api_key = supplied(api_key)
        .or_else(|| state.secrets.get(&SecretKind::FishAudio))
        .unwrap_or_default();
    if api_key.is_empty() {
        return Err(
            "Нет API-ключа Fish Audio. Добавьте его в настройках синтеза речи.".to_string(),
        );
    }
    if tts.model.trim().is_empty() {
        return Err("Не выбрана модель Fish Audio.".to_string());
    }
    let client = FishClient::new(&tts.base_url, &api_key);
    let request = SynthesizeRequest {
        text: String::new(),
        instructions: tts.instructions,
        model: tts.model.trim().to_string(),
        voice_id: tts.voice_id.trim().to_string(),
        format: tts.format,
        latency: tts.latency,
        temperature: tts.temperature,
        top_p: tts.top_p,
    };
    Ok((client, request))
}

fn fish_client(state: &AppState, api_key: Option<String>) -> Result<FishClient, String> {
    Ok(fish_setup(state, api_key)?.0)
}

fn find_message(state: &AppState, chat_id: &str, message_id: &str) -> Result<Message, String> {
    state
        .chats
        .get(chat_id)
        .and_then(|chat| {
            chat.messages
                .into_iter()
                .find(|message| message.id == message_id)
        })
        .ok_or_else(|| "Сообщение не найдено.".to_string())
}

fn set_active_chat(state: &AppState, id: Option<String>) -> CmdResult<()> {
    if id.as_ref().is_some_and(|id| state.chats.get(id).is_none()) {
        return Err("Чат не найден.".to_string());
    }
    state.update_settings(|settings| settings.active_chat_id = id.clone())?;
    state.voice.set_target_chat(id);
    Ok(())
}

fn save_key(
    state: &AppState,
    kind: &SecretKind,
    api_key: String,
    remember: bool,
) -> CmdResult<SecretStatus> {
    if api_key.trim().is_empty() {
        return Err("Ключ пустой.".to_string());
    }
    state.secrets.set(kind, &api_key, remember)?;
    Ok(secret_view(state, kind))
}

#[tauri::command]
pub(crate) fn subscribe(state: State<'_, Arc<AppState>>, channel: Channel<serde_json::Value>) {
    state.notifier.set(channel);
}

#[tauri::command]
pub(crate) fn get_state(state: State<'_, Arc<AppState>>) -> Snapshot {
    snapshot(&state)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsSaved {
    /// Настройки после приведения к допустимым пределам — интерфейс принимает их как есть.
    settings: Settings,
    /// Что пришлось поправить, если пришлось.
    warning: Option<String>,
}

#[tauri::command]
pub(crate) fn save_settings(
    state: State<'_, Arc<AppState>>,
    settings: Settings,
) -> CmdResult<SettingsSaved> {
    let mut settings = settings;
    let mut warning = settings.normalize();
    let previous = state.settings();
    let providers: Vec<String> = settings
        .llm
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect();
    state.secrets.forget_missing_llm(&providers);
    if settings
        .active_chat_id
        .as_ref()
        .is_some_and(|id| state.chats.get(id).is_none())
    {
        settings.active_chat_id = None;
        state.voice.set_target_chat(None);
    }
    let output_changed = settings.voice.output_device != previous.voice.output_device;
    if settings.voice.push_to_talk != previous.voice.push_to_talk {
        if let Err(error) = crate::bind_push_to_talk(&state.app, &settings.voice.push_to_talk) {
            settings.voice.push_to_talk = previous.voice.push_to_talk.clone();
            let _ = crate::bind_push_to_talk(&state.app, &settings.voice.push_to_talk);
            if !warning.is_empty() {
                warning.push(' ');
            }
            warning.push_str(&format!("Горячая клавиша не изменена: {error}."));
        }
    }
    state.update_settings(|current| *current = settings.clone())?;
    if output_changed {
        state.apply_output_device(&settings)?;
    }
    Ok(SettingsSaved {
        settings,
        warning: (!warning.is_empty()).then_some(warning),
    })
}

#[tauri::command]
pub(crate) fn set_llm_key(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    api_key: String,
    remember: bool,
) -> CmdResult<SecretStatus> {
    save_key(&state, &SecretKind::Llm(provider_id), api_key, remember)
}

#[tauri::command]
pub(crate) fn forget_llm_key(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
) -> CmdResult<SecretStatus> {
    let kind = SecretKind::Llm(provider_id);
    state.secrets.delete(&kind)?;
    Ok(secret_view(&state, &kind))
}

#[tauri::command]
pub(crate) async fn llm_fetch_models(
    app: AppHandle,
    provider: Provider,
    api_key: Option<String>,
) -> CmdResult<Vec<String>> {
    let state = app_state(&app);
    let provider = with_default_base(provider);
    let key = llm_key(&state, &provider, api_key);
    let models = llm::list_models(&provider, &key)
        .await
        .map_err(|error| error.message)?;
    if models.is_empty() {
        return Err(
            "Провайдер вернул пустой список моделей. Впишите название модели вручную.".to_string(),
        );
    }
    let provider_id = provider.id.clone();
    if state
        .settings()
        .llm
        .providers
        .iter()
        .any(|saved| saved.id == provider_id)
    {
        let _ = state.patch_provider(&provider_id, |saved| saved.models = models.clone());
    }
    Ok(models)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LlmTest {
    text: String,
    latency_ms: u128,
}

#[tauri::command]
pub(crate) async fn llm_test(
    app: AppHandle,
    provider: Provider,
    api_key: Option<String>,
    model: String,
) -> CmdResult<LlmTest> {
    let state = app_state(&app);
    let provider = with_default_base(provider);
    let request = LlmRequest {
        api_key: llm_key(&state, &provider, api_key),
        provider,
        model: model.trim().to_string(),
        messages: vec![ChatMessage::new(
            Role::User,
            "Ответь ровно одним словом: готово.",
        )],
        temperature: None,
        top_p: None,
        max_tokens: Some(64),
        reasoning_effort: None,
        stream: false,
        tools: Vec::new(),
    };
    let started = Instant::now();
    let reply = llm::complete(&request, &CancelFlag::default(), &mut |_| {})
        .await
        .map_err(|error| error.message)?;
    let text = crate::chat::truncate(reply.content.trim(), 200);
    if text.is_empty() {
        return Err(
            "Модель ответила пустым сообщением. Проверьте название модели или попробуйте другую."
                .to_string(),
        );
    }
    Ok(LlmTest {
        text,
        latency_ms: started.elapsed().as_millis(),
    })
}

#[tauri::command]
pub(crate) fn set_fish_key(
    state: State<'_, Arc<AppState>>,
    api_key: String,
    remember: bool,
) -> CmdResult<SecretStatus> {
    save_key(&state, &SecretKind::FishAudio, api_key, remember)
}

#[tauri::command]
pub(crate) fn forget_fish_key(state: State<'_, Arc<AppState>>) -> CmdResult<SecretStatus> {
    state.secrets.delete(&SecretKind::FishAudio)?;
    Ok(secret_view(&state, &SecretKind::FishAudio))
}

#[tauri::command]
pub(crate) async fn fish_ping(app: AppHandle, api_key: Option<String>) -> CmdResult<()> {
    fish_client(&app_state(&app), api_key)?.ping().await
}

#[tauri::command]
pub(crate) fn import_fish_key_from_wrapper(
    state: State<'_, Arc<AppState>>,
    remember: bool,
) -> CmdResult<SecretStatus> {
    state.secrets.import_fish_key_from_wrapper(remember)?;
    Ok(secret_view(&state, &SecretKind::FishAudio))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WrapperImport {
    voice_title: String,
    model: String,
}

#[tauri::command]
pub(crate) fn import_wrapper_tts_settings(
    state: State<'_, Arc<AppState>>,
) -> CmdResult<WrapperImport> {
    let imported = state.update_settings(|settings| wrapper::import_tts(&mut settings.tts))??;
    Ok(WrapperImport {
        voice_title: imported.voice_title,
        model: imported.model,
    })
}

#[tauri::command]
pub(crate) async fn tts_models(app: AppHandle, api_key: Option<String>) -> CmdResult<ModelCatalog> {
    let state = app_state(&app);
    let catalog = fish_client(&state, api_key)?.discover_models().await?;
    let ids: Vec<String> = catalog
        .models
        .iter()
        .map(|model| model.id.clone())
        .collect();
    let default_model = catalog.default_model.clone();
    state.update_settings(|settings| {
        settings.tts.models = ids;
        if !default_model.is_empty() {
            settings.tts.default_model = default_model;
        }
        if settings.tts.model.trim().is_empty() && !settings.tts.default_model.is_empty() {
            settings.tts.model = settings.tts.default_model.clone();
        }
    })?;
    Ok(catalog)
}

#[tauri::command]
pub(crate) async fn tts_voices(
    app: AppHandle,
    filter: VoiceFilter,
    api_key: Option<String>,
) -> CmdResult<VoicePage> {
    fish_client(&app_state(&app), api_key)?
        .search_voices(&filter)
        .await
}

#[tauri::command]
pub(crate) async fn tts_voice_languages(
    app: AppHandle,
    api_key: Option<String>,
) -> CmdResult<Vec<String>> {
    fish_client(&app_state(&app), api_key)?
        .voice_languages()
        .await
}

/// Проигрывает короткий пример голоса из карточки в библиотеке.
#[tauri::command]
pub(crate) async fn tts_preview(
    app: AppHandle,
    voice_id: String,
    text: Option<String>,
) -> CmdResult<()> {
    let state = app_state(&app);
    let (client, mut request) = fish_setup(&state, None)?;
    request.voice_id = voice_id.trim().to_string();
    request.text = text
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| PREVIEW_TEXT.to_string());
    request.format = "wav".to_string();
    let (bytes, _, _) = client.synthesize(&request).await?;
    let (info, samples) = wav::decode(&bytes)?;
    state.stop_speech();
    let mut track = state.playback.new_track(info.sample_rate);
    track.push(&samples);
    track.finish();
    Ok(())
}

const PREVIEW_TEXT: &str = "Привет! Так звучит этот голос.";

#[tauri::command]
pub(crate) async fn tts_speak_text(app: AppHandle, text: String) -> CmdResult<()> {
    app_state(&app).speak_text(&text).await
}

#[tauri::command]
pub(crate) async fn tts_speak_message(
    app: AppHandle,
    chat_id: String,
    message_id: String,
) -> CmdResult<()> {
    let state = app_state(&app);
    let message = find_message(&state, &chat_id, &message_id)?;
    if message.content.trim().is_empty() {
        return Err("Сообщение пустое — нечего озвучивать.".to_string());
    }
    state.speak_text(&message.content).await
}

#[tauri::command]
pub(crate) fn tts_stop(state: State<'_, Arc<AppState>>) {
    state.stop_speech();
}

/// Сохраняет сообщение как аудиофайл. `None` — пользователь закрыл диалог.
#[tauri::command]
pub(crate) async fn tts_save_audio(
    app: AppHandle,
    chat_id: String,
    message_id: String,
) -> CmdResult<Option<String>> {
    let state = app_state(&app);
    let message = find_message(&state, &chat_id, &message_id)?;
    let plain = crate::speech_text::to_speech(&message.content);
    if plain.trim().is_empty() {
        return Err("Сообщение пустое — нечего сохранять.".to_string());
    }
    let (client, mut request) = fish_setup(&state, None)?;
    let extension = fish::format_info(&request.format)
        .map(|(_, extension)| extension)
        .unwrap_or("wav");
    let file_name = format!(
        "{}-{message_id}.{extension}",
        crate::chat::truncate(&message.content, 24)
            .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\n'], " ")
    );
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name(file_name)
            .add_filter("Аудио", &[extension])
            .blocking_save_file()
    })
    .await
    .map_err(|error| error.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path: PathBuf = chosen.into_path().map_err(|error| error.to_string())?;
    request.text = plain;
    let (audio, _, _) = client.synthesize(&request).await?;
    std::fs::write(&path, audio).map_err(|error| format!("Не удалось записать файл: {error}"))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

#[tauri::command]
pub(crate) async fn tts_pick_clone_files(app: AppHandle) -> Vec<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let files = app
            .dialog()
            .file()
            .add_filter("Аудио", &["wav", "mp3", "m4a", "opus"])
            .set_title("Аудио для клонирования голоса")
            .blocking_pick_files();
        files
            .unwrap_or_default()
            .into_iter()
            .filter_map(|file| file.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn tts_clone_voice(
    app: AppHandle,
    title: String,
    description: String,
    paths: Vec<String>,
    enhance_audio_quality: bool,
    generate_sample: bool,
) -> CmdResult<Voice> {
    let state = app_state(&app);
    let mut samples = Vec::new();
    for path in &paths {
        let path = Path::new(path);
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        let content_type = fish::cloning::audio_content_type(extension)
            .ok_or_else(|| {
                format!(
                    "Формат файла «{}» не поддерживается: нужны WAV, MP3, M4A или OPUS.",
                    path.display()
                )
            })?
            .to_string();
        let data = std::fs::read(path)
            .map_err(|error| format!("Не удалось прочитать {}: {error}", path.display()))?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sample.wav".to_string());
        samples.push(CloneSample {
            name,
            content_type,
            data,
        });
    }
    let request = CloneRequest {
        title,
        description,
        samples,
        enhance_audio_quality,
        generate_sample,
    };
    fish_client(&state, None)?.clone_voice(&request).await
}

#[tauri::command]
pub(crate) fn stt_models(state: State<'_, Arc<AppState>>) -> Vec<ModelStatus> {
    state.stt.status()
}

#[tauri::command]
pub(crate) async fn stt_install(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app_state(&app);
    let model_id = id.clone();
    let notifier = Arc::clone(&state.notifier);
    let progress = move |progress: DownloadProgress| {
        notifier.emit("stt/progress", json!({ "id": model_id, "received": progress.received, "total": progress.total, "finished": progress.finished }));
    };
    state.stt.install(&id, &progress).await
}

#[tauri::command]
pub(crate) fn stt_cancel_install(state: State<'_, Arc<AppState>>) {
    state.stt.cancel_install();
}

#[tauri::command]
pub(crate) fn stt_remove(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> CmdResult<Vec<ModelStatus>> {
    state.stt.remove(&id)?;
    Ok(state.stt.status())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoadReport {
    model: String,
    elapsed_ms: u128,
}

/// Загружает модель распознавания в память заранее и отдаёт время загрузки.
#[tauri::command]
pub(crate) async fn stt_load(app: AppHandle) -> CmdResult<LoadReport> {
    let state = app_state(&app);
    let (engine, threads) = {
        let settings = state.settings();
        (settings.stt.engine.clone(), settings.stt.threads)
    };
    let stt = Arc::clone(&state.stt);
    let model = engine.clone();
    let started = Instant::now();
    let loaded = tauri::async_runtime::spawn_blocking(move || stt.load(&model, threads))
        .await
        .map_err(|error| error.to_string())??;
    *crate::util::write_lock(&state.voice.shared.engine) = Some(loaded);
    Ok(LoadReport {
        model: engine,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Transcript {
    text: String,
    duration_ms: u64,
    elapsed_ms: u128,
}

/// Распознаёт WAV-файл любой частоты, моно или стерео.
#[tauri::command]
pub(crate) async fn stt_transcribe_file(app: AppHandle, path: String) -> CmdResult<Transcript> {
    let state = app_state(&app);
    let bytes =
        std::fs::read(&path).map_err(|error| format!("Не удалось прочитать файл: {error}"))?;
    let (info, samples) = tauri::async_runtime::spawn_blocking(move || wav::decode(&bytes))
        .await
        .map_err(|error| error.to_string())??;
    if samples.is_empty() {
        return Err("В файле нет звука.".to_string());
    }
    let mono = if info.sample_rate == 16_000 {
        samples
    } else {
        let mut resampler = Resampler::new(info.sample_rate, 16_000, 1);
        let mut out = resampler.process(&samples);
        out.extend(resampler.flush());
        out
    };
    let duration_ms = mono.len() as u64 * 1000 / 16_000;
    let (model, threads, language) = {
        let settings = state.settings();
        (
            settings.stt.engine.clone(),
            settings.stt.threads,
            settings.stt.language.clone(),
        )
    };
    let stt = Arc::clone(&state.stt);
    let started = Instant::now();
    let (engine, text) = tauri::async_runtime::spawn_blocking(move || {
        let engine = stt.load(&model, threads)?;
        let text = engine.transcribe(&mono, &language)?;
        Ok::<_, String>((engine, text))
    })
    .await
    .map_err(|error| error.to_string())??;
    *crate::util::write_lock(&state.voice.shared.engine) = Some(engine);
    Ok(Transcript {
        text,
        duration_ms,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

#[tauri::command]
pub(crate) fn wakeword_models(state: State<'_, Arc<AppState>>) -> Vec<WakeStatus> {
    state.wake.status()
}

#[tauri::command]
pub(crate) async fn wakeword_install(app: AppHandle, id: String) -> CmdResult<()> {
    let state = app_state(&app);
    let model_id = id.clone();
    let notifier = Arc::clone(&state.notifier);
    let progress = move |progress: DownloadProgress| {
        notifier.emit("wakeword/progress", json!({ "id": model_id, "received": progress.received, "total": progress.total, "finished": progress.finished }));
    };
    state.wake.install(&id, &progress).await
}

#[tauri::command]
pub(crate) fn wakeword_cancel_install(state: State<'_, Arc<AppState>>) {
    state.wake.cancel_install();
}

#[tauri::command]
pub(crate) fn wakeword_remove(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> CmdResult<Vec<WakeStatus>> {
    state.wake.remove(&id)?;
    if state.settings().voice.wake_word_model == id {
        *crate::util::unlock(&state.voice.shared.detector) = None;
    }
    Ok(state.wake.status())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WakeImport {
    name: String,
    bytes: u64,
}

/// Подключает обученный самостоятельно классификатор openWakeWord. `None` — диалог закрыт.
#[tauri::command]
pub(crate) async fn wakeword_import(app: AppHandle) -> CmdResult<Option<WakeImport>> {
    let state = app_state(&app);
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter("Модель openWakeWord", &["onnx"])
            .set_title("Классификатор wake word")
            .blocking_pick_file()
    })
    .await
    .map_err(|error| error.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path: PathBuf = chosen.into_path().map_err(|error| error.to_string())?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    state.wake.install_custom(&path)?;
    *crate::util::unlock(&state.voice.shared.detector) = None;
    Ok(Some(WakeImport { name, bytes }))
}

/// На несколько секунд включает проверку wake word: слушатель отдаёт оценку
/// детектора с каждым кадром (`voice/wake-score`), так что порог подбирают на живом звуке.
#[tauri::command]
pub(crate) async fn wakeword_probe(app: AppHandle, seconds: f64) -> CmdResult<()> {
    let state = app_state(&app);
    let seconds = seconds.clamp(3.0, 30.0);
    state.voice.shared.probing.store(true, Ordering::Release);
    state.notifier.emit(
        "voice/wake-probe",
        json!({ "active": true, "seconds": seconds }),
    );
    if let Err(error) = state.voice.load_detector().await {
        state.voice.shared.probing.store(false, Ordering::Release);
        state
            .notifier
            .emit("voice/wake-probe", json!({ "active": false }));
        return Err(error);
    }
    state.voice.ensure_listener();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs_f64(seconds)).await;
        state.voice.shared.probing.store(false, Ordering::Release);
        state
            .notifier
            .emit("voice/wake-probe", json!({ "active": false }));
    });
    Ok(())
}

/// Открывает диалог выбора WAV-файла. `None` — диалог закрыт.
#[tauri::command]
pub(crate) async fn pick_audio_file(app: AppHandle) -> CmdResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let chosen = app
            .dialog()
            .file()
            .add_filter("Звук", &["wav"])
            .set_title("Выберите WAV-файл")
            .blocking_pick_file();
        Ok::<_, String>(
            chosen
                .and_then(|file| file.into_path().ok())
                .map(|path| path.to_string_lossy().into_owned()),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn audio_devices() -> DevicesView {
    devices_view()
}

#[tauri::command]
pub(crate) fn audio_test_output(state: State<'_, Arc<AppState>>) {
    state.voice.earcon(0);
}

/// Записывает три секунды звука с микрофона (после шумоподавления) и проигрывает.
#[tauri::command]
pub(crate) fn audio_test_input(state: State<'_, Arc<AppState>>) -> CmdResult<()> {
    state.voice.test_microphone()
}

#[tauri::command]
pub(crate) fn chats_list(state: State<'_, Arc<AppState>>) -> Vec<ChatSummary> {
    state.chats.list()
}

#[tauri::command]
pub(crate) fn chat_create(state: State<'_, Arc<AppState>>) -> CmdResult<Chat> {
    let chat = state.chats.create(&state.settings().llm.model);
    set_active_chat(&state, Some(chat.id.clone()))?;
    Ok(chat)
}

#[tauri::command]
pub(crate) fn chat_set_active(
    state: State<'_, Arc<AppState>>,
    chat_id: Option<String>,
) -> CmdResult<()> {
    set_active_chat(&state, chat_id)
}

#[tauri::command]
pub(crate) fn chat_get(state: State<'_, Arc<AppState>>, chat_id: String) -> CmdResult<Chat> {
    state
        .chats
        .get(&chat_id)
        .ok_or_else(|| "Чат не найден.".to_string())
}

#[tauri::command]
pub(crate) fn chat_rename(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
    title: String,
) -> CmdResult<ChatSummary> {
    state.chats.rename(&chat_id, &title)
}

/// Удаляет чат; активным становится самый свежий из оставшихся.
#[tauri::command]
pub(crate) fn chat_delete(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
) -> CmdResult<Vec<ChatSummary>> {
    state.cancel_run(&chat_id);
    state.chats.delete(&chat_id)?;
    if state.settings().active_chat_id.as_deref() == Some(chat_id.as_str()) {
        let next = state.chats.list().first().map(|summary| summary.id.clone());
        set_active_chat(&state, next)?;
    }
    Ok(state.chats.list())
}

/// Удаляет все чаты: активным становится «никакой», история стирается с диска.
#[tauri::command]
pub(crate) fn chats_clear(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<ChatSummary>> {
    state.cancel_all_runs();
    state.stop_speech();
    state.chats.clear_all()?;
    set_active_chat(&state, None)?;
    Ok(state.chats.list())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SentTurn {
    /// Записанный вопрос.
    user: Message,
    /// Заготовка ответа: текст придёт потоком.
    assistant: Message,
}

/// Отправляет сообщение и запускает ответ модели. `speak` — озвучить ответ.
#[tauri::command]
pub(crate) fn chat_send(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
    content: String,
    speak: Option<bool>,
) -> CmdResult<SentTurn> {
    let (user, assistant) = state.start_turn(
        &chat_id,
        &content,
        MessageSource::Text,
        speak.unwrap_or(false),
    )?;
    Ok(SentTurn { user, assistant })
}

#[tauri::command]
pub(crate) fn chat_regenerate(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
) -> CmdResult<Message> {
    state.regenerate(&chat_id)
}

#[tauri::command]
pub(crate) fn chat_stop(state: State<'_, Arc<AppState>>, chat_id: String) -> bool {
    state.cancel_run(&chat_id)
}

/// Начинает запись фразы по кнопке. `forceSend` — отправить сразу, без правки текста.
#[tauri::command]
pub(crate) fn voice_start(
    state: State<'_, Arc<AppState>>,
    force_send: Option<bool>,
) -> CmdResult<()> {
    state
        .voice
        .start_listening(true, force_send.unwrap_or(false))
}

#[tauri::command]
pub(crate) fn voice_stop(state: State<'_, Arc<AppState>>) {
    state.voice.stop_listening();
}

#[tauri::command]
pub(crate) fn voice_cancel(state: State<'_, Arc<AppState>>) {
    state.voice.cancel();
}

#[tauri::command]
pub(crate) fn open_external(app: AppHandle, url: String) -> CmdResult<()> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Открыть можно только http- и https-ссылки.".to_string());
    }
    app.opener()
        .open_url(url.to_string(), None::<&str>)
        .map_err(|error| error.to_string())
}

/// Открывает файл или папку, созданные агентом, в связанном приложении.
#[tauri::command]
pub(crate) fn open_path(app: AppHandle, path: String) -> CmdResult<()> {
    let path = PathBuf::from(path);
    if !path.exists() {
        return Err("Файл или папка не найдены.".to_string());
    }
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|error| error.to_string())
}

/// Показывает файл в проводнике и выделяет его.
#[tauri::command]
pub(crate) fn reveal_path(app: AppHandle, path: String) -> CmdResult<()> {
    let path = PathBuf::from(path);
    if !path.exists() {
        return Err("Файл или папка не найдены.".to_string());
    }
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|error| error.to_string())
}

/// Ответ пользователя на запрос подтверждения опасной команды агента.
#[tauri::command]
pub(crate) fn agent_confirm(
    state: State<'_, Arc<AppState>>,
    id: String,
    approved: bool,
) -> bool {
    state.answer_confirmation(&id, approved)
}

#[tauri::command]
pub(crate) fn open_folder(app: AppHandle, folder: String) -> CmdResult<()> {
    let path = match folder.as_str() {
        "data" => app.path().app_data_dir(),
        "config" => app.path().app_config_dir(),
        "logs" => app.path().app_log_dir(),
        "projects" => app.path().app_data_dir().map(|dir| dir.join("projects")),
        _ => return Err("Неизвестный каталог.".to_string()),
    }
    .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|error| error.to_string())
}
