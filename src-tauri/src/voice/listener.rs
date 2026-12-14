//! Поток слушателя: читает микрофон кадрами по 16 мс, ведёт VAD, ловит wake word,
//! записывает фразу и отдаёт её оркестратору.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
        Arc,
    },
    time::{Duration, Instant},
};

use tokio::sync::mpsc::UnboundedSender;

use super::{ListenerCommand, Out, Shared, VoiceConfig, VoiceEvent, VoiceState};
use crate::{
    audio::{
        capture::{Mic, CAPTURE_RATE, STT_RATE},
        enhance::MicEnhancer,
        resample::Resampler,
    },
    util::unlock,
    vad::VoiceActivity,
};

/// Кадр VAD: 256 отсчётов при 16 кГц.
const FRAME: usize = 256;
const WAKE_CHUNK: usize = 1280;
/// Сколько недавнего звука хранится, чтобы запись началась чуть раньше команды.
const HISTORY: usize = 12_800;
const PREROLL_WAKE: usize = 6400;
/// При перебивании в буфере ещё звучит ответ ассистента — берём меньше.
const PREROLL_BARGE_IN: usize = 2400;
/// Короче этого фраза не отправляется.
const MIN_UTTERANCE: usize = 1600;
const PARTIAL_WINDOW: usize = 12 * 16_000;
const PARTIAL_INTERVAL: usize = 19_200;
const MAX_UTTERANCE: usize = 30 * 16_000;
const NO_SPEECH_TIMEOUT: Duration = Duration::from_millis(6000);
/// Хвост wake word после срабатывания детектора не должен считаться началом
/// команды: иначе пауза после «Hey Nova» уходит в распознавание как фраза.
const WAKE_TAIL_GRACE: Duration = Duration::from_millis(450);
/// После этого хвост слова точно закончился, и речь можно считать командой.
const WAKE_TAIL_SKIP: Duration = Duration::from_millis(150);
/// Тишина, после которой хвост слова точно закончился.
const WAKE_TAIL_SILENCE_MS: u32 = 100;
/// Демо микрофона: три секунды записи уже обработанного звука.
const MIC_TEST_SAMPLES: usize = CAPTURE_RATE as usize * 3;
const IDLE_SHUTDOWN: Duration = Duration::from_secs(8);
const WAKE_COOLDOWN: Duration = Duration::from_millis(2500);
/// Aria-wake сам применяет порог и отдаёт готовое срабатывание, поэтому
/// ждать серию кадров не нужно: одного детекта достаточно.
pub(crate) const WAKE_PATIENCE: usize = 1;
const POLL: Duration = Duration::from_millis(4);
const NO_MICROPHONE: &str = "В системе нет микрофона.";
const NOT_HEARD: &str = "Я вас не слышу. Проверьте микрофон и скажите ещё раз.";

struct Session {
    manual: bool,
    force_send: bool,
    /// Запись держится горячей клавишей: пауза в конце фразы не завершает её.
    hold: bool,
    started: Instant,
    has_speech: bool,
    /// Хвост wake word стих — дальше речь считается командой.
    tail_done: bool,
    /// После хвоста уже была речь: короткая команда не теряется на паузе.
    tail_heard: bool,
    utterance: Vec<f32>,
    partial_mark: usize,
    generation: u64,
}

enum Step {
    Continue,
    Finish,
    Cancel,
}

struct MicTest {
    samples: Vec<f32>,
    /// Пока запись проигрывается, микрофон не слушаем: иначе wake word
    /// услышит сам себя из динамика.
    until: Option<Instant>,
}

struct Worker<'a> {
    shared: &'a Arc<Shared>,
    out: &'a UnboundedSender<Out>,
    config: VoiceConfig,
    vad: VoiceActivity,
    history: VecDeque<f32>,
    wake_chunk: Vec<i16>,
    pcm: Vec<i16>,
    cooldown: Option<Instant>,
    session: Option<Session>,
    /// Идёт запись демо микрофона: wake word и VAD в это время молчат.
    test: Option<MicTest>,
    partial_busy: Arc<AtomicBool>,
    tick: u32,
    /// Сколько кадров подряд оценка wake word была не ниже порога.
    wake_run: usize,
}

