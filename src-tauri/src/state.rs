//! Состояние приложения: настройки, ключи, чаты, модели и запуск ответа модели
//! с потоковым выводом в интерфейс и синтезом речи по фразам.

pub mod speech;

use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
    time::Duration,
};

use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::oneshot;

use crate::{
    audio::playback::Playback,
    chat::{Chat, ChatStore, Message, MessageSource, MessageStatus, ToolTrace, DEFAULT_TITLE},
    fish::{FishClient, SynthesizeRequest},
    llm::{self, ChatMessage, LlmError, LlmRequest, Role, StreamItem, Usage},
    secrets::{SecretKind, SecretStore},
    settings::{Protocol, Provider, Settings},
    stt::SttManager,
    util::{now_ms, unlock, CancelFlag},
    voice::VoiceController,
    wakeword::WakeManager,
};

/// Как часто повторять звонок сработавшего таймера, пока его не остановят.
const ALARM_REPEAT_MS: i64 = 2_600;

/// Канал из интерфейса: сюда уходят все события (ответ модели, голос, загрузка моделей).
pub struct Notifier {
    channel: Mutex<Option<tauri::ipc::Channel<serde_json::Value>>>,
    app: AppHandle,
}

impl Notifier {
    pub fn new(app: AppHandle) -> Self {
        Notifier {
            channel: Mutex::new(None),
            app,
        }
    }

    pub fn set(&self, channel: tauri::ipc::Channel<serde_json::Value>) {
        *unlock(&self.channel) = Some(channel);
    }

    pub fn emit(&self, event: &str, data: impl serde::Serialize) {
        let payload = json!({ "event": event, "data": data });
        // Маскот живёт в отдельном окне и слушает глобальные события Tauri.
        if event == "voice/state" {
            if let Some(data) = payload.get("data") {
                let _ = self.app.emit("mascot/state", data.clone());
            }
        } else if event == "mascot/timers" || event == "mascot/timer-expired" {
            if let Some(data) = payload.get("data") {
                let _ = self.app.emit(event, data.clone());
            }
        }
        if let Some(channel) = unlock(&self.channel).as_ref() {
            if let Err(error) = channel.send(payload) {
                log::debug!("событие {event} не доставлено: {error}");
            }
        }
    }
}

struct ActiveRun {
    cancel: CancelFlag,
    /// `None` — задача уже создана, но её дескриптор ещё не положен в карту.
    task: Option<tauri::async_runtime::JoinHandle<()>>,
    progress: Arc<Mutex<TurnProgress>>,
    assistant_id: String,
    /// Ответ предназначался и для озвучивания.
    speak: bool,
}

#[derive(Default)]
struct TurnProgress {
    content: String,
    reasoning: String,
}

/// Таймер или напоминание, которое показывает маскот.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimerEntry {
    pub id: String,
    pub label: String,
    /// Момент срабатывания, миллисекунды Unix.
    pub due_at: i64,
    /// `timer` или `reminder`.
    pub kind: String,
}

pub struct AppState {
    pub app: AppHandle,
    settings_path: PathBuf,
    settings: RwLock<Settings>,
    pub secrets: SecretStore,
    pub chats: ChatStore,
    pub notifier: Arc<Notifier>,
    pub stt: Arc<SttManager>,
    pub wake: Arc<WakeManager>,
    pub playback: Arc<Playback>,
    pub voice: VoiceController,
    runs: Mutex<HashMap<String, ActiveRun>>,
    /// Ожидающие ответа запросы подтверждения от агента.
    confirmations: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    /// Локальный RustXNG, если он запущен этим экземпляром приложения.
    search_process: Mutex<Option<Child>>,
    /// Озвучивание вне ответа модели: проверка голоса, повтор сообщения.
    standalone: Mutex<Option<(CancelFlag, tauri::async_runtime::JoinHandle<()>)>>,
    speaking: AtomicBool,
    /// Активные таймеры и напоминания.
    timers: Mutex<Vec<TimerEntry>>,
    /// Сработавшие таймеры, которые звонят, пока их не остановят.
    alarms: Mutex<Vec<TimerEntry>>,
    /// Момент последнего звонка, миллисекунды Unix.
    alarm_last_ms: Mutex<i64>,
}

fn is_local_base(base_url: &str) -> bool {
    let host = base_url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = host.split(['/', ':']).next().unwrap_or_default();
    host == "localhost" || host == "127.0.0.1" || host == "[::1]" || host == "0.0.0.0"
}

/// Сообщения, которые уйдут модели: системный промпт и хвост истории.
fn context_messages(chat: &Chat, system_prompt: &str, limit: u32) -> Vec<ChatMessage> {
    let mut messages: Vec<ChatMessage> = chat
        .messages
        .iter()
        .filter(|message| {
            matches!(
                message.status,
                MessageStatus::Done | MessageStatus::Cancelled
            ) && !message.content.trim().is_empty()
        })
        .map(|message| {
            let role = if message.role == "assistant" {
                Role::Assistant
            } else {
                Role::User
            };
            ChatMessage::new(role, message.content.clone())
        })
        .collect();
    if limit > 0 && messages.len() > limit as usize {
        messages.drain(..messages.len() - limit as usize);
    }
    // Некоторые провайдеры не начинают диалог с ответа ассистента.
    while messages
        .first()
        .is_some_and(|message| message.role == Role::Assistant)
    {
        messages.remove(0);
    }
    if !system_prompt.trim().is_empty() {
        messages.insert(0, ChatMessage::new(Role::System, system_prompt.trim()));
    }
    messages
}

