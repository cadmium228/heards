//! Захват микрофона: любое устройство приводится к моно 48 кГц `f32`.
//! 48 кГц — родная частота RNNoise и хорошее качество для демо; для
//! распознавания и wake word слушатель понижает её до 16 кГц.

use std::sync::Arc;

use cpal::{
    traits::{DeviceTrait, StreamTrait},
    FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
};

use super::{resample::Resampler, ring::SharedRing};

/// Рабочая частота тракта: захват, шумоподавление, демо.
pub const CAPTURE_RATE: u32 = 48_000;
/// Частота, на которой работают GigaAM и openWakeWord.
pub const STT_RATE: u32 = 16_000;
/// Запас буфера: около 20 секунд звука.
pub const RING_SAMPLES: usize = CAPTURE_RATE as usize * 20;

pub struct Mic {
    /// Держится, пока жив `Mic`: с удалением потока захват останавливается.
    #[allow(dead_code)]
    stream: cpal::Stream,
    ring: SharedRing,
    pub device_name: String,
    pub native_rate: u32,
}

fn pick_config(device: &cpal::Device) -> Result<(StreamConfig, SampleFormat, bool), String> {
    // В режиме WASAPI Shared система сама приводит частоту: просим ровно 48 кГц моно.
    let supported = |format: SampleFormat| {
        matches!(
            format,
            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32
        )
    };
    if let Ok(configs) = device.supported_input_configs() {
        // Моно лучше, но стерео 48 кГц тоже подходит: его можно свести в моно
        // без пересэмплирования. Раньше стерео-микрофон получал лишний
        // ресемплер 48→48 и чаще ловил переполнение буфера.
        let candidates: Vec<_> = configs
            .into_iter()
            .filter(|range| {
                (1..=2).contains(&range.channels())
                    && range.min_sample_rate() <= CAPTURE_RATE
                    && range.max_sample_rate() >= CAPTURE_RATE
                    && supported(range.sample_format())
            })
            .collect();
        if let Some(found) = candidates
            .iter()
            .find(|range| range.channels() == 1)
            .or_else(|| candidates.iter().find(|range| range.channels() == 2))
        {
            let found = found.clone().with_sample_rate(CAPTURE_RATE);
            return Ok((found.config(), found.sample_format(), false));
        }
    }
    // Микрофон не отдаёт 48 кГц напрямую — берём родной режим и пересэмплируем.
    let config = device
        .default_input_config()
        .map_err(|error| format!("Не удалось открыть микрофон: {error}"))?;
    let format = config.sample_format();
    if !supported(format) {
        return Err(format!(
            "Микрофон работает в неподдерживаемом формате сэмплов: {format:?}."
        ));
    }
    let resample = config.sample_rate() != CAPTURE_RATE;
    Ok((config.config(), format, resample))
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    resample: bool,
    ring: Arc<SharedRing>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: Sample + SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let native_rate = config.sample_rate;
    let mut resampler = Resampler::new(native_rate, CAPTURE_RATE, 1);
    let mut mono = Vec::with_capacity(4096);
    let mut converted = Vec::with_capacity(4096);
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            mono.clear();
            converted.clear();
            for frame in data.chunks_exact(channels) {
                mono.push(
                    frame
                        .iter()
                        .map(|sample| f32::from_sample(*sample))
                        .sum::<f32>()
                        / channels as f32,
                );
            }
            if resample {
                resampler.process_into(&mono, &mut converted);
            } else {
                std::mem::swap(&mut converted, &mut mono);
            }
            let written = ring.write(&converted);
            if written < converted.len() {
                log::debug!(
                    "буфер микрофона переполнен: потеряно {} отсчётов",
                    converted.len() - written
                );
            }
        },
        |error| log::warn!("ошибка потока микрофона: {error}"),
        None,
    )
}

impl Mic {
    /// Открывает устройство ввода и начинает запись в кольцевой буфер.
    pub fn open(device: cpal::Device) -> Result<Mic, String> {
        let device_name = device.to_string();
        let (config, format, resample) = pick_config(&device)?;
        let native_rate = config.sample_rate;
        let ring = SharedRing::new(RING_SAMPLES);
        let shared = Arc::new(ring.clone());
        let stream = match format {
            SampleFormat::I16 => build_stream::<i16>(&device, config, resample, shared),
            SampleFormat::I32 => build_stream::<i32>(&device, config, resample, shared),
            SampleFormat::F32 => build_stream::<f32>(&device, config, resample, shared),
            other => {
                return Err(format!(
                    "Микрофон работает в неподдерживаемом формате сэмплов: {other:?}."
                ))
            }
        }
        .map_err(|error| format!("Не удалось запустить микрофон «{device_name}»: {error}"))?;
        stream
            .play()
            .map_err(|error| format!("Не удалось запустить захват звука: {error}"))?;
        log::info!(
            "микрофон «{device_name}»: {native_rate} Гц, формат {format:?}, ресемплинг: {resample}"
        );
        Ok(Mic {
            stream,
            ring,
            device_name,
            native_rate,
        })
    }

    pub fn ring(&self) -> &SharedRing {
        &self.ring
    }
}
