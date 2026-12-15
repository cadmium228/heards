//! Голосовой конвейер: микрофон → wake word или кнопка → распознавание →
//! сообщение в чат → ответ модели, озвученный по фразам.

pub mod listener;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, OnceLock, RwLock,
};

use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    audio::playback::Playback,
    chat::MessageSource,
    settings::{Settings, VoiceSettings, STT_DEFAULT_ENGINE},
    state::{AppState, Notifier},
    stt::{Engine, SttManager},
    util::{now_ms, read_lock, unlock, write_lock},
    wakeword::{WakeDetector, WakeManager},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceState {
    Idle,
    Listening,
    Thinking,
    Speaking,
}

/// Снимок настроек, с которым работает поток слушателя.
#[derive(Clone, Debug)]
pub struct VoiceConfig {
    pub wake_enabled: bool,
    pub wake_model: String,
    pub threshold: f32,
    pub input_device: String,
    pub auto_send: bool,
    pub silence_ms: u32,
    pub barge_in: bool,
    pub sounds: bool,
    pub noise_suppression: bool,
    pub auto_gain: bool,
    pub stt_engine: String,
    pub stt_language: String,
    pub stt_threads: u8,
}

impl VoiceConfig {
    fn from_settings(settings: &Settings) -> Self {
        let voice: &VoiceSettings = &settings.voice;
        VoiceConfig {
            wake_enabled: voice.wake_word_enabled && !voice.wake_word_model.trim().is_empty(),
            wake_model: voice.wake_word_model.trim().to_string(),
            threshold: voice.wake_word_threshold.clamp(0.1, 0.99),
            input_device: voice.input_device.clone(),
            auto_send: voice.auto_send,
            silence_ms: voice.silence_ms.clamp(200, 3000),
            barge_in: voice.barge_in,
            sounds: voice.sounds,
            noise_suppression: voice.noise_suppression,
            auto_gain: voice.auto_gain,
            stt_engine: settings.stt.engine.clone(),
            stt_language: settings.stt.language.clone(),
            stt_threads: settings.stt.threads,
        }
    }
}

#[derive(Clone, Debug)]
pub enum VoiceEvent {
    State {
        state: VoiceState,
        manual: bool,
    },
    Level {
        level: f32,
        speech: bool,
    },
    Partial {
        text: String,
    },
    Heard {
        text: String,
    },
    Wake {
        score: f32,
    },
    /// Оценка wake word в режиме проверки: приходит с каждым кадром.
    Probe {
        score: f32,
    },
    /// Идёт запись демо микрофона или её прослушивание.
    MicTest {
        active: bool,
    },
    Error {
        message: String,
    },
    Compose {
        text: String,
    },
    /// Постоянное прослушивание по режиму «Нажать» включено или выключено.
    Toggle {
        active: bool,
    },
}

impl VoiceEvent {
    /// Имя события и данные в том виде, в каком их ждёт интерфейс.
    pub fn publish(&self) -> (&'static str, Value) {
        match self {
            VoiceEvent::State { state, manual } => {
                ("voice/state", json!({ "state": state, "manual": manual }))
            }
            VoiceEvent::Level { level, speech } => {
                ("voice/level", json!({ "level": level, "speech": speech }))
            }
            VoiceEvent::Partial { text } => ("voice/partial", json!({ "text": text })),
            VoiceEvent::Heard { text } => ("voice/heard", json!({ "text": text })),
            VoiceEvent::Wake { score } => ("voice/wake", json!({ "score": score })),
            VoiceEvent::Probe { score } => ("voice/wake-score", json!({ "score": score })),
            VoiceEvent::MicTest { active } => ("voice/mic-test", json!({ "active": active })),
            VoiceEvent::Error { message } => ("voice/error", json!({ "message": message })),
            VoiceEvent::Compose { text } => ("voice/compose", json!({ "text": text })),
            VoiceEvent::Toggle { active } => ("voice/toggle", json!({ "active": active })),
        }
    }
}