impl AppState {
    pub fn new(app: AppHandle) -> Result<Arc<Self>, String> {
        let path = app.path();
        let config_dir = path
            .app_config_dir()
            .map_err(|error| format!("Не удалось определить каталог настроек: {error}"))?;
        let data_dir = path
            .app_data_dir()
            .map_err(|error| format!("Не удалось определить каталог данных: {error}"))?;
        let log_dir = path
            .app_log_dir()
            .map_err(|error| format!("Не удалось определить каталог журнала: {error}"))?;
        crate::logging::init(&log_dir, cfg!(debug_assertions));
        let settings_path = config_dir.join("settings.json");
        let (mut settings, warning) = Settings::load(&settings_path);
        if let Some(warning) = warning {
            log::warn!("{warning}");
        }
        let warning = settings.normalize();
        if !warning.is_empty() {
            log::warn!("настройки: {warning}");
        }
        let secrets = SecretStore::default();
        let chats = ChatStore::new(data_dir.join("chats"))?;
        if let Err(error) = chats.settle_pending() {
            log::warn!("{error}");
        }
        let stt = Arc::new(SttManager::new(data_dir.join("models").join("stt"))?);
        let wake = Arc::new(WakeManager::new(
            data_dir.join("models").join("wakeword"),
            stt.environment(),
        )?);
        let playback = Arc::new(Playback::open(crate::audio::devices::find(
            &settings.voice.output_device,
            false,
        )));
        playback.set_volume(settings.voice.volume);
        let notifier = Arc::new(Notifier::new(app.clone()));
        let voice = VoiceController::new(
            Arc::clone(&stt),
            Arc::clone(&wake),
            Arc::clone(&playback),
            Arc::clone(&notifier),
        );
        voice.set_target_chat(settings.active_chat_id.clone());
        let state = AppState {
            app,
            settings_path,
            settings: RwLock::new(settings),
            secrets,
            chats,
            notifier,
            stt,
            wake,
            playback,
            voice,
            runs: Mutex::new(HashMap::new()),
            confirmations: Mutex::new(HashMap::new()),
            search_process: Mutex::new(None),
            standalone: Mutex::new(None),
            speaking: AtomicBool::new(false),
            timers: Mutex::new(Vec::new()),
            alarms: Mutex::new(Vec::new()),
            alarm_last_ms: Mutex::new(0),
        };
        let state = Arc::new(state);
        state.voice.link(Arc::clone(&state));
        state.start_timer_loop();
        state.apply_settings(&state.settings());
        Ok(state)
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update_settings<T>(&self, change: impl FnOnce(&mut Settings) -> T) -> Result<T, String> {
        let mut guard = self
            .settings
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let value = change(&mut guard);
        guard
            .save(&self.settings_path)
            .map_err(|error| format!("Не удалось сохранить настройки: {error}"))?;
        let settings = guard.clone();
        drop(guard);
        self.apply_settings(&settings);
        Ok(value)
    }

    /// Запускает встроенный RustXNG, если адрес поиска — стандартный локальный.
    /// Если порт уже занят, значит сервер уже работает, и второй не нужен.
    fn ensure_search_server(&self, settings: &Settings) {
        if !settings.agent.enabled
            || settings.search.rustxng_url.trim_end_matches('/')
                != crate::settings::SEARCH_DEFAULT_URL
        {
            self.shutdown_search();
            return;
        }
        if std::net::TcpStream::connect_timeout(
            &"127.0.0.1:29483".parse().expect("адрес поиска"),
            std::time::Duration::from_millis(180),
        )
        .is_ok()
        {
            return;
        }
        let mut candidates = Vec::new();
        if let Ok(dir) = self.app.path().resource_dir() {
            candidates.push(dir.join("resources").join("rustxng.exe"));
            candidates.push(dir.join("rustxng.exe"));
        }
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .join("rustxng.exe"),
        );
        let Some(binary) = candidates.into_iter().find(|path| path.is_file()) else {
            log::warn!("встроенный RustXNG не найден, поиск пойдёт через запасной движок");
            return;
        };
        let dir = match self.app.path().app_data_dir() {
            Ok(dir) => dir.join("search"),
            Err(error) => {
                log::warn!("не удалось подготовить папку поиска: {error}");
                return;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            log::warn!("не удалось создать папку поиска: {error}");
            return;
        }
        let mut command = Command::new(&binary);
        command
            .args(["--bind", "127.0.0.1", "--port", "29483"])
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(child) => {
                *unlock(&self.search_process) = Some(child);
                log::info!("локальный поиск RustXNG запущен на 127.0.0.1:29483");
            }
            Err(error) => log::warn!("не удалось запустить RustXNG: {error}"),
        }
    }

    /// Побочные эффекты настроек: громкость, wake word, микрофон и маскот.
    pub fn apply_settings(&self, settings: &Settings) {
        self.playback
            .set_volume(settings.voice.volume.clamp(0.0, 1.0));
        self.voice.configure(settings);
        self.ensure_search_server(settings);
        self.apply_mascot(settings);
        self.apply_autostart(settings);
    }

    /// Приводит запись в автозапуске Windows к сохранённой настройке.
    /// Проверка перед записью нужна, чтобы не трогать реестр на каждом сохранении.
    fn apply_autostart(&self, settings: &Settings) {
        use tauri_plugin_autostart::ManagerExt;
        let manager = self.app.autolaunch();
        let enabled = manager.is_enabled().unwrap_or(false);
        if enabled == settings.startup.autostart {
            return;
        }
        let result = if settings.startup.autostart {
            manager.enable()
        } else {
            manager.disable()
        };
        match result {
            Ok(()) => log::info!(
                "автозапуск {}",
                if settings.startup.autostart {
                    "включён"
                } else {
                    "выключен"
                }
            ),
            Err(error) => log::warn!("не удалось изменить автозапуск: {error}"),
        }
    }

