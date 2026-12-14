//! Воспроизведение: очередь дорожек поверх выходного потока cpal.
//! Дорожка вставляется в очередь, когда накопится стартовый буфер, поэтому
//! первая фраза начинается без провалов; `stop_all` мгновенно гасит всё.

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
};

use super::resample::Resampler;
use crate::util::unlock;

/// Стартовый буфер: столько аудио должно накопиться до включения дорожки.
const PREBUFFER_SECONDS: f64 = 0.25;

struct Track {
    id: u64,
    /// Место в заданной последовательности фраз; `None` — обычная очередь.
    sequence: Option<u64>,
    samples: Vec<f32>,
    played: usize,
    finished: bool,
    /// Звонок таймера: его можно убрать, не трогая речь.
    alarm: bool,
}

struct Shared {
    queue: Mutex<VecDeque<Track>>,
    volume: AtomicU32,
    /// Частота устройства вывода; меняется при смене устройства.
    rate: AtomicU32,
    next_id: AtomicU64,
    generation: AtomicU64,
}

fn write_output<T>(data: &mut [T], channels: usize, shared: &Shared)
where
    T: Sample + SizedSample,
    T: FromSample<f32>,
{
    let frames = data.len() / channels;
    let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed));
    let mut queue = shared
        .queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut filled = 0;
    while filled < frames {
        let Some(track) = queue.front_mut() else {
            break;
        };
        let available = track.samples.len() - track.played;
        if available == 0 {
            if track.finished {
                queue.pop_front();
                continue;
            }
            // Ждём продолжения потока.
            break;
        }
        let count = available.min(frames - filled);
        for (offset, sample) in track.samples[track.played..track.played + count]
            .iter()
            .enumerate()
        {
            let value = *sample * volume;
            for cell in &mut data[(filled + offset) * channels..(filled + offset + 1) * channels] {
                *cell = T::from_sample(value);
            }
        }
        track.played += count;
        filled += count;
    }
    for cell in &mut data[filled * channels..] {
        *cell = T::from_sample(0.0);
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: Sample + SizedSample,
    T: FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let worker = Arc::clone(&shared);
    device.build_output_stream(
        config,
        move |data: &mut [T], _| write_output(data, channels, &worker),
        |error| log::warn!("ошибка потока воспроизведения: {error}"),
        None,
    )
}