/// Тело потока слушателя. Живёт, пока нужен микрофон: включён wake word или идёт
/// запись; через 8 секунд без дела закрывает устройство.
pub(crate) fn run(
    shared: Arc<Shared>,
    commands: Receiver<ListenerCommand>,
    out: UnboundedSender<Out>,
) {
    let result = listen(&shared, &commands, &out);
    shared.alive.store(false, Ordering::Release);
    let _ = out.send(Out::Event(VoiceEvent::State {
        state: VoiceState::Idle,
        manual: false,
    }));
    let _ = out.send(Out::Event(VoiceEvent::MicTest { active: false }));
    if let Err(error) = result {
        log::error!("слушатель остановлен: {error}");
        shared.report_error(error);
        // Сами не перезапускаемся: ждём, пока контроллер поднимет новый поток.
        let _ = commands.recv();
    }
}

fn listen(
    shared: &Arc<Shared>,
    commands: &Receiver<ListenerCommand>,
    out: &UnboundedSender<Out>,
) -> Result<(), String> {
    let config = shared.config();
    let device = crate::audio::devices::find(&config.input_device, true)
        .ok_or_else(|| NO_MICROPHONE.to_string())?;
    let mic = Mic::open(device)?;
    log::info!(
        "слушатель: микрофон «{}», {} Гц",
        mic.device_name,
        mic.native_rate
    );
    let mut worker = Worker::new(shared, out, config);
    let mut enhancer = MicEnhancer::new();
    let mut to_stt = Resampler::new(CAPTURE_RATE, STT_RATE, 1);
    let mut to_detect = Resampler::new(CAPTURE_RATE, STT_RATE, 1);
    // Сырой звук 48 кГц, накопленный с прошлого прохода.
    let mut raw: Vec<f32> = Vec::with_capacity(CAPTURE_RATE as usize / 50);
    // Звук 16 кГц: между проходами может остаться неполный кадр.
    let mut pending: Vec<f32> = Vec::with_capacity(FRAME * 256);
    let mut detect_pending: Vec<f32> = Vec::with_capacity(FRAME * 256);
    let mut idle_since = Instant::now();
    let mut tick = 0_u32;
    loop {
        match commands.recv_timeout(POLL) {
            Ok(ListenerCommand::Shutdown) => return Ok(()),
            Ok(command) => {
                worker.handle(command);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        tick = tick.wrapping_add(1);
        if tick % 64 == 0 {
            worker.refresh_config();
        }
        raw.clear();
        mic.ring().drain(&mut raw);
        // Шумоподавление и авто-громкость работают только в ветке распознавания
        // и демо. VAD и wake word получают сырой звук микрофона: очистка и
        // громкость искажают для них тишину и хвосты слов.
        let enhanced = if worker.config.noise_suppression || worker.config.auto_gain {
            enhancer.process(
                &raw,
                worker.config.noise_suppression,
                worker.config.auto_gain,
            )
        } else {
            enhancer.reset();
            let samples = std::mem::take(&mut raw);
            crate::audio::enhance::Enhanced {
                monitor: samples.clone(),
                speech: samples,
            }
        };
        // Обе ветки опускаются до 16 кГц одинаково, поэтому кадры совпадают.
        to_stt.process_into(&enhanced.speech, &mut pending);
        to_detect.process_into(&enhanced.monitor, &mut detect_pending);
        let frames = (pending.len() / FRAME).min(detect_pending.len() / FRAME);
        let busy = worker.frames(
            &pending[..frames * FRAME],
            &detect_pending[..frames * FRAME],
            &enhanced.speech,
        );
        pending.drain(..frames * FRAME);
        detect_pending.drain(..frames * FRAME);
        if busy {
            idle_since = Instant::now();
        } else if !worker.config.wake_enabled
            && !worker.probing()
            && idle_since.elapsed() >= IDLE_SHUTDOWN
        {
            // Флаг снимаем до последней проверки канала: команда, присланная в момент выхода, не потеряется.
            shared.alive.store(false, Ordering::Release);
            match commands.try_recv() {
                Ok(ListenerCommand::Shutdown) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(command) => {
                    shared.alive.store(true, Ordering::Release);
                    idle_since = Instant::now();
                    let _ = worker.handle(command);
                }
                Err(TryRecvError::Empty) => return Ok(()),
            }
        }
    }
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Arc<Shared>, out: &'a UnboundedSender<Out>, config: VoiceConfig) -> Self {
        Worker {
            shared,
            out,
            config,
            vad: VoiceActivity::default(),
            history: VecDeque::with_capacity(HISTORY * 2),
            wake_chunk: Vec::with_capacity(WAKE_CHUNK * 2),
            pcm: Vec::with_capacity(FRAME),
            cooldown: None,
            session: None,
            test: None,
            partial_busy: Arc::new(AtomicBool::new(false)),
            tick: 0,
            wake_run: 0,
        }
    }

    fn refresh_config(&mut self) {
        self.config = self.shared.config();
        if let Some(detector) = unlock(&self.shared.detector).as_ref() {
            if let Ok(mut detector) = detector.lock() {
                detector.set_threshold(self.config.threshold);
            }
        }
    }

    /// Идёт ли проверка wake word в настройках.
    fn probing(&self) -> bool {
        self.shared.probing.load(Ordering::Acquire)
    }

    fn emit(&self, event: VoiceEvent) {
        let _ = self.out.send(Out::Event(event));
    }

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

    fn reset_detector(&self) {
        if let Some(detector) = unlock(&self.shared.detector).as_ref() {
            if let Ok(mut detector) = detector.lock() {
                detector.reset();
            }
        }
    }

    fn earcon(&self, kind: usize) {
        let playback = &self.shared.playback;
        let mut track = playback.new_track(playback.sample_rate());
        track.push(&crate::audio::earcon(kind, playback.sample_rate()));
        track.finish();
    }

    /// Проигрывает записанное демо через динамик, предварив коротким сигналом.
    fn play_mic_test(&self, samples: Vec<f32>) {
        if !self.shared.playback.is_available() {
            self.emit(VoiceEvent::MicTest { active: false });
            self.shared.report_error(
                "Нет устройства вывода — запись микрофона не прослушать.".to_string(),
            );
            return;
        }
        let playback = &self.shared.playback;
        let rate = playback.sample_rate();
        let mut beep = playback.new_track(rate);
        beep.push(&crate::audio::earcon(0, rate));
        beep.finish();
        let mut track = playback.new_track(CAPTURE_RATE);
        track.push(&samples);
        track.finish();
        self.emit(VoiceEvent::MicTest { active: false });
    }

    /// Команда от интерфейса. Возвращает `false` для завершения потока.
    fn handle(&mut self, command: ListenerCommand) -> bool {
        match command {
            ListenerCommand::Shutdown => return false,
            ListenerCommand::StartListening {
                manual,
                force_send,
                hold,
            } => {
                // Пока идёт демо микрофона, обычная запись не начинается.
                if self.test.is_some() {
                    return true;
                }
                match self.session.as_ref() {
                    // Повторное нажатие кнопки останавливает запись. Автоповтор
                    // зажатой горячей клавиши при этом ничего не ломает.
                    Some(session) if session.manual && !session.hold => self.finish(),
                    Some(_) => {}
                    None => {
                        let preroll = if self.assistant_busy() {
                            PREROLL_BARGE_IN
                        } else {
                            PREROLL_WAKE
                        };
                        self.start_listening(manual, force_send, preroll, hold);
                    }
                }
            }
            ListenerCommand::StopListening => self.finish(),
            ListenerCommand::CancelListening => self.cancel(None),
            ListenerCommand::TestMicrophone => {
                self.cancel(None);
                self.test = Some(MicTest {
                    samples: Vec::with_capacity(MIC_TEST_SAMPLES),
                    until: None,
                });
                self.emit(VoiceEvent::MicTest { active: true });
            }
        }
        true
    }

    /// Прокручивает целые кадры 16 кГц. `samples` — звук для распознавания
    /// (после авто-громкости), `detect` — для VAD и wake word, `wide` — тот же
    /// звук в 48 кГц для демо микрофона без потери качества.
    fn frames(&mut self, samples: &[f32], detect: &[f32], wide: &[f32]) -> bool {
        if matches!(&self.test, Some(MicTest { until: None, .. })) {
            let complete = {
                let test = self.test.as_mut().expect("демо микрофона");
                test.samples.extend_from_slice(wide);
                test.samples.len() >= MIC_TEST_SAMPLES
            };
            if complete {
                let test = self.test.take().expect("демо микрофона");
                let seconds = test.samples.len() as f32 / CAPTURE_RATE as f32;
                self.play_mic_test(test.samples);
                self.test = Some(MicTest {
                    samples: Vec::new(),
                    until: Some(Instant::now() + Duration::from_secs_f32(seconds + 0.4)),
                });
            }
            return true;
        }
        if let Some(until) = self.test.as_ref().and_then(|test| test.until) {
            // Пока демо играет, микрофон не слушаем: wake word услышал бы сам себя.
            if Instant::now() >= until {
                self.test = None;
                self.wake_chunk.clear();
                self.reset_detector();
                self.vad.reset();
            }
            return true;
        }
        for (speech, detect) in samples.chunks_exact(FRAME).zip(detect.chunks_exact(FRAME)) {
            self.frame(speech, detect);
        }
        self.session.is_some()
    }

    fn frame(&mut self, samples: &[f32], detect: &[f32]) {
        self.pcm.clear();
        self.pcm.extend(
            detect
                .iter()
                .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0) as i16),
        );
        let speech = self.vad.process(&self.pcm);
        self.history.extend(samples.iter().copied());
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
        self.tick = self.tick.wrapping_add(1);

        let rms = (detect.iter().map(|sample| sample * sample).sum::<f32>()
            / detect.len().max(1) as f32)
            .sqrt();
        let level = ((20.0 * rms.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
        if self.tick % 2 == 0 && (self.session.is_some() || level > 0.02) {
            self.emit(VoiceEvent::Level { level, speech });
        }

        let pcm = std::mem::take(&mut self.pcm);
        self.wake(&pcm);
        self.pcm = pcm;

        let mut session = match self.session.take() {
            Some(session) => session,
            None => return,
        };
        session.utterance.extend_from_slice(samples);
        let step = Self::advance(
            &self.config,
            &mut session,
            speech,
            self.vad.silence_run_ms(),
            self.shared,
            &self.partial_busy,
        );
        self.session = Some(session);
        match step {
            Step::Continue => {}
            Step::Finish => self.finish(),
            Step::Cancel => self.cancel(Some(NOT_HEARD)),
        }
    }

    /// Решает по кадру, продолжать ли запись.
    fn advance(
        config: &VoiceConfig,
        session: &mut Session,
        speech: bool,
        silence_ms: u32,
        shared: &Arc<Shared>,
        busy: &Arc<AtomicBool>,
    ) -> Step {
        if speech_counts(
            session.manual,
            &mut session.tail_done,
            &mut session.tail_heard,
            session.started.elapsed(),
            speech,
            silence_ms,
        ) {
            session.has_speech = true;
        }
        // Пока горячая клавиша зажата, пауза — это просто пауза. Запись
        // заканчивает только отпускание (или предохранитель по длине).
        if !session.hold && session.has_speech && silence_ms >= config.silence_ms {
            return Step::Finish;
        }
        if !session.hold && !session.has_speech && session.started.elapsed() >= NO_SPEECH_TIMEOUT {
            return Step::Cancel;
        }
        if session.utterance.len() >= MAX_UTTERANCE {
            return Step::Finish;
        }
        if session.has_speech && session.utterance.len() - session.partial_mark >= PARTIAL_INTERVAL
        {
            session.partial_mark = session.utterance.len();
            request_partial(shared, busy, session);
        }
        Step::Continue
    }

    /// Wake word ловится в покое и, если разрешено перебивание, во время ответа ассистента.
    fn wake(&mut self, pcm: &[i16]) {
        let probing = self.probing();
        let allowed = (self.config.wake_enabled || probing)
            && self.session.is_none()
            && (!self.assistant_busy() || self.config.barge_in);
        if !allowed {
            self.wake_chunk.clear();
            return;
        }
        self.wake_chunk.extend_from_slice(pcm);
        if self.wake_chunk.len() < WAKE_CHUNK {
            return;
        }
        let chunk: Vec<i16> = self.wake_chunk.drain(..WAKE_CHUNK).collect();
        let Some(detector) = unlock(&self.shared.detector).clone() else {
            return;
        };
        let scores = match unlock(&detector).process(&chunk) {
            Ok(scores) => scores,
            Err(error) => {
                log::warn!("wake word: {error}");
                return;
            }
        };
        if probing {
            // В настройках показываем каждую оценку — так проще подобрать порог.
            for score in &scores {
                self.emit(VoiceEvent::Probe { score: *score });
            }
        }
        // Aria-wake уже сравнил оценку с порогом и вернул готовое срабатывание.
        let patience = WAKE_PATIENCE;
        let mut heard = false;
        let mut best = 0.0_f32;
        for score in &scores {
            best = best.max(*score);
            self.wake_run = if *score >= self.config.threshold {
                self.wake_run + 1
            } else {
                0
            };
            if self.wake_run >= patience {
                heard = true;
                self.wake_run = 0;
            }
        }
        if !heard {
            return;
        }
        let score = best;
        // Оценка опаздывает за самим словом, поэтому рядом с срабатыванием уже должна быть речь.
        // Окно шире, чем сам хвост: тихая или медленная фраза иначе отбрасывается.
        let cooled_down = self.cooldown.is_none_or(|until| Instant::now() >= until);
        if !cooled_down || !self.vad.speech_between(80, 900) {
            return;
        }
        self.reset_detector();
        log::info!(
            "wake word услышан: модель {}, порог {:.2}",
            self.config.wake_model,
            self.config.threshold
        );
        let _ = self.out.send(Out::Wake { score });
        let preroll = if self.assistant_busy() {
            PREROLL_BARGE_IN
        } else {
            PREROLL_WAKE
        };
        // Настройка «отправлять сразу» действует и на фразы после wake word.
        self.start_listening(false, self.config.auto_send, preroll, false);
        self.cooldown = Some(Instant::now() + WAKE_COOLDOWN);
    }

    fn start_listening(&mut self, manual: bool, force_send: bool, preroll: usize, hold: bool) {
        let keep = preroll.min(self.history.len());
        let utterance = self
            .history
            .iter()
            .skip(self.history.len() - keep)
            .copied()
            .collect();
        self.session = Some(Session {
            manual,
            force_send,
            hold,
            started: Instant::now(),
            has_speech: false,
            tail_done: manual,
            tail_heard: false,
            utterance,
            partial_mark: preroll,
            generation: self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1,
        });
        self.vad.reset();
        if manual && self.config.sounds {
            self.earcon(0);
        }
        self.emit(VoiceEvent::State {
            state: VoiceState::Listening,
            manual,
        });
    }

    /// Заканчивает запись и отдаёт фразу на распознавание.
    fn finish(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let samples = trim_lead(&session.utterance);
        if samples.len() >= MIN_UTTERANCE {
            let _ = self.out.send(Out::Utterance {
                samples,
                manual: session.manual,
                force_send: session.force_send,
            });
        } else {
            self.emit(VoiceEvent::State {
                state: VoiceState::Idle,
                manual: session.manual,
            });
        }
    }

    /// Отбрасывает запись. `message` — что сказать пользователю (`None` — промолчать).
    fn cancel(&mut self, message: Option<&str>) {
        let Some(session) = self.session.take() else {
            return;
        };
        self.emit(VoiceEvent::State {
            state: VoiceState::Idle,
            manual: session.manual,
        });
        if let (Some(message), true, true) = (message, session.manual, self.config.sounds) {
            self.earcon(1);
            self.emit(VoiceEvent::Error {
                message: message.to_string(),
            });
        }
    }
}

/// Речь после wake word считается командой только когда хвост слова стих:
/// сначала нужна пауза, а если речь идёт без паузы — истекает короткий запас времени.
fn speech_counts(
    manual: bool,
    tail_done: &mut bool,
    tail_heard: &mut bool,
    elapsed: Duration,
    speech: bool,
    silence_ms: u32,
) -> bool {
    if manual {
        return speech;
    }
    if !*tail_done {
        if speech && elapsed >= WAKE_TAIL_SKIP {
            *tail_heard = true;
        }
        if !speech && silence_ms >= WAKE_TAIL_SILENCE_MS {
            *tail_done = true;
            return *tail_heard;
        } else if speech && elapsed >= WAKE_TAIL_GRACE {
            *tail_done = true;
            return true;
        }
        return false;
    }
    speech
}

/// Промежуточный результат: распознаёт последние секунды записи в фоне.
fn request_partial(shared: &Arc<Shared>, busy: &Arc<AtomicBool>, session: &Session) {
    if busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(engine) = shared
        .engine
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    else {
        busy.store(false, Ordering::Release);
        return;
    };
    let start = session.utterance.len().saturating_sub(PARTIAL_WINDOW);
    let samples = session.utterance[start..].to_vec();
    let config = shared.config();
    let language = config.stt_language;
    let wake_model = if session.manual {
        String::new()
    } else {
        config.wake_model
    };
    let generation = session.generation;
    let busy = Arc::clone(busy);
    let notifier = Arc::clone(&shared.notifier);
    let generations = Arc::clone(&shared.generation);
    tauri::async_runtime::spawn(async move {
        let transcribed = tauri::async_runtime::spawn_blocking(move || {
            engine
                .transcribe(&samples, &language)
                .map(|text| strip_wake_word(text.trim(), &wake_model))
        })
        .await;
        busy.store(false, Ordering::Release);
        if let Ok(Ok(text)) = transcribed {
            // Пока шло распознавание, запись могла закончиться или начаться заново.
            if generations.load(Ordering::Acquire) == generation && !text.is_empty() {
                notifier.emit("voice/partial", serde_json::json!({ "text": text }));
            }
        }
    });
}

/// Убирает тишину в начале записи, оставляя 120 мс перед первым звуком.
fn trim_lead(samples: &[f32]) -> Vec<f32> {
    const WINDOW: usize = 160;
    /// Окон перед первым звуком (120 мс).
    const LEAD: usize = 12;
    const PEAK: f32 = 0.012;
    let first = samples
        .chunks_exact(WINDOW)
        .position(|window| window.iter().any(|sample| sample.abs() > PEAK));
    match first {
        Some(index) => samples[index.saturating_sub(LEAD) * WINDOW..].to_vec(),
        None => samples[samples.len().saturating_sub(MIN_UTTERANCE)..].to_vec(),
    }
}

fn spellings(word: &str) -> &'static [&'static str] {
    match word {
        "Hey" => &["hey", "хей", "хэй", "эй", "хай"],
        "Jarvis" => &["jarvis", "джарвис", "джарвес", "жарвис", "джарвиз"],
        "Mycroft" => &["mycroft", "майкрофт", "майкрас", "майкрос", "майсрофт"],
        "Alexa" => &["alexa", "алекса", "алекс", "алёкса", "алекста"],
        _ => &[],
    }
}