    /// Создаёт, закрывает или масштабирует прозрачное окно маскота.
    fn apply_mascot(&self, settings: &Settings) {
        let existing = self.app.get_webview_window("mascot");
        let enabled = settings.mascot.enabled
            || (cfg!(debug_assertions) && std::env::var_os("HEARDS_MASCOT").is_some());
        if !enabled {
            if let Some(window) = existing {
                let _ = window.close();
            }
            return;
        }
        let side = settings.mascot.size.clamp(160, 640) as f64;
        if let Some(window) = existing {
            let current = window.inner_size().ok().map(|size| {
                size.width as f64 / window.scale_factor().unwrap_or(1.0)
            });
            if current.is_some_and(|width| (width - side).abs() < 0.5) {
                return;
            }
            let _ = window.set_size(tauri::LogicalSize::new(side, side));
            // Увеличивая окно, не даём ему уехать за край монитора.
            if let (Ok(Some(monitor)), Ok(position)) =
                (window.current_monitor(), window.outer_position())
            {
                let physical = (side * monitor.scale_factor()).round() as i32;
                let origin = monitor.position();
                let bounds = monitor.size();
                let max_x = origin.x + bounds.width as i32 - physical;
                let max_y = origin.y + bounds.height as i32 - physical;
                let x = position.x.min(max_x).max(origin.x);
                let y = position.y.min(max_y).max(origin.y);
                if x != position.x || y != position.y {
                    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
                }
            }
            return;
        }
        let mut builder = WebviewWindowBuilder::new(
            &self.app,
            "mascot",
            WebviewUrl::App("mascot.html".into()),
        )
        .title("heards")
        .inner_size(side, side)
        .min_inner_size(120.0, 120.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .focused(false);
        if let Ok(Some(monitor)) = self.app.primary_monitor() {
            let scale = monitor.scale_factor();
            let size = monitor.size();
            let width = size.width as f64 / scale;
            let height = size.height as f64 / scale;
            // Повыше нижнего края: иначе прозрачное окно маскота может
            // накрыть кнопку отправки в развёрнутом окне чата.
            builder = builder.position(
                (width - side - 20.0).max(20.0),
                (height - side - 240.0).max(20.0),
            );
        }
        match builder.build() {
            Ok(_) => {
                log::info!("маскот открыт на рабочем столе");
                self.emit_timers();
            }
            Err(error) => log::warn!("не удалось открыть окно маскота: {error}"),
        }
    }

    /// Переключает устройство вывода звука, если в настройках выбрано другое.
    pub fn apply_output_device(&self, settings: &Settings) -> Result<(), String> {
        let wanted = settings.voice.output_device.trim();
        let device = crate::audio::devices::find(wanted, false);
        let same = match &device {
            Some(device) => device.to_string() == self.playback.device_name(),
            None => !self.playback.is_available(),
        };
        if same {
            return Ok(());
        }
        self.playback.stop_all();
        self.playback.open_device(device)
    }

    pub fn llm_request(&self, messages: Vec<ChatMessage>) -> Result<LlmRequest, String> {
        let settings = self.settings();
        self.llm_request_with(&settings, messages, None, None)
    }

    fn llm_request_with(
        &self,
        settings: &Settings,
        messages: Vec<ChatMessage>,
        temperature: Option<f32>,
        max_tokens: Option<u32>,
    ) -> Result<LlmRequest, String> {
        let llm = &settings.llm;
        let mut provider = llm
            .provider()
            .cloned()
            .ok_or("Провайдер не выбран. Добавьте его в настройках.")?;
        provider.normalize_endpoint();
        let api_key = self
            .secrets
            .get(&SecretKind::Llm(provider.id.clone()))
            .unwrap_or_default();
        if api_key.is_empty()
            && !matches!(provider.protocol, Protocol::OpenAi | Protocol::Responses if is_local_base(&provider.base_url))
        {
            return Err(format!(
                "У провайдера «{}» нет API-ключа. Добавьте его в настройках.",
                provider.name
            ));
        }
        Ok(LlmRequest {
            provider,
            api_key,
            model: llm.model.clone(),
            messages,
            temperature: temperature.or(llm.temperature),
            top_p: llm.top_p,
            max_tokens: max_tokens.or(llm.max_tokens),
            reasoning_effort: llm.reasoning_effort.clone(),
            stream: llm.stream,
            tools: Vec::new(),
        })
    }

    /// Клиент Fish Audio и шаблон запроса синтеза по текущим настройкам.
    pub fn speech_setup(&self) -> Result<(Arc<FishClient>, SynthesizeRequest), String> {
        if !self.settings().tts.enabled {
            return Err("Синтез речи выключен в настройках.".to_string());
        }
        let (client, mut request) = crate::commands::fish_setup(self, None)?;
        if request.voice_id.is_empty() {
            return Err(
                "Не выбран голос Fish Audio. Выберите его в настройках синтеза речи.".to_string(),
            );
        }
        // Для воспроизведения нужен WAV: поток разбирается на лету.
        request.format = "wav".to_string();
        Ok((Arc::new(client), request))
    }

    /// Отменяет ответ модели, который сейчас идёт в чате, и глушит речь.
    /// Задача ответа обрывается сразу, поэтому итоговый статус сообщаем отсюда.
    pub fn cancel_run(&self, chat_id: &str) -> bool {
        let run = unlock(&self.runs).remove(chat_id);
        let Some(run) = run else {
            self.stop_speech();
            // Запись в карте могла пропасть из-за гонки старта, но заготовка
            // ответа на диске ещё висит — доводим её до остановленного вида.
            return self.cancel_pending(chat_id);
        };
        run.cancel.cancel();
        if let Some(task) = run.task {
            task.abort();
        }
        let was_speaking = self.speaking.swap(false, Ordering::AcqRel);
        self.playback.stop_all();
        let (content, reasoning) = {
            let progress = unlock(&run.progress);
            (
                progress.content.trim().to_string(),
                progress.reasoning.trim().to_string(),
            )
        };
        if let Err(error) = self
            .chats
            .update_message(chat_id, &run.assistant_id, |message| {
                message.content.clone_from(&content);
                message.reasoning.clone_from(&reasoning);
                message.status = MessageStatus::Cancelled;
                for trace in &mut message.tools {
                    if trace.status == "running" {
                        trace.status = "error".to_string();
                        trace.summary = "Остановлено.".to_string();
                    }
                }
            })
        {
            log::error!("не удалось сохранить остановленный ответ: {error}");
        }
        let tools = self
            .chats
            .get(chat_id)
            .and_then(|chat| {
                chat.messages
                    .into_iter()
                    .find(|message| message.id == run.assistant_id)
            })
            .map(|message| message.tools)
            .unwrap_or_default();
        self.notifier.emit(
            "chat/status",
            json!({
                "chatId": chat_id,
                "messageId": run.assistant_id,
                "status": MessageStatus::Cancelled,
                "error": null,
                "content": content,
                "reasoning": reasoning,
                "tools": tools,
                "updatedAt": now_ms(),
            }),
        );
        if run.speak || was_speaking {
            self.notifier
                .emit("voice/state", json!({ "state": "idle", "manual": false }));
        }
        true
    }

    /// Последняя заготовка ответа в чате помечается остановленной. Нужна,
    /// когда карты активных задач уже нет, а интерфейс ещё ждёт ответ.
    fn cancel_pending(&self, chat_id: &str) -> bool {
        let Some(chat) = self.chats.get(chat_id) else {
            return false;
        };
        let pending = chat
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "assistant" && message.status == MessageStatus::Pending);
        let Some(message) = pending else {
            return false;
        };
        let message_id = message.id.clone();
        let content = message.content.clone();
        let reasoning = message.reasoning.clone();
        if let Err(error) = self
            .chats
            .update_message(chat_id, &message_id, |message| {
                message.status = MessageStatus::Cancelled;
                for trace in &mut message.tools {
                    if trace.status == "running" {
                        trace.status = "error".to_string();
                        trace.summary = "Остановлено.".to_string();
                    }
                }
            })
        {
            log::error!("не удалось остановить зависший ответ: {error}");
            return false;
        }
        let tools = self
            .chats
            .get(chat_id)
            .and_then(|chat| {
                chat.messages
                    .into_iter()
                    .find(|message| message.id == message_id)
            })
            .map(|message| message.tools)
            .unwrap_or_default();
        self.notifier.emit(
            "chat/status",
            json!({
                "chatId": chat_id,
                "messageId": message_id,
                "status": MessageStatus::Cancelled,
                "error": null,
                "content": content,
                "reasoning": reasoning,
                "tools": tools,
                "updatedAt": now_ms(),
            }),
        );
        true
    }