/// Запускает поток на устройстве и возвращает его вместе с частотой и форматом.
fn start_stream(
    device: &cpal::Device,
    shared: &Arc<Shared>,
) -> Result<(cpal::Stream, u32, SampleFormat), String> {
    let name = device.to_string();
    let supported = device
        .default_output_config()
        .map_err(|error| format!("Не удалось открыть устройство вывода «{name}»: {error}"))?;
    let format = supported.sample_format();
    let config = supported.config();
    let stream = match format {
        SampleFormat::F32 => build_stream::<f32>(device, config, Arc::clone(shared)),
        SampleFormat::I16 => build_stream::<i16>(device, config, Arc::clone(shared)),
        SampleFormat::I32 => build_stream::<i32>(device, config, Arc::clone(shared)),
        other => {
            return Err(format!(
                "Устройство вывода «{name}» работает в неподдерживаемом формате: {other:?}."
            ))
        }
    }
    .map_err(|error| format!("Не удалось запустить устройство вывода «{name}»: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("Не удалось запустить воспроизведение: {error}"))?;
    Ok((stream, config.sample_rate, format))
}

pub struct Playback {
    shared: Arc<Shared>,
    /// `None`, если устройство не открыто: приложение продолжает работать молча.
    stream: Mutex<Option<cpal::Stream>>,
    device_name: Mutex<String>,
}

/// Новая дорожка встаёт по номеру фразы, а не по времени прихода аудио.
fn insert_track(queue: &mut VecDeque<Track>, track: Track) {
    match track.sequence {
        Some(sequence) => {
            let position = queue
                .iter()
                .position(|queued| queued.sequence.is_some_and(|other| other > sequence))
                .unwrap_or(queue.len());
            queue.insert(position, track);
        }
        None => queue.push_back(track),
    }
}

impl Playback {
    pub fn open(device: Option<cpal::Device>) -> Playback {
        let playback = Playback {
            shared: Arc::new(Shared {
                queue: Mutex::new(VecDeque::new()),
                volume: AtomicU32::new(1.0_f32.to_bits()),
                rate: AtomicU32::new(48_000),
                next_id: AtomicU64::new(1),
                generation: AtomicU64::new(0),
            }),
            stream: Mutex::new(None),
            device_name: Mutex::new("Нет устройства вывода".to_string()),
        };
        if let Err(error) = playback.open_device(device) {
            log::warn!("{error}");
        }
        playback
    }

    /// Открывает устройство вывода (`None` — устройство по умолчанию).
    /// Если новое устройство не открывается, прежнее продолжает работать.
    pub fn open_device(&self, device: Option<cpal::Device>) -> Result<(), String> {
        let device = device.or_else(|| cpal::default_host().default_output_device());
        let Some(device) = device else {
            self.stop_all();
            *unlock(&self.stream) = None;
            *unlock(&self.device_name) = "Нет устройства вывода".to_string();
            return Ok(());
        };
        let name = device.to_string();
        let (stream, rate, format) = start_stream(&device, &self.shared)?;
        // Новое устройство готово — только теперь глушим старое.
        self.stop_all();
        self.shared.rate.store(rate, Ordering::Release);
        *unlock(&self.stream) = Some(stream);
        *unlock(&self.device_name) = name.clone();
        log::info!("вывод звука: «{name}», {rate} Гц, {format}");
        Ok(())
    }
    pub fn is_available(&self) -> bool {
        unlock(&self.stream).is_some()
    }

    pub fn device_name(&self) -> String {
        unlock(&self.device_name).clone()
    }

    pub fn sample_rate(&self) -> u32 {
        self.shared.rate.load(Ordering::Acquire)
    }

    /// Создаёт дорожку для аудио с частотой `source_rate`.
    pub fn new_track(&self, source_rate: u32) -> TrackHandle {
        self.track(Some(source_rate), None, false)
    }

    /// Занимает место фразы в очереди до прихода её аудио. Пустая незакрытая
    /// дорожка держит очередь, поэтому следующая фраза не зазвучит раньше.
    pub fn reserve_ordered(&self, sequence: u64) -> TrackHandle {
        let mut handle = self.track(None, Some(sequence), false);
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if handle.generation == self.shared.generation.load(Ordering::Acquire) {
            insert_track(
                &mut queue,
                Track {
                    id: handle.id,
                    sequence: Some(sequence),
                    samples: Vec::new(),
                    played: 0,
                    finished: false,
                    alarm: false,
                },
            );
            handle.queued = true;
        }
        handle
    }

    fn track(&self, source_rate: Option<u32>, sequence: Option<u64>, alarm: bool) -> TrackHandle {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        TrackHandle {
            shared: Arc::clone(&self.shared),
            id,
            sequence,
            alarm,
            generation: self.shared.generation.load(Ordering::Acquire),
            resampler: source_rate.map(|rate| Resampler::new(rate, self.sample_rate(), 1)),
            buffered: Vec::new(),
            queued: false,
        }
    }

    /// Немедленно останавливает всё, что звучит и накоплено.
    pub fn stop_all(&self) {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.shared.generation.fetch_add(1, Ordering::Release);
    }

    /// Убирает только звонки таймера, не прерывая речь.
    pub fn stop_alarms(&self) {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|track| !track.alarm);
    }

    /// Короткий трёхнотный сигнал таймера. Не трогает очередь речи:
    /// звенит после текущей фразы, если ассистент в этот момент говорит.
    pub fn play_chime(&self) {
        let rate = self.sample_rate();
        if rate == 0 {
            return;
        }
        let notes = [(880.0_f32, 0.0_f32), (1108.73, 0.16), (1318.51, 0.32)];
        let duration = 1.15_f32;
        let count = (rate as f32 * duration) as usize;
        let mut samples = Vec::with_capacity(count);
        for index in 0..count {
            let time = index as f32 / rate as f32;
            let mut value = 0.0_f32;
            for (frequency, start) in notes {
                let local = time - start;
                if local < 0.0 {
                    continue;
                }
                let envelope = (-local * 6.5).exp();
                value += (std::f32::consts::TAU * frequency * local).sin() * envelope;
            }
            samples.push(value * 0.22);
        }
        let mut track = self.track(Some(rate), None, true);
        track.push(&samples);
        track.finish();
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Звучит ли речь или зарезервированные фразы. Бесконечный звонок таймера
    /// сюда не входит: иначе конвейер озвучивания никогда не завершится.
    pub fn is_playing(&self) -> bool {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|track| !track.alarm && (track.played < track.samples.len() || !track.finished))
    }
}

/// Дорожка одного фрагмента речи. Аудио можно подавать по мере синтеза.
pub struct TrackHandle {
    shared: Arc<Shared>,
    id: u64,
    sequence: Option<u64>,
    alarm: bool,
    generation: u64,
    /// Появляется, когда известна частота источника: у зарезервированной
    /// дорожки аудио ещё нет.
    resampler: Option<Resampler>,
    /// Аудио в частоте устройства, ещё не вставленное в очередь.
    buffered: Vec<f32>,
    queued: bool,
}

impl TrackHandle {
    fn rate(&self) -> u32 {
        self.shared.rate.load(Ordering::Acquire)
    }

    fn enqueue(&mut self, samples: Vec<f32>, finished: bool) {
        let mut queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // После stop_all отменённые дорожки в очередь не возвращаем.
        if self.generation != self.shared.generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(track) = queue.iter_mut().find(|track| track.id == self.id) {
            track.samples.extend_from_slice(&samples);
            track.finished = finished;
        } else {
            let track = Track {
                id: self.id,
                sequence: self.sequence,
                samples,
                played: 0,
                finished,
                alarm: self.alarm,
            };
            insert_track(&mut queue, track);
            self.queued = true;
        }
    }

    /// Подает моно-отсчёты в частоте источника, заданной при создании дорожки.
    pub fn push(&mut self, samples: &[f32]) {
        let Some(resampler) = self.resampler.as_mut() else {
            return;
        };
        resampler.process_into(samples, &mut self.buffered);
        self.preflush();
    }

    /// Подаёт аудио, частота которого стала известна только сейчас
    /// (поток Fish Audio отдаёт её в заголовке WAV).
    pub fn push_at(&mut self, source_rate: u32, samples: &[f32]) {
        let rate = self.rate();
        let resampler = self
            .resampler
            .get_or_insert_with(|| Resampler::new(source_rate, rate, 1));
        resampler.process_into(samples, &mut self.buffered);
        self.preflush();
    }

    fn preflush(&mut self) {
        let threshold = (self.rate() as f64 * PREBUFFER_SECONDS) as usize;
        if self.buffered.len() >= threshold {
            let ready = std::mem::take(&mut self.buffered);
            self.enqueue(ready, false);
        }
    }

    /// Помечает дорожку как полную и запускает то, что накопилось.
    pub fn finish(&mut self) {
        let tail = self
            .resampler
            .as_mut()
            .map(Resampler::flush)
            .unwrap_or_default();
        if self.queued {
            let pending = std::mem::take(&mut self.buffered);
            if !pending.is_empty() || !tail.is_empty() {
                self.enqueue([pending, tail].concat(), true);
            } else {
                self.enqueue(Vec::new(), true);
            }
        } else {
            self.buffered.extend(tail);
            let ready = std::mem::take(&mut self.buffered);
            self.enqueue(ready, true);
        }
    }

    /// Секунды аудио этой дорожки, уже прозвучавшие.
    pub fn played_seconds(&self) -> f64 {
        let queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue
            .iter()
            .find(|track| track.id == self.id)
            .map(|track| track.played as f64 / self.rate() as f64)
            .unwrap_or(0.0)
    }

    /// Дорожка ещё не прозвучала до конца и не была остановлена.
    pub fn is_pending(&self) -> bool {
        if self.generation != self.shared.generation.load(Ordering::Acquire) {
            return false;
        }
        let queue = self
            .shared
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.queued && queue.iter().any(|track| track.id == self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u64, sequence: Option<u64>) -> Track {
        Track {
            id,
            sequence,
            samples: Vec::new(),
            played: 0,
            finished: false,
            alarm: false,
        }
    }

    #[test]
    fn ordered_tracks_keep_phrase_order_whatever_arrives_first() {
        let mut queue = VecDeque::new();
        // Вторая фраза пришла раньше первой — она всё равно встаёт второй.
        insert_track(&mut queue, track(2, Some(1)));
        insert_track(&mut queue, track(1, Some(0)));
        insert_track(&mut queue, track(3, Some(2)));
        let ids: Vec<u64> = queue.iter().map(|track| track.id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn unordered_tracks_append_to_the_end() {
        let mut queue = VecDeque::new();
        insert_track(&mut queue, track(1, None));
        insert_track(&mut queue, track(2, None));
        let ids: Vec<u64> = queue.iter().map(|track| track.id).collect();
        assert_eq!(ids, vec![1, 2]);
    }
}