/// Похожесть строк: 1 — совпадают, 0 — ничего общего.
fn similar(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let b_chars: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b_chars.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b_chars.iter().enumerate() {
            current.push(
                (previous[j] + usize::from(ca != *cb))
                    .min(previous[j + 1] + 1)
                    .min(current[j] + 1),
            );
        }
        previous = current;
    }
    1.0 - previous[b_chars.len()] as f32 / a.chars().count().max(b_chars.len()).max(1) as f32
}

/// Первое слово строки (буквы и цифры, маленькими буквами) и остаток после него.
fn first_word(text: &str) -> (String, &str) {
    let candidate = text.trim_start_matches(|ch: char| !ch.is_alphanumeric());
    let length = candidate
        .find(|ch: char| !ch.is_alphanumeric())
        .unwrap_or(candidate.len());
    (candidate[..length].to_lowercase(), &candidate[length..])
}

/// Убирает wake word из начала распознанной фразы («Джарвис, погода» → «погода»).
/// Есть ли в тексте слово хотя бы из двух букв. Обрывки wake word часто
/// распознаются как «О, Y» или одна буква — это не команда.
pub fn meaningful_command(text: &str) -> bool {
    text.split(|ch: char| !ch.is_alphanumeric())
        .any(|word| word.chars().count() >= 2)
}