    /// Регистрирует запрос подтверждения; ответ придёт в канал.
    pub(crate) fn confirmation_slot(&self, id: &str) -> oneshot::Receiver<bool> {
        let (sender, receiver) = oneshot::channel();
        unlock(&self.confirmations).insert(id.to_string(), sender);
        receiver
    }

    pub(crate) fn clear_confirmation(&self, id: &str) {
        unlock(&self.confirmations).remove(id);
    }

    /// Ответ пользователя из диалога. `false` — запрос уже неактуален.
    pub fn answer_confirmation(&self, id: &str, approved: bool) -> bool {
        unlock(&self.confirmations)
            .remove(id)
            .is_some_and(|sender| sender.send(approved).is_ok())
    }

    /// Добавляет таймер или напоминание и сразу отправляет список маскоту.
    pub fn add_timer(&self, label: String, due_at: i64, kind: &str) -> TimerEntry {
        let entry = TimerEntry {
            id: crate::util::new_id(),
            label,
            due_at,
            kind: kind.to_string(),
        };
        {
            let mut timers = unlock(&self.timers);
            timers.push(entry.clone());
            timers.sort_by_key(|timer| timer.due_at);
        }
        self.emit_timers();
        log::info!(
            "{} «{}» на {}",
            if kind == "reminder" { "напоминание" } else { "таймер" },
            entry.label,
            chrono::DateTime::from_timestamp_millis(due_at)
                .map(|time| time.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
                .unwrap_or_else(|| due_at.to_string())
        );
        entry
    }

    fn emit_timers(&self) {
        let timers = unlock(&self.timers).clone();
        let alarms = unlock(&self.alarms).clone();
        self.notifier.emit(
            "mascot/timers",
            json!({ "timers": timers, "alarms": alarms }),
        );
    }

    /// Активные и звонящие таймеры: агенту нужны и те, и другие.
    pub fn timers_snapshot(&self) -> (Vec<TimerEntry>, Vec<TimerEntry>) {
        (unlock(&self.timers).clone(), unlock(&self.alarms).clone())
    }

    /// Отменяет таймеры по id или подписи. `all` снимает всё.
    pub fn cancel_timers(
        &self,
        id: Option<&str>,
        label: Option<&str>,
        all: bool,
    ) -> Vec<TimerEntry> {
        let needle = label.map(|value| value.trim().to_lowercase());
        let matches = |timer: &TimerEntry| {
            all || id.is_some_and(|value| timer.id == value)
                || needle
                    .as_deref()
                    .is_some_and(|needle| !needle.is_empty() && timer.label.to_lowercase().contains(needle))
        };
        let removed_timers = {
            let mut timers = unlock(&self.timers);
            let mut removed = Vec::new();
            timers.retain(|timer| {
                if matches(timer) {
                    removed.push(timer.clone());
                    false
                } else {
                    true
                }
            });
            removed
        };
        let removed_alarms = {
            let mut alarms = unlock(&self.alarms);
            let mut removed = Vec::new();
            alarms.retain(|timer| {
                if matches(timer) {
                    removed.push(timer.clone());
                    false
                } else {
                    true
                }
            });
            removed
        };
        if !removed_alarms.is_empty() {
            self.playback.stop_alarms();
            *unlock(&self.alarm_last_ms) = 0;
        }
        let mut removed = removed_timers;
        if !removed.is_empty() || !removed_alarms.is_empty() {
            removed.extend(removed_alarms);
            self.emit_timers();
        }
        removed
    }

    /// Останавливает звонок. `id = None` — все сработавшие таймеры.
    pub fn dismiss_alarms(&self, id: Option<&str>) -> usize {
        let removed = {
            let mut alarms = unlock(&self.alarms);
            let before = alarms.len();
            alarms.retain(|timer| id.is_some_and(|value| timer.id != value));
            before - alarms.len()
        };
        if removed > 0 {
            self.playback.stop_alarms();
            *unlock(&self.alarm_last_ms) = 0;
            self.emit_timers();
        }
        removed
    }

    fn tick_timers(&self) {
        let now = now_ms();
        let mut due = Vec::new();
        let has_timers;
        let has_alarms;
        {
            let mut timers = unlock(&self.timers);
            let mut keep = Vec::with_capacity(timers.len());
            for timer in timers.drain(..) {
                if timer.due_at <= now {
                    due.push(timer);
                } else {
                    keep.push(timer);
                }
            }
            has_timers = !keep.is_empty();
            *timers = keep;
            if !due.is_empty() {
                let mut alarms = unlock(&self.alarms);
                alarms.extend(due.iter().cloned());
                alarms.sort_by_key(|timer| timer.due_at);
            }
            has_alarms = !unlock(&self.alarms).is_empty();
        }
        if !due.is_empty() || has_timers || has_alarms {
            self.emit_timers();
        }
        for timer in &due {
            self.notifier.emit("timer/expired", timer);
            self.notifier.emit("mascot/timer-expired", timer);
        }
        if has_alarms {
            let last = *unlock(&self.alarm_last_ms);
            if !due.is_empty() || now.saturating_sub(last) >= ALARM_REPEAT_MS {
                *unlock(&self.alarm_last_ms) = now;
                self.playback.play_chime();
            }
        } else {
            *unlock(&self.alarm_last_ms) = 0;
        }
    }

    fn start_timer_loop(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            let Some(state) = weak.upgrade() else {
                break;
            };
            state.tick_timers();
        });
    }

    /// Останавливает локальный поиск, если его запускало приложение.
    pub fn shutdown_search(&self) {
        if let Some(mut child) = unlock(&self.search_process).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn stop_speech(&self) {
        self.speaking.store(false, Ordering::Release);
        self.playback.stop_all();
        if let Some((cancel, task)) = unlock(&self.standalone).take() {
            cancel.cancel();
            task.abort();
        }
    }

    /// Отменяет ответы модели во всех чатах.
    pub fn cancel_all_runs(&self) {
        let chats: Vec<String> = unlock(&self.runs).keys().cloned().collect();
        for chat in chats {
            self.cancel_run(&chat);
        }
    }

    /// Озвучивает готовый текст без участия модели: проверка голоса или повтор сообщения.
    pub async fn speak_text(self: Arc<Self>, text: &str) -> Result<(), String> {
        self.cancel_all_runs();
        self.stop_speech();
        let (client, request) = self.speech_setup()?;
        let plain = crate::speech_text::to_speech(text);
        if plain.trim().is_empty() {
            return Err("В этом тексте нечего озвучивать.".to_string());
        }
        let mut splitter = crate::speech_text::SentenceSplitter::new();
        let mut phrases = splitter.push(&plain);
        phrases.extend(splitter.finish());
        phrases.retain(|phrase| !phrase.trim().is_empty());
        if phrases.is_empty() {
            return Err("В этом тексте нечего озвучивать.".to_string());
        }
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        for phrase in phrases {
            let _ = sender.send(phrase);
        }
        drop(sender);
        let cancel = CancelFlag::default();
        let worker = tauri::async_runtime::spawn(speech::drain_queue(
            receiver,
            client,
            request,
            Arc::clone(&self.playback),
            Arc::clone(&self.notifier),
            cancel.clone(),
            Arc::clone(&self),
        ));
        *unlock(&self.standalone) = Some((cancel, worker));
        Ok(())
    }

    /// Отправляет сообщение пользователя и запускает ответ модели.
    /// `speak` — озвучивать ответ (голосовой режим). Возвращает записанные
    /// сообщения — вопрос и заготовку ответа.
    pub fn start_turn(
        self: &Arc<Self>,
        chat_id: &str,
        content: &str,
        source: MessageSource,
        speak: bool,
    ) -> Result<(Message, Message), String> {
        let content = content.trim().to_string();
        if content.is_empty() {
            return Err("Сообщение пустое.".to_string());
        }
        self.cancel_run(chat_id);
        let settings = self.settings();
        let request = self.llm_request_with(&settings, Vec::new(), None, None)?;
        let user = self.chats.insert_message(
            chat_id,
            Message {
                source,
                ..Message::new("user", content, MessageStatus::Done)
            },
        )?;
        let assistant = self.chats.insert_message(
            chat_id,
            Message::new("assistant", String::new(), MessageStatus::Pending),
        )?;
        let chat = self.chats.get(chat_id).ok_or("Чат не найден.")?;
        let untitled = chat.title == DEFAULT_TITLE;
        let messages = context_messages(
            &chat,
            &settings.llm.system_prompt,
            settings.llm.context_messages,
        );
        let mut request = request;
        request.messages = messages;
        if settings.agent.enabled {
            crate::agent::augment(&mut request);
        }
        self.spawn_turn(
            chat_id.to_string(),
            request,
            assistant.id.clone(),
            speak,
            untitled,
            source == MessageSource::Voice,
        );
        Ok((user, assistant))
    }

    /// Заново отвечает на последнее сообщение пользователя. Прежние ответы
    /// на него (в том числе оборванные и с ошибкой) заменяются новым.
    pub fn regenerate(
        self: &Arc<Self>,
        chat_id: &str,
        message_id: &str,
    ) -> Result<Message, String> {
        let settings = self.settings();
        let mut chat = self.chats.get(chat_id).ok_or("Чат не найден.")?;
        check_retry_target(&chat, message_id)?;
        while chat
            .messages
            .last()
            .is_some_and(|message| message.role == "assistant")
        {
            chat.messages.pop();
        }
        if chat
            .messages
            .last()
            .is_none_or(|message| message.role != "user")
        {
            return Err(
                "В чате нет сообщения пользователя, на которое можно ответить.".to_string(),
            );
        }
        let assistant = Message::new("assistant", String::new(), MessageStatus::Pending);
        let assistant_id = assistant.id.clone();
        let untitled = chat.title == DEFAULT_TITLE;
        let voice_origin = chat
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .is_some_and(|message| message.source == MessageSource::Voice);
        let messages = context_messages(
            &chat,
            &settings.llm.system_prompt,
            settings.llm.context_messages,
        );
        let mut request = self.llm_request_with(&settings, messages.clone(), None, None)?;
        request.messages = messages;
        if settings.agent.enabled {
            crate::agent::augment(&mut request);
        }
        self.chats.update(chat_id, |stored| {
            check_retry_target(stored, message_id)?;
            stored.messages.truncate(chat.messages.len());
            stored.messages.push(assistant.clone());
            Ok::<_, String>(())
        })??;
        self.stop_speech();
        self.spawn_turn(
            chat_id.to_string(),
            request,
            assistant_id,
            false,
            untitled,
            voice_origin,
        );
        Ok(assistant)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_turn(
        self: &Arc<Self>,
        chat_id: String,
        request: LlmRequest,
        assistant_id: String,
        speak: bool,
        untitled: bool,
        voice_origin: bool,
    ) {
        let state = Arc::clone(self);
        let cancel = CancelFlag::default();
        let progress = Arc::new(Mutex::new(TurnProgress::default()));
        // Запись в карте появляется до запуска задачи: иначе очень быстрый ответ
        // успевает закончиться раньше, чем «Остановить» вообще сможет его найти.
        unlock(&self.runs).insert(
            chat_id.clone(),
            ActiveRun {
                cancel: cancel.clone(),
                task: None,
                progress: Arc::clone(&progress),
                assistant_id: assistant_id.clone(),
                speak,
            },
        );
        let task_progress = Arc::clone(&progress);
        let task_cancel = cancel.clone();
        let task_chat = chat_id.clone();
        let task_assistant = assistant_id.clone();
        let task = tauri::async_runtime::spawn(async move {
            state
                .run_turn(
                    task_chat,
                    request,
                    task_assistant,
                    speak,
                    untitled,
                    voice_origin,
                    &task_cancel,
                    task_progress,
                )
                .await;
        });
        let mut runs = unlock(&self.runs);
        match runs.get_mut(&chat_id) {
            Some(run) if run.assistant_id == assistant_id => run.task = Some(task),
            // Пока задачу запускали, её уже остановили или заменили новым ответом.
            _ => task.abort(),
        }
    }

    async fn run_turn(
        self: Arc<Self>,
        chat_id: String,
        request: LlmRequest,
        assistant_id: String,
        speak: bool,
        untitled: bool,
        voice_origin: bool,
        cancel: &CancelFlag,
        progress: Arc<Mutex<TurnProgress>>,
    ) {
        if cancel.is_cancelled() {
            return;
        }
        self.notifier.emit(
            "chat/status",
            json!({ "chatId": chat_id, "messageId": assistant_id, "status": "streaming" }),
        );
        let mut speech = match speech::SpeechPipeline::start(self.clone(), cancel.clone(), speak) {
            Ok(pipeline) => pipeline,
            Err(error) => {
                if speak {
                    self.notifier
                        .emit("voice/error", json!({ "message": error }));
                    self.notifier
                        .emit("voice/state", json!({ "state": "idle" }));
                }
                None
            }
        };
        let mut splitter = crate::speech_text::SentenceSplitter::new();
        let mut usage = Usage::default();
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut traces: Vec<ToolTrace> = Vec::new();
        let agent_mode = !request.tools.is_empty();
        let mut history = request.messages.clone();
        let mut failure: Option<LlmError> = None;
        let mut rounds = 0_usize;
        let mut search_budget = 0_usize;
        let mut fetch_budget = 0_usize;

        loop {
            let mut turn_request = request.clone();
            turn_request.messages = history.clone();
            let mut round_usage = Usage::default();
            let result = llm::complete(&turn_request, cancel, &mut |item| match item {
                StreamItem::Text(text) => {
                    content.push_str(&text);
                    self.notifier.emit(
                        "chat/delta",
                        json!({ "chatId": chat_id, "messageId": assistant_id, "delta": text }),
                    );
                    if let Some(pipeline) = speech.as_ref() {
                        for phrase in splitter.push(&text) {
                            pipeline.push_phrase(&phrase);
                        }
                    }
                }
                StreamItem::Reasoning(text) => {
                    reasoning.push_str(&text);
                    self.notifier.emit(
                        "chat/delta",
                        json!({ "chatId": chat_id, "messageId": assistant_id, "reasoningDelta": text }),
                    );
                }
                StreamItem::Usage(value) => round_usage = value,
            })
            .await;
            usage.input_tokens = usage.input_tokens.saturating_add(round_usage.input_tokens);
            usage.output_tokens = usage.output_tokens.saturating_add(round_usage.output_tokens);
            // Конец реплики модели — конец фразы и для озвучивания.
            if let Some(pipeline) = speech.as_ref() {
                for phrase in splitter.finish() {
                    pipeline.push_phrase(&phrase);
                }
            }
            splitter = crate::speech_text::SentenceSplitter::new();

            let reply = match result {
                Ok(reply) => reply,
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            };
            if cancel.is_cancelled() {
                break;
            }
            if !agent_mode || reply.tool_calls.is_empty() {
                break;
            }
            if rounds >= crate::agent::MAX_ROUNDS {
                let note = "\n\nДостигнут предел шагов агента.";
                content.push_str(note);
                self.notifier.emit(
                    "chat/delta",
                    json!({ "chatId": chat_id, "messageId": assistant_id, "delta": note }),
                );
                break;
            }
            history.push(ChatMessage::assistant_tool_calls(
                reply.content.clone(),
                reply.tool_calls.clone(),
            ));
            if !content.is_empty() && !content.ends_with('\n') {
                content.push_str("\n\n");
                self.notifier.emit(
                    "chat/delta",
                    json!({ "chatId": chat_id, "messageId": assistant_id, "delta": "\n\n" }),
                );
            }
            for call in &reply.tool_calls {
                let trace_id = crate::util::new_id();
                let trace = ToolTrace {
                    id: trace_id.clone(),
                    name: call.name.clone(),
                    title: crate::agent::title(call),
                    status: "running".to_string(),
                    summary: "Выполняю…".to_string(),
                    path: String::new(),
                };
                traces.push(trace.clone());
                let _ = self
                    .chats
                    .update_message(&chat_id, &assistant_id, |message| {
                        message.tools.push(trace.clone());
                    });
                self.emit_tools(&chat_id, &assistant_id, &traces);
                let outcome = crate::agent::execute(
                    &self,
                    call,
                    voice_origin,
                    cancel,
                    &mut search_budget,
                    &mut fetch_budget,
                )
                .await;
                let artifact = outcome.artifact.clone().unwrap_or_default();
                if let Some(trace) = traces.iter_mut().find(|trace| trace.id == trace_id) {
                    trace.status = outcome.status.as_str().to_string();
                    trace.summary.clone_from(&outcome.summary);
                    trace.path.clone_from(&artifact);
                }
                let status = outcome.status.as_str().to_string();
                let summary = outcome.summary.clone();
                let _ = self
                    .chats
                    .update_message(&chat_id, &assistant_id, |message| {
                        if let Some(trace) =
                            message.tools.iter_mut().find(|trace| trace.id == trace_id)
                        {
                            trace.status.clone_from(&status);
                            trace.summary.clone_from(&summary);
                            trace.path.clone_from(&artifact);
                        }
                    });
                self.emit_tools(&chat_id, &assistant_id, &traces);
                history.push(ChatMessage::tool_result(call, outcome.result));
                if cancel.is_cancelled() {
                    break;
                }
            }
            rounds += 1;
            if cancel.is_cancelled() {
                break;
            }
        }

        {
            let mut progress = unlock(&progress);
            progress.content.clone_from(&content);
            progress.reasoning.clone_from(&reasoning);
        }
        let cancelled = cancel.is_cancelled();
        let (status, error) = match (&failure, cancelled) {
            (_, true) => (MessageStatus::Cancelled, None),
            (Some(error), false) => (MessageStatus::Error, Some(error.message.clone())),
            (None, false) => (MessageStatus::Done, None),
        };
        if !matches!(status, MessageStatus::Done) {
            if let Some(pipeline) = speech.as_mut() {
                pipeline.abort();
            }
        }
        let empty_reply = matches!(status, MessageStatus::Done) && content.trim().is_empty();
        let (status, error) = if empty_reply {
            (
                MessageStatus::Error,
                Some(
                    "Модель вернула пустой ответ. Попробуйте другую модель или измените запрос."
                        .to_string(),
                ),
            )
        } else {
            (status, error)
        };
        let content = content.trim().to_string();
        let reasoning = reasoning.trim().to_string();
        let stored = self
            .chats
            .update_message(&chat_id, &assistant_id, |message| {
                message.content.clone_from(&content);
                message.reasoning.clone_from(&reasoning);
                message.status = status;
                message.error.clone_from(&error);
                message.usage = Some(crate::chat::TokenUsage {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                });
                message.spoken = speech.is_some();
                message.tools.clone_from(&traces);
            });
        if let Err(store_error) = stored {
            log::error!("не удалось сохранить ответ: {store_error}");
        }
        {
            let mut runs = unlock(&self.runs);
            if runs
                .get(&chat_id)
                .is_some_and(|run| run.assistant_id == assistant_id)
            {
                runs.remove(&chat_id);
            }
        }
        self.notifier.emit(
            "chat/status",
            json!({
                "chatId": chat_id,
                "messageId": assistant_id,
                "status": status,
                "error": error,
                "usage": { "inputTokens": usage.input_tokens, "outputTokens": usage.output_tokens },
                "content": content,
                "reasoning": reasoning,
                "tools": traces,
                "updatedAt": now_ms(),
            }),
        );
        if matches!(status, MessageStatus::Done) && untitled {
            self.generate_title(&chat_id);
        }
        if let (Some(pipeline), true) = (speech, matches!(status, MessageStatus::Done)) {
            pipeline.finish().await;
        } else if speak {
            self.notifier
                .emit("voice/state", json!({ "state": "idle" }));
        }
    }

    fn emit_tools(&self, chat_id: &str, assistant_id: &str, tools: &[ToolTrace]) {
        self.notifier.emit(
            "chat/tool",
            json!({
                "chatId": chat_id,
                "messageId": assistant_id,
                "tools": tools,
            }),
        );
    }

    /// Короткий запрос на заголовок чата после первого ответа. Сначала чат
    /// получает рабочее название из вопроса, чтобы он не висел «Новым»,
    /// потом модель может предложить более удачное.
    fn generate_title(self: &Arc<Self>, chat_id: &str) {
        let settings = self.settings();
        if !settings.llm.auto_titles {
            return;
        }
        let Some(question) = self
            .chats
            .get(chat_id)
            .and_then(|chat| {
                chat.messages
                    .into_iter()
                    .find(|message| message.role == "user")
            })
            .map(|message| crate::chat::truncate(&message.content, 400))
        else {
            return;
        };
        if question.trim().is_empty() {
            return;
        }
        let fallback = crate::chat::truncate(&question.replace('\n', " "), 60);
        if let Ok(summary) = self.chats.rename(chat_id, &fallback) {
            self.notifier.emit(
                "chat/renamed",
                json!({ "chatId": chat_id, "title": summary.title }),
            );
        }

        let messages = vec![
            ChatMessage::new(
                Role::System,
                "Ты — редактор заголовков. Составь короткое название разговора из 2–5 слов на языке вопроса. \
                 В ответе только название: без кавычек, точки и пояснений.",
            ),
            ChatMessage::new(Role::User, question),
        ];
        let Ok(mut request) = self.llm_request_with(&settings, messages, Some(0.3), Some(256))
        else {
            log::warn!("заголовок чата: не удалось собрать запрос к модели");
            return;
        };
        request.stream = false;
        request.reasoning_effort = None;
        let state_chat = chat_id.to_string();
        let state = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let reply = llm::complete(&request, &CancelFlag::default(), &mut |_| {}).await;
            let title = match reply {
                Ok(reply) => {
                    let line = reply.content.lines().next().unwrap_or_default().trim();
                    line.trim_start_matches(['#', '*', ' ', '"'])
                        .trim_end_matches(['#', '*', ' ', '"'])
                        .trim()
                        .to_string()
                }
                Err(error) => {
                    log::warn!("заголовок чата не получен: {error}");
                    return;
                }
            };
            if title.is_empty() {
                log::warn!("модель вернула пустой заголовок чата");
                return;
            }
            // Пользователь мог переименовать чат, пока модель думала.
            let current = state
                .chats
                .get(&state_chat)
                .map(|chat| chat.title)
                .unwrap_or_default();
            if current != fallback && current != DEFAULT_TITLE {
                return;
            }
            match state.chats.rename(&state_chat, &title) {
                Ok(summary) => state.notifier.emit(
                    "chat/renamed",
                    json!({ "chatId": state_chat, "title": summary.title }),
                ),
                Err(error) => log::warn!("не удалось переименовать чат: {error}"),
            }
        });
    }

    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::Acquire)
    }

    pub fn mark_speaking(&self, speaking: bool) {
        self.speaking.store(speaking, Ordering::Release);
    }

    pub fn settings_path(&self) -> &std::path::Path {
        &self.settings_path
    }

    /// Обновляет провайдера в настройках (список моделей и т. п.).
    pub fn patch_provider(
        &self,
        provider_id: &str,
        patch: impl FnOnce(&mut Provider),
    ) -> Result<(), String> {
        self.update_settings(|settings| {
            if let Some(provider) = settings
                .llm
                .providers
                .iter_mut()
                .find(|provider| provider.id == provider_id)
            {
                patch(provider);
            }
        })
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.shutdown_search();
    }
}