/// Сообщение потока слушателя оркестратору.
pub(crate) enum Out {
    Event(VoiceEvent),
    /// Wake word услышан; слушатель уже записывает фразу.
    Wake {
        score: f32,
    },
    /// Фраза закончилась — пора распознавать.
    Utterance {
        samples: Vec<f32>,
        manual: bool,
        force_send: bool,
        /// Фраза записана в режиме постоянного прослушивания (Toggle).
        continuous: bool,
    },
    /// Пользователь заговорил во время ответа ассистента — перебивание.
    BargeIn,
}

/// Команда из интерфейса потоку слушателя.
#[derive(Clone)]
pub(crate) enum ListenerCommand {
    StartListening {
        manual: bool,
        force_send: bool,
        /// Держится горячей клавишей: пауза в конце фразы не завершает запись.
        hold: bool,
    },
    StopListening,
    CancelListening,
    /// Включить постоянное прослушивание (режим горячей клавиши «Нажать»).
    StartContinuous {
        force_send: bool,
    },
    /// Выключить постоянное прослушивание.
    StopContinuous,
    /// Записать три секунды улучшенного звука и проиграть запись.
    TestMicrophone,
    Shutdown,
}

/// Состояние, общее для интерфейса, оркестратора и потока слушателя.
pub(crate) struct Shared {
    pub config: RwLock<VoiceConfig>,
    pub detector: Mutex<Option<Arc<Mutex<WakeDetector>>>>,
    pub engine: RwLock<Option<Arc<Engine>>>,
    pub state: RwLock<VoiceState>,
    pub link: OnceLock<Arc<AppState>>,
    /// Чат, в который уходят голосовые сообщения.
    pub target_chat: RwLock<Option<String>>,
    /// Жив ли поток слушателя.
    pub alive: Arc<AtomicBool>,
    pub playback: Arc<Playback>,
    /// Номер текущей записи: по нему отбрасываются устаревшие промежуточные результаты.
    pub generation: Arc<AtomicU64>,
    /// Идёт проверка wake word: слушатель отдаёт каждую оценку детектора.
    pub probing: Arc<AtomicBool>,
    /// Включён режим постоянного прослушивания (Toggle).
    pub continuous: AtomicBool,
    pub notifier: Arc<Notifier>,
    reported_error: Mutex<Option<String>>,
}

