//! Синтез речи голосового ответа: фразы из потока текста уходят в Fish Audio,
//! аудио встаёт в очередь воспроизведения строго по порядку.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;
use tokio::task::JoinSet;

use crate::{
    audio::{
        playback::{Playback, TrackHandle},
        wav::WavStream,
    },
    fish::{FishClient, StreamCallbacks, SynthesizeRequest, WordTiming},
    state::{AppState, Notifier},
    util::{unlock, CancelFlag},
};

/// Сколько фраз может синтезироваться одновременно (остальные ждут очереди).
const MAX_INFLIGHT: usize = 3;

pub struct SpeechPipeline {
    phrases: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    worker: Option<tauri::async_runtime::JoinHandle<()>>,
    cancel: CancelFlag,
    playback: Arc<Playback>,
}

impl SpeechPipeline {
    /// `None`, если озвучивание не запрошено. Ошибка — если Fish Audio не настроен.
    pub fn start(
        state: Arc<AppState>,
        cancel: CancelFlag,
        speak: bool,
    ) -> Result<Option<Self>, String> {
        if !speak {
            return Ok(None);
        }
        let (client, request) = state.speech_setup()?;
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        let playback = Arc::clone(&state.playback);
        let worker = tauri::async_runtime::spawn(drain_queue(
            receiver,
            client,
            request,
            Arc::clone(&playback),
            Arc::clone(&state.notifier),
            cancel.clone(),
            state,
        ));
        Ok(Some(SpeechPipeline {
            phrases: Some(sender),
            worker: Some(worker),
            cancel,
            playback,
        }))
    }

    pub fn push_phrase(&self, phrase: &str) {
        if let Some(sender) = &self.phrases {
            let _ = sender.send(phrase.to_string());
        }
    }

    /// Прерывает синтез и гасит звучащую речь.
    pub fn abort(&mut self) {
        self.cancel.cancel();
        self.phrases.take();
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
        self.playback.stop_all();
    }

    /// Дожидается конца всех фраз.
    pub async fn finish(mut self) {
        self.phrases.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.await;
        }
    }
}