fn check_retry_target(chat: &Chat, message_id: &str) -> Result<(), String> {
    if chat.messages.last().is_some_and(|message| {
        message.role == "assistant"
            && message.id == message_id
            && message.status != MessageStatus::Pending
    }) {
        Ok(())
    } else {
        Err("Можно повторить только последний завершённый ответ.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Chat, MessageStatus};

    fn chat_with(messages: &[(&str, &str)]) -> Chat {
        Chat {
            id: "c1".into(),
            title: "Тест".into(),
            created_at: 0,
            updated_at: 0,
            model: String::new(),
            messages: messages
                .iter()
                .map(|(role, text)| Message::new(role, *text, MessageStatus::Done))
                .collect(),
        }
    }

    #[test]
    fn retry_only_replaces_the_last_finished_reply() {
        let mut chat = chat_with(&[
            ("user", "a"),
            ("assistant", "b"),
            ("user", "c"),
            ("assistant", "d"),
        ]);
        let id = chat.messages[3].id.clone();
        assert!(check_retry_target(&chat, &chat.messages[1].id).is_err());
        assert!(check_retry_target(&chat, &id).is_ok());
        chat.messages[3].status = MessageStatus::Pending;
        assert!(check_retry_target(&chat, &id).is_err());
        chat.messages.pop();
        assert!(check_retry_target(&chat, &chat.messages[2].id).is_err());
    }

    #[test]
    fn local_servers_do_not_need_keys() {
        assert!(is_local_base("http://127.0.0.1:11434/v1"));
        assert!(is_local_base("http://localhost:1234/v1/"));
        assert!(!is_local_base("https://api.openai.com/v1"));
        assert!(!is_local_base("https://localhost.evil.example/v1"));
    }

    #[test]
    fn context_keeps_tail_and_drops_leading_assistant() {
        let chat = chat_with(&[
            ("user", "1"),
            ("assistant", "2"),
            ("user", "3"),
            ("assistant", "4"),
            ("user", "5"),
        ]);
        let messages = context_messages(&chat, "промпт", 0);
        assert_eq!(messages.len(), 6);
        assert_eq!(messages[0].role, Role::System);
        let limited = context_messages(&chat, "", 2);
        assert_eq!(
            limited
                .iter()
                .map(|message| message.content.as_str())
                .collect::<Vec<_>>(),
            vec!["5"]
        );
        let assistant_first =
            context_messages(&chat_with(&[("assistant", "a"), ("user", "b")]), "", 0);
        assert_eq!(assistant_first[0].role, Role::User);
    }

    #[test]
    fn empty_messages_are_skipped() {
        let mut chat = chat_with(&[("user", "вопрос")]);
        chat.messages
            .push(Message::new("assistant", "   ", MessageStatus::Pending));
        assert_eq!(context_messages(&chat, "", 0).len(), 1);
    }
}