impl Shared {
    pub fn config(&self) -> VoiceConfig {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Та же ошибка не приходит в интерфейс повторно.
    pub fn report_error(&self, message: String) {
        let mut reported = unlock(&self.reported_error);
        if reported.as_deref() == Some(message.as_str()) {
            return;
        }
        *reported = Some(message.clone());
        publish(&self.notifier, VoiceEvent::Error { message });
    }

    pub fn clear_reported_error(&self) {
        *unlock(&self.reported_error) = None;
    }
}

fn publish(notifier: &Notifier, event: VoiceEvent) {
    let (name, payload) = event.publish();
    notifier.emit(name, payload);
}

struct Orchestrator {
    shared: Arc<Shared>,
    stt: Arc<SttManager>,
    notifier: Arc<Notifier>,
}

pub struct VoiceController {
    pub(crate) shared: Arc<Shared>,
    pub(crate) stt: Arc<SttManager>,
    pub(crate) wake: Arc<WakeManager>,
    pub(crate) playback: Arc<Playback>,
    pub(crate) notifier: Arc<Notifier>,
    commands: Mutex<Option<std::sync::mpsc::Sender<ListenerCommand>>>,
    out: tokio::sync::mpsc::UnboundedSender<Out>,
    preparing: Arc<AtomicBool>,
}

impl VoiceController {
    pub fn new(
        stt: Arc<SttManager>,
        wake: Arc<WakeManager>,
        playback: Arc<Playback>,
        notifier: Arc<Notifier>,
    ) -> Self {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            config: RwLock::new(VoiceConfig {
                wake_enabled: false,
                wake_model: String::new(),
                threshold: 0.5,
                input_device: String::new(),
                auto_send: true,
                silence_ms: 700,
                barge_in: true,
                sounds: true,
                noise_suppression: true,
                auto_gain: true,
                stt_engine: STT_DEFAULT_ENGINE.to_string(),
                stt_language: "auto".to_string(),
                stt_threads: 0,
            }),
            detector: Mutex::new(None),
            engine: RwLock::new(None),
            state: RwLock::new(VoiceState::Idle),
            link: OnceLock::new(),
            target_chat: RwLock::new(None),
            alive: Arc::new(AtomicBool::new(false)),
            playback: Arc::clone(&playback),
            generation: Arc::new(AtomicU64::new(0)),
            probing: Arc::new(AtomicBool::new(false)),
            continuous: AtomicBool::new(false),
            notifier: Arc::clone(&notifier),
            reported_error: Mutex::new(None),
        });
        let orchestrator = Orchestrator {
            shared: Arc::clone(&shared),
            stt: Arc::clone(&stt),
            notifier: Arc::clone(&notifier),
        };
        tauri::async_runtime::spawn(async move { orchestrate(receiver, orchestrator).await });
        VoiceController {
            shared,
            stt,
            wake,
            playback,
            notifier,
            commands: Mutex::new(None),
            out: sender,
            preparing: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Связывает голосовой конвейер с состоянием приложения (после его создания).
    pub fn link(&self, state: Arc<AppState>) {
        let _ = self.shared.link.set(state);
    }

    pub fn set_target_chat(&self, chat_id: Option<String>) {
        *write_lock(&self.shared.target_chat) = chat_id;
    }

    pub fn state(&self) -> VoiceState {
        *self
            .shared
            .state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Обновляет состояние конвейера без события интерфейсу: событие шлёт тот,
    /// кто озвучивает ответ (конвейер синтеза речи).
    pub fn sync_state(&self, state: VoiceState) {
        *self
            .shared
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    pub fn publish_state(&self, state: VoiceState) {
        self.sync_state(state);
        publish(
            &self.notifier,
            VoiceEvent::State {
                state,
                manual: false,
            },
        );
    }

    /// Включено ли постоянное прослушивание (режим горячей клавиши «Нажать»).
    pub fn continuous_active(&self) -> bool {
        self.shared.continuous.load(Ordering::Acquire)
    }

    /// Применяет настройки голоса: wake word, распознавание, микрофон.
    pub fn configure(&self, settings: &Settings) {
        let config = VoiceConfig::from_settings(settings);
        let device_changed = {
            let mut current = self
                .shared
                .config
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let changed = current.input_device != config.input_device;
            *current = config.clone();
            changed
        };
        if device_changed {
            self.stop_listener();
        }
        self.prepare_models();
        if config.wake_enabled {
            self.ensure_listener();
        }
    }

    /// Подготавливает модели заранее, в фоне, чтобы первая фраза не ждала загрузки.
    fn prepare_models(&self) {
        if self.preparing.swap(true, Ordering::AcqRel) {
            return;
        }
        let config = self.shared.config();
        let stt = Arc::clone(&self.stt);
        let wake = Arc::clone(&self.wake);
        let shared = Arc::clone(&self.shared);
        let preparing = Arc::clone(&self.preparing);
        tauri::async_runtime::spawn(async move {
            if config.wake_enabled {
                let model = config.wake_model.clone();
                let threshold = config.threshold;
                match tauri::async_runtime::spawn_blocking(move || wake.load(&model, threshold))
                    .await
                {
                    Ok(Ok(detector)) => {
                        *unlock(&shared.detector) = Some(detector);
                        shared.clear_reported_error();
                    }
                    Ok(Err(error)) => {
                        log::warn!("wake word недоступен: {error}");
                        shared.report_error(error);
                    }
                    Err(error) => log::warn!("загрузка wake word прервана: {error}"),
                }
            }
            let engine = config.stt_engine.clone();
            let threads = config.stt_threads;
            match tauri::async_runtime::spawn_blocking(move || stt.load(&engine, threads)).await {
                Ok(Ok(engine)) => {
                    *shared
                        .engine
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(engine);
                }
                Ok(Err(error)) => log::info!("модель распознавания не готова: {error}"),
                Err(error) => log::warn!("загрузка распознавания прервана: {error}"),
            }
            preparing.store(false, Ordering::Release);
        });
    }

    /// Загружает детектор выбранного wake word, даже если wake word выключен
    /// (нужно для проверки микрофона в настройках).
    pub(crate) async fn load_detector(&self) -> Result<(), String> {
        let config = self.shared.config();
        let model = config.wake_model;
        if model.is_empty() {
            return Err("Сначала выберите и скачайте модель wake word.".to_string());
        }
        let threshold = config.threshold;
        let wake = Arc::clone(&self.wake);
        let shared = Arc::clone(&self.shared);
        match tauri::async_runtime::spawn_blocking(move || wake.load(&model, threshold)).await {
            Ok(Ok(detector)) => {
                *unlock(&shared.detector) = Some(detector);
                Ok(())
            }
            Ok(Err(error)) => Err(error),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Запускает поток слушателя, если он не работает.
    pub(crate) fn ensure_listener(&self) {
        if self.shared.alive.load(Ordering::Acquire) {
            return;
        }
        let mut slot = unlock(&self.commands);
        if self.shared.alive.load(Ordering::Acquire) {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let shared = Arc::clone(&self.shared);
        let out = self.out.clone();
        self.shared.alive.store(true, Ordering::Release);
        let spawned = std::thread::Builder::new()
            .name("voice-listener".to_string())
            .spawn(move || listener::run(shared, receiver, out));
        match spawned {
            Ok(_) => *slot = Some(sender),
            Err(error) => {
                self.shared.alive.store(false, Ordering::Release);
                log::error!("не удалось запустить поток слушателя: {error}");
            }
        }
    }

    pub(crate) fn stop_listener(&self) {
        let was_continuous = self.shared.continuous.swap(false, Ordering::AcqRel);
        if was_continuous {
            publish(&self.notifier, VoiceEvent::Toggle { active: false });
        }
        if let Some(sender) = unlock(&self.commands).take() {
            let _ = sender.send(ListenerCommand::Shutdown);
        }
    }

    /// Отправляет команду слушателю. Если тот как раз закрылся сам, команда уходит новому.
    fn send(&self, command: ListenerCommand) -> Result<(), String> {
        const NO_LISTENER: &str = "Микрофон недоступен: не удалось запустить захват звука.";
        for attempt in 0..2 {
            self.ensure_listener();
            let sent = unlock(&self.commands)
                .as_ref()
                .map(|sender| sender.send(command.clone()));
            match sent {
                Some(Ok(())) => {
                    if self.shared.alive.load(Ordering::Acquire) || attempt == 1 {
                        return Ok(());
                    }
                }
                Some(Err(_)) if attempt == 1 => {
                    return Err("Поток слушателя остановлен.".to_string())
                }
                None => return Err(NO_LISTENER.to_string()),
                _ => {}
            }
        }
        Err(NO_LISTENER.to_string())
    }

    /// Начинает запись фразы. `manual` — по кнопке, а не по wake word;
    /// `force_send` — отправить сразу, не показывая распознанный текст.
    pub fn start_listening(&self, manual: bool, force_send: bool) -> Result<(), String> {
        self.prepare_models();
        self.leave_continuous();
        self.send(ListenerCommand::StartListening {
            manual,
            force_send,
            hold: false,
        })
    }

    /// Запись по удержанию горячей клавиши: слушает, пока клавиша зажата,
    /// паузы внутри фразы её не заканчивают.
    pub fn start_hold_listening(&self) -> Result<(), String> {
        self.prepare_models();
        self.leave_continuous();
        self.send(ListenerCommand::StartListening {
            manual: true,
            force_send: true,
            hold: true,
        })
    }

    /// Выключает постоянное прослушивание, если оно было включено.
    fn leave_continuous(&self) {
        if self.shared.continuous.swap(false, Ordering::AcqRel) {
            let _ = self.send(ListenerCommand::StopContinuous);
            publish(&self.notifier, VoiceEvent::Toggle { active: false });
        }
    }

    /// Нажатие горячей клавиши в режиме «Нажать»: включает или выключает
    /// постоянное прослушивание.
    pub fn toggle_listening(&self) -> Result<(), String> {
        if self.continuous_active() {
            self.stop_toggle_listening();
            Ok(())
        } else {
            self.start_toggle_listening()
        }
    }

    /// Включает постоянное прослушивание: фразы уходят в чат сами, ассистент
    /// отвечает и продолжает слушать, пока клавишу не нажмут снова.
    pub fn start_toggle_listening(&self) -> Result<(), String> {
        self.prepare_models();
        self.shared.continuous.store(true, Ordering::Release);
        match self.send(ListenerCommand::StartContinuous { force_send: true }) {
            Ok(()) => {
                publish(&self.notifier, VoiceEvent::Toggle { active: true });
                Ok(())
            }
            Err(error) => {
                self.shared.continuous.store(false, Ordering::Release);
                Err(error)
            }
        }
    }

    /// Выключает постоянное прослушивание.
    pub fn stop_toggle_listening(&self) {
        let was = self.shared.continuous.swap(false, Ordering::AcqRel);
        let _ = self.send(ListenerCommand::StopContinuous);
        if was {
            publish(&self.notifier, VoiceEvent::Toggle { active: false });
        }
    }

    /// Заканчивает запись и отправляет фразу на распознавание.
    pub fn stop_listening(&self) {
        if self.continuous_active() {
            self.stop_toggle_listening();
            return;
        }
        let _ = self.send(ListenerCommand::StopListening);
    }

    /// Отменяет запись и текущий ответ (кнопка «Стоп»).
    pub fn cancel(&self) {
        let was_continuous = self.shared.continuous.swap(false, Ordering::AcqRel);
        let _ = self.send(if was_continuous {
            ListenerCommand::StopContinuous
        } else {
            ListenerCommand::CancelListening
        });
        self.cancel_turn();
        self.publish_state(VoiceState::Idle);
        if was_continuous {
            publish(&self.notifier, VoiceEvent::Toggle { active: false });
        }
    }

    /// Записывает три секунды уже обработанного звука и проигрывает запись.
    pub fn test_microphone(&self) -> Result<(), String> {
        // Динамик должен молчать: иначе в запись попадёт ответ ассистента.
        if self.shared.continuous.swap(false, Ordering::AcqRel) {
            publish(&self.notifier, VoiceEvent::Toggle { active: false });
        }
        self.cancel_turn();
        self.send(ListenerCommand::TestMicrophone)
    }

    /// Останавливает ответ модели и речь, не трогая запись.
    pub fn cancel_turn(&self) {
        if let Some(state) = self.shared.link.get() {
            let chat = read_lock(&self.shared.target_chat)
                .clone()
                .or_else(|| state.settings().active_chat_id);
            if let Some(chat) = chat {
                state.cancel_run(&chat);
            } else {
                state.stop_speech();
            }
        } else {
            self.playback.stop_all();
        }
    }

    /// Короткий звуковой сигнал: 0 — начало прослушивания, 1 — ошибка.
    pub fn earcon(&self, kind: usize) {
        let mut track = self.playback.new_track(self.playback.sample_rate());
        track.push(&crate::audio::earcon(kind, self.playback.sample_rate()));
        track.finish();
    }
}

async fn orchestrate(
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<Out>,
    context: Orchestrator,
) {
    while let Some(out) = receiver.recv().await {
        match out {
            Out::Event(VoiceEvent::State { state, manual }) => {
                *context
                    .shared
                    .state
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
                publish(&context.notifier, VoiceEvent::State { state, manual });
            }
            Out::Event(event) => publish(&context.notifier, event),
            Out::Wake { score } => {
                // Wake word во время ответа — перебивание: глушим и слушаем заново.
                if context.assistant_busy() {
                    context.interrupt_assistant();
                }
                publish(&context.notifier, VoiceEvent::Wake { score });
            }
            Out::BargeIn => {
                if context.assistant_busy() {
                    context.interrupt_assistant();
                }
            }
            Out::Utterance {
                samples,
                manual,
                force_send,
                continuous,
            } => {
                handle_utterance(&context, samples, manual, force_send, continuous).await;
            }
        }
    }
    *context
        .shared
        .state
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = VoiceState::Idle;
    publish(
        &context.notifier,
        VoiceEvent::State {
            state: VoiceState::Idle,
            manual: false,
        },
    );
}

impl Orchestrator {
    fn assistant_busy(&self) -> bool {
        matches!(
            *self
                .shared
                .state
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            VoiceState::Thinking | VoiceState::Speaking
        )
    }

    /// Ставит состояние и сообщает о нём интерфейсу.
    fn set_state(&self, state: VoiceState, manual: bool) {
        *self
            .shared
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
        publish(&self.notifier, VoiceEvent::State { state, manual });
    }

    fn idle(&self, manual: bool) {
        self.set_state(VoiceState::Idle, manual);
    }

    /// Прерывает текущий ответ и озвучивание: пользователь заговорил или
    /// услышан wake word.
    fn interrupt_assistant(&self) {
        if let Some(state) = self.shared.link.get() {
            let chat = read_lock(&self.shared.target_chat)
                .clone()
                .or_else(|| state.settings().active_chat_id);
            if let Some(chat) = chat {
                state.cancel_run(&chat);
            } else {
                state.stop_speech();
            }
        }
    }
}

/// Если в чате давно ничего не было, следующий голосовой вопрос начинает
/// новый разговор — так же, как это делает поле ввода для текста.
fn fresh_chat_after_idle(state: &Arc<AppState>, chat_id: String) -> String {
    // Пока включён режим «Нажать», разговор идёт непрерывно и новый чат
    // по таймауту не создаётся, даже если между фразами была пауза.
    if state.voice.continuous_active() {
        return chat_id;
    }
    let settings = state.settings();
    let seconds = settings.chats.new_chat_after_seconds;
    if seconds == 0 {
        return chat_id;
    }
    let Some(chat) = state.chats.get(&chat_id) else {
        return chat_id;
    };
    if chat.messages.is_empty() || now_ms() - chat.updated_at < i64::from(seconds) * 1_000 {
        return chat_id;
    }
    let fresh = state.chats.create(&settings.llm.model);
    let _ = state.update_settings(|settings| settings.active_chat_id = Some(fresh.id.clone()));
    log::info!("с последнего сообщения прошло больше {seconds} с — начинаю новый чат");
    fresh.id
}

async fn handle_utterance(
    context: &Orchestrator,
    samples: Vec<f32>,
    manual: bool,
    force_send: bool,
    continuous: bool,
) {
    context.set_state(VoiceState::Thinking, manual);
    let config = context.shared.config();
    let loaded = context
        .shared
        .engine
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let engine = match loaded {
        Some(engine) => engine,
        None => {
            let stt = Arc::clone(&context.stt);
            let (name, threads) = (config.stt_engine.clone(), config.stt_threads);
            match tauri::async_runtime::spawn_blocking(move || stt.load(&name, threads)).await {
                Ok(Ok(engine)) => {
                    *context
                        .shared
                        .engine
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some(Arc::clone(&engine));
                    engine
                }
                Ok(Err(error)) => {
                    context.shared.report_error(error);
                    context.idle(manual);
                    return;
                }
                Err(error) => {
                    log::warn!("распознавание прервано: {error}");
                    context.idle(manual);
                    return;
                }
            }
        }
    };
    let started = std::time::Instant::now();
    let language = config.stt_language.clone();
    let transcribed =
        tauri::async_runtime::spawn_blocking(move || engine.transcribe(&samples, &language)).await;
    let text = match transcribed {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => {
            log::error!("распознавание не удалось: {error}");
            publish(
                &context.notifier,
                VoiceEvent::Error {
                    message: format!("Распознавание не удалось: {error}"),
                },
            );
            context.idle(manual);
            return;
        }
        Err(error) => {
            log::warn!("распознавание прервано: {error}");
            context.idle(manual);
            return;
        }
    };
    log::info!("распознано за {:.2} с", started.elapsed().as_secs_f64());
    let text = listener::strip_wake_word(text.trim(), if manual { "" } else { &config.wake_model });
    // В постоянном прослушивании шум микрофона часто распознаётся как
    // «А.», «О.», «Y», «Да.» и т. п. — такие обрывки в чат не уходят.
    let Some(text) = listener::clean_transcript(&text, continuous) else {
        log::debug!("голос: отброшен шум «{}»", text.trim());
        context.idle(manual);
        return;
    };
    if text.is_empty() || (!manual && !listener::meaningful_command(&text)) {
        context.idle(manual);
        return;
    }
    publish(&context.notifier, VoiceEvent::Heard { text: text.clone() });
    let Some(state) = context.shared.link.get() else {
        context.idle(manual);
        return;
    };
    if !force_send && !config.auto_send {
        log::info!("голос: в поле ввода");
        publish(&context.notifier, VoiceEvent::Compose { text });
        context.idle(manual);
        return;
    }
    log::info!("голос: отправляю в чат");
    let mut chat_id = match read_lock(&context.shared.target_chat)
        .clone()
        .or_else(|| state.settings().active_chat_id)
    {
        Some(chat_id) => chat_id,
        None => String::new(),
    };
    // Цель могла остаться от удалённого чата — тогда голос молча падал.
    if chat_id.is_empty() || state.chats.get(&chat_id).is_none() {
        let chat = state.chats.create(&state.settings().llm.model);
        chat_id = chat.id;
        let _ = state.update_settings(|settings| settings.active_chat_id = Some(chat_id.clone()));
        *write_lock(&context.shared.target_chat) = Some(chat_id.clone());
    }
    // Голосовые сообщения идут мимо интерфейса, поэтому паузу проверяем здесь.
    let fresh = fresh_chat_after_idle(&state, chat_id.clone());
    if fresh != chat_id {
        chat_id = fresh;
        *write_lock(&context.shared.target_chat) = Some(chat_id.clone());
    }
    let speak = state.settings().tts.enabled;
    match state.start_turn(&chat_id, &text, MessageSource::Voice, speak) {
        Ok((user, assistant)) => {
            // Без озвучивания голосовой режим заканчивается сразу: ответ придёт текстом.
            if !speak {
                context.idle(manual);
            }
            context.notifier.emit(
                "chat/voice-sent",
                json!({ "chatId": chat_id, "user": user, "assistant": assistant }),
            );
        }
        Err(error) => {
            publish(
                &context.notifier,
                VoiceEvent::Error {
                    message: error.clone(),
                },
            );
            context.notifier.emit(
                "chat/status",
                json!({ "chatId": chat_id, "status": "error", "error": error, "source": "voice" }),
            );
            context.idle(manual);
        }
    }
}