/// Одно лишь слово «Hey» не считается: иначе пропадёт обычное обращение.
pub fn strip_wake_word(text: &str, model_id: &str) -> String {
    let Some(model) = crate::wakeword::model(model_id) else {
        return text.to_string();
    };
    let words: Vec<&str> = model.phrase.split_whitespace().collect();
    let mut rest = text.trim_start();
    let mut distinctive = false;
    for _ in 0..words.len() + 1 {
        let (head, tail) = first_word(rest);
        if head.is_empty() {
            break;
        }
        let Some(found) = words.iter().find(|word| {
            spellings(word)
                .iter()
                .any(|spelling| similar(&head, spelling) >= 0.72)
        }) else {
            break;
        };
        distinctive |= !found.eq_ignore_ascii_case("hey");
        rest = tail;
    }
    if !distinctive {
        return text.to_string();
    }
    rest.trim_start_matches(|ch: char| !ch.is_alphanumeric())
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_word_is_stripped_from_the_phrase() {
        assert_eq!(
            strip_wake_word("Hey Jarvis, какая погода", "hey_jarvis"),
            "какая погода"
        );
        assert_eq!(
            strip_wake_word("Хей Джарвис, какая погода", "hey_jarvis"),
            "какая погода"
        );
        assert_eq!(
            strip_wake_word("джарвис включи свет", "hey_jarvis"),
            "включи свет"
        );
        assert_eq!(
            strip_wake_word("Hey Mycroft: время?", "hey_mycroft"),
            "время?"
        );
        assert_eq!(strip_wake_word("Алекс, привет", "alexa"), "привет");
    }

    #[test]
    fn ordinary_words_survive() {
        assert_eq!(
            strip_wake_word("какая погода", "hey_jarvis"),
            "какая погода"
        );
        assert_eq!(strip_wake_word("погода", "alexa"), "погода");
        assert_eq!(strip_wake_word(" Hey Jarvis", "custom"), " Hey Jarvis");
        assert_eq!(strip_wake_word("Эй, погода", "hey_mycroft"), "Эй, погода");
        assert_eq!(
            strip_wake_word("Александра, привет", "alexa"),
            "Александра, привет"
        );
    }

    #[test]
    fn wake_fragments_are_not_commands() {
        assert!(!meaningful_command("О, Y"));
        assert!(!meaningful_command("Y"));
        assert!(!meaningful_command(" , . "));
        assert!(meaningful_command("да"));
        assert!(meaningful_command("нет."));
        assert!(meaningful_command("включи свет"));
    }

    #[test]
    fn wake_tail_is_not_treated_as_speech() {
        let mut tail = false;
        let mut heard = false;
        // Хвост слова: речи ещё нет команды.
        assert!(!speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(100),
            true,
            0
        ));
        // Пауза после wake word: дальше любая речь — команда.
        assert!(!speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(600),
            false,
            WAKE_TAIL_SILENCE_MS
        ));
        assert!(speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(700),
            true,
            0
        ));

        let mut tail = false;
        let mut heard = false;
        assert!(!speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(600),
            false,
            20
        ));
        // Без паузы команда засчитывается после запаса времени.
        assert!(speech_counts(
            false,
            &mut tail,
            &mut heard,
            WAKE_TAIL_GRACE,
            true,
            0
        ));

        // Короткая команда сразу после wake word не теряется: речь после
        // хвоста запоминается, и пауза её засчитывает.
        let mut tail = false;
        let mut heard = false;
        assert!(!speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(200),
            true,
            0
        ));
        assert!(speech_counts(
            false,
            &mut tail,
            &mut heard,
            Duration::from_millis(300),
            false,
            WAKE_TAIL_SILENCE_MS
        ));

        let mut tail = false;
        let mut heard = false;
        assert!(speech_counts(
            true,
            &mut tail,
            &mut heard,
            Duration::ZERO,
            true,
            0
        ));
    }

    #[test]
    fn lead_silence_is_trimmed_with_a_margin() {
        let mut samples = vec![0.0_f32; 16_000];
        for (index, sample) in samples.iter_mut().enumerate().skip(8000) {
            *sample = ((index - 8000) as f32 * 0.1).sin() * 0.5;
        }
        let trimmed = trim_lead(&samples);
        assert_eq!(trimmed.len(), 16_000 - 8000 + 1920);
        assert_eq!(trim_lead(&vec![0.0; 4000]).len(), MIN_UTTERANCE);
    }
}