pub(crate) async fn drain_queue(
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<String>,
    client: Arc<FishClient>,
    request: SynthesizeRequest,
    playback: Arc<Playback>,
    notifier: Arc<Notifier>,
    cancel: CancelFlag,
    state: Arc<AppState>,
) {
    let mut tasks = JoinSet::new();
    let mut inflight = 0_usize;
    let mut index = 0_usize;
    while let Some(phrase) = receiver.recv().await {
        if cancel.is_cancelled() {
            break;
        }
        while inflight >= MAX_INFLIGHT {
            if tasks.join_next().await.is_some() {
                inflight -= 1;
            }
        }
        let mut request = request.clone();
        request.text = phrase;
        // Место в очереди занимается сразу, по номеру фразы: сеть может
        // отдать аудио следующей фразы раньше, но звучать она будет после.
        let track = Arc::new(Mutex::new(Some(playback.reserve_ordered(index as u64))));
        tasks.spawn(synthesize_phrase(
            request,
            index,
            Arc::clone(&client),
            track,
            Arc::clone(&notifier),
            cancel.clone(),
            Arc::clone(&state),
        ));
        inflight += 1;
        index += 1;
    }
    while tasks.join_next().await.is_some() {}
    // Ждём, пока договорит последняя фраза.
    while !cancel.is_cancelled() && playback.is_playing() {
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    if !cancel.is_cancelled() {
        state.mark_speaking(false);
        state.voice.sync_state(crate::voice::VoiceState::Idle);
        notifier.emit("voice/state", json!({ "state": "idle" }));
    }
}

async fn synthesize_phrase(
    request: SynthesizeRequest,
    index: usize,
    client: Arc<FishClient>,
    track: Arc<Mutex<Option<TrackHandle>>>,
    notifier: Arc<Notifier>,
    cancel: CancelFlag,
    state: Arc<AppState>,
) {
    if cancel.is_cancelled() {
        // Освобождаем занятое место, иначе очередь будет ждать пустую дорожку.
        if let Some(mut handle) = unlock(&track).take() {
            handle.finish();
        }
        return;
    }
    let phrase = request.text.clone();
    // Тайминги по номеру чанка: Fish может повторить снимок или прислать его позже.
    let words: Arc<Mutex<BTreeMap<i64, Vec<WordTiming>>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let wav = Mutex::new(WavStream::default());
    let result = {
        let track = Arc::clone(&track);
        let words = Arc::clone(&words);
        let state = Arc::clone(&state);
        let callbacks = StreamCallbacks {
            audio: &|bytes: &[u8]| {
                let mut wav = unlock(&wav);
                let samples = match wav.feed(bytes) {
                    Ok(samples) => samples,
                    Err(error) => {
                        log::error!("аудио Fish Audio: {error}");
                        return;
                    }
                };
                if samples.is_empty() {
                    return;
                }
                let rate = wav.info().map(|info| info.sample_rate).unwrap_or(44_100);
                drop(wav);
                let mut slot = unlock(&track);
                if let Some(handle) = slot.as_mut() {
                    handle.push_at(rate, &samples);
                }
                drop(slot);
                // Отменённый конвейер договоривает сеть молча и состояние не меняет.
                if !cancel.is_cancelled() && !state.speaking() {
                    state.mark_speaking(true);
                    state.voice.sync_state(crate::voice::VoiceState::Speaking);
                    state
                        .notifier
                        .emit("voice/state", json!({ "state": "speaking" }));
                }
            },
            timings: &|chunk: i64, timings: &[WordTiming]| {
                unlock(&words).insert(chunk, timings.to_vec());
            },
        };
        client.synthesize_stream(&request, callbacks).await
    };
    if let Err(error) = result {
        log::warn!("синтез фразы не удался: {error}");
        if !cancel.is_cancelled() {
            notifier.emit(
                "voice/error",
                json!({ "message": format!("Fish Audio не озвучил фразу: {error}") }),
            );
        }
    }
    let handle = unlock(&track).take();
    if let Some(mut handle) = handle {
        handle.finish();
        if !cancel.is_cancelled() {
            highlight(handle, index, phrase, words, notifier).await;
        }
    }
}

/// Слова из всех полученных снимков, по времени начала.
fn word_list(words: &Arc<Mutex<BTreeMap<i64, Vec<WordTiming>>>>) -> Vec<WordTiming> {
    let mut list: Vec<WordTiming> = unlock(words).values().flatten().cloned().collect();
    list.sort_by(|first, second| first.start.total_cmp(&second.start));
    list
}

/// Сообщает интерфейсу, какая фраза звучит и какое слово произносится.
async fn highlight(
    handle: TrackHandle,
    index: usize,
    phrase: String,
    words: Arc<Mutex<BTreeMap<i64, Vec<WordTiming>>>>,
    notifier: Arc<Notifier>,
) {
    let mut started = false;
    let mut next_word = 0_usize;
    let mut sent = usize::MAX;
    while handle.is_pending() {
        let played = handle.played_seconds();
        let list = word_list(&words);
        if played > 0.0 && !started {
            started = true;
        }
        // Тайминги могли прийти после начала звука: обновляем строку, когда они меняются.
        if started && list.len() != sent {
            sent = list.len();
            notifier.emit(
                "voice/segment",
                json!({ "index": index, "text": phrase, "words": list }),
            );
        }
        if started {
            while next_word < list.len() && list[next_word].start <= played + 0.06 {
                notifier.emit("voice/word", json!({ "index": index, "word": next_word }));
                next_word += 1;
            }
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    if started {
        notifier.emit(
            "voice/segment",
            json!({ "index": null, "text": "", "words": [] }),
        );
    }
}
