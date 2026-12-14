//! Улучшение микрофона: шумоподавление RNNoise и автоматическая громкость.
//! Тракт работает на 48 кГц — родной частоте RNNoise; в 16 кГц его опускает
//! уже слушатель, перед распознаванием и wake word.

use nnnoiseless::DenoiseState;

use super::capture::CAPTURE_RATE;

/// Целевой уровень речи: около −20 dBFS.
const TARGET_RMS: f32 = 0.10;
/// Ниже этого уровня громкость не поднимаем — иначе шум комнаты станет «речью».
const NOISE_FLOOR: f32 = 0.006;
const MAX_GAIN: f32 = 3.0;
const MIN_GAIN: f32 = 0.3;

/// Автоматическая громкость: медленно подтягивает тихую речь и приглушает
/// слишком громкую, не давая перегрузки.
#[derive(Default)]
pub struct AutoGain {
    level: f32,
    gain: f32,
}

impl AutoGain {
    pub fn new() -> Self {
        AutoGain {
            level: 0.0,
            gain: 1.0,
        }
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
        self.gain = 1.0;
    }

    /// Меняет громкость на месте. `samples` — 48 кГц моно.
    pub fn process(&mut self, samples: &mut [f32]) {
        if samples.is_empty() {
            return;
        }
        let rms = (samples.iter().map(|sample| sample * sample).sum::<f32>()
            / samples.len() as f32)
            .sqrt();
        let seconds = samples.len() as f32 / CAPTURE_RATE as f32;
        // Уровень: быстро вверх, медленно вниз.
        let level_tau = if rms > self.level { 0.05 } else { 0.5 };
        self.level += (rms - self.level) * (1.0 - (-seconds / level_tau).exp());
        // В тишине возвращаемся к единичной громкости, чтобы не раскачивать шум.
        let target = if self.level > NOISE_FLOOR {
            (TARGET_RMS / self.level).clamp(MIN_GAIN, MAX_GAIN)
        } else {
            1.0
        };
        let gain_tau = if target < self.gain { 0.15 } else { 0.6 };
        self.gain += (target - self.gain) * (1.0 - (-seconds / gain_tau).exp());
        let gain = self.gain;
        for sample in samples.iter_mut() {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
}

/// Два выхода тракта: `speech` — то, что слышит распознавание и демо (после
/// RNNoise и авто-громкости), `monitor` — исходный звук микрофона для VAD и
/// wake word. Детекторам нельзя отдавать ни поднятый шум, ни артефакты
/// шумоподавления: тогда тишина перестаёт быть тишиной.
#[derive(Default)]
pub struct Enhanced {
    pub speech: Vec<f32>,
    pub monitor: Vec<f32>,
}

/// Общий тракт микрофона: RNNoise и авто-громкость включаются настройками.
pub struct MicEnhancer {
    denoiser: Option<Box<DenoiseState<'static>>>,
    /// Хвост, не составивший целый кадр RNNoise (10 мс при 48 кГц).
    pending: Vec<f32>,
    gain: AutoGain,
    filtering: bool,
}

impl Default for MicEnhancer {
    fn default() -> Self {
        MicEnhancer::new()
    }
}

impl MicEnhancer {
    pub fn new() -> Self {
        MicEnhancer {
            denoiser: None,
            pending: Vec::new(),
            gain: AutoGain::new(),
            filtering: false,
        }
    }

    /// Полный обход обоих фильтров: состояние сбрасывается, чтобы при
    /// следующем включении не доигрывать старый звук.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.denoiser = None;
        self.filtering = false;
        self.gain.reset();
    }

    /// Обрабатывает очередной кусок звука 48 кГц. Длина результата может
    /// отличаться на несколько отсчётов из-за кадров RNNoise.
    pub fn process(&mut self, input: &[f32], noise_suppression: bool, auto_gain: bool) -> Enhanced {
        if input.is_empty() {
            return Enhanced::default();
        }
        if noise_suppression != self.filtering {
            self.filtering = noise_suppression;
            self.pending.clear();
            self.denoiser = noise_suppression.then(DenoiseState::new);
        }
        // VAD и wake word получают ровно то, что пришло с микрофона: без
        // шумоподавления и без авто-громкости.
        let monitor = input.to_vec();
        let mut speech = if noise_suppression {
            self.denoise(input)
        } else {
            input.to_vec()
        };
        if auto_gain {
            self.gain.process(&mut speech);
        } else {
            self.gain.reset();
        }
        Enhanced { speech, monitor }
    }

    fn denoise(&mut self, input: &[f32]) -> Vec<f32> {
        let Some(denoiser) = self.denoiser.as_mut() else {
            return input.to_vec();
        };
        let mut pending = std::mem::take(&mut self.pending);
        pending.extend_from_slice(input);
        let frames = pending.len() / DenoiseState::FRAME_SIZE;
        let mut output = Vec::with_capacity(frames * DenoiseState::FRAME_SIZE);
        let mut frame_in = [0.0_f32; DenoiseState::FRAME_SIZE];
        let mut frame_out = [0.0_f32; DenoiseState::FRAME_SIZE];
        for chunk in pending.chunks_exact(DenoiseState::FRAME_SIZE).take(frames) {
            // RNNoise ждёт значения в диапазоне i16, а не −1…1.
            for (dst, source) in frame_in.iter_mut().zip(chunk) {
                *dst = source * 32_768.0;
            }
            denoiser.process_frame(&mut frame_out, &frame_in);
            output.extend(frame_out.iter().map(|sample| sample / 32_768.0));
        }
        self.pending
            .extend_from_slice(&pending[frames * DenoiseState::FRAME_SIZE..]);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, frequency: f64, amplitude: f32, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|n| {
                (2.0 * std::f64::consts::PI * frequency * n as f64 / rate as f64).sin() as f32
                    * amplitude
            })
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len().max(1) as f32)
            .sqrt()
    }

    #[test]
    fn bypass_is_sampled_exactly() {
        let input = tone(48_000, 220.0, 0.2, 0.5);
        let output = MicEnhancer::new().process(&input, false, false);
        assert_eq!(output.speech, input);
        assert_eq!(output.monitor, input);
    }

    #[test]
    fn denoise_keeps_length_and_range() {
        let input = tone(48_000, 440.0, 0.2, 1.0);
        let mut enhancer = MicEnhancer::new();
        let mut output = Vec::new();
        for piece in input.chunks(480) {
            output.extend(enhancer.process(piece, true, false).speech);
        }
        // Кадры идут подряд, без пропусков: дыр в звуке быть не должно.
        assert_eq!(output.len(), 48_000);
        assert!(output.iter().all(|sample| sample.is_finite()));
        assert!(output.iter().all(|sample| sample.abs() <= 1.0));
    }

    #[test]
    fn auto_gain_leaves_monitor_untouched() {
        let input = tone(48_000, 300.0, 0.02, 1.2);
        let mut enhancer = MicEnhancer::new();
        let mut speech = Vec::new();
        let mut monitor = Vec::new();
        for piece in input.chunks(480) {
            let output = enhancer.process(piece, true, true);
            speech.extend(output.speech);
            monitor.extend(output.monitor);
        }
        // Детектор тишины и wake word слышат ровно то, что пришло с микрофона.
        assert_eq!(monitor, input);
        assert!(rms(&speech) > rms(&input) * 1.5);
    }

    #[test]
    fn auto_gain_raises_quiet_speech() {
        let input = tone(48_000, 300.0, 0.02, 1.2);
        let mut enhancer = MicEnhancer::new();
        let mut output = Vec::new();
        for piece in input.chunks(480) {
            output.extend(enhancer.process(piece, false, true).speech);
        }
        let tail = &output[output.len() / 2..];
        assert!(
            rms(tail) > rms(&input[input.len() / 2..]) * 1.5,
            "вход {} выход {}",
            rms(&input[input.len() / 2..]),
            rms(tail)
        );
    }

    #[test]
    fn auto_gain_tames_loud_input() {
        let input = tone(48_000, 300.0, 0.9, 1.2);
        let mut enhancer = MicEnhancer::new();
        let mut output = Vec::new();
        for piece in input.chunks(480) {
            output.extend(enhancer.process(piece, false, true).speech);
        }
        let tail = &output[output.len() / 2..];
        assert!(tail.iter().all(|sample| sample.abs() <= 1.0));
        assert!(
            rms(tail) < rms(&input[input.len() / 2..]),
            "громкость не снизилась"
        );
    }

    #[test]
    fn silence_does_not_get_amplified() {
        let input = vec![0.0005_f32; 48_000];
        let mut enhancer = MicEnhancer::new();
        let mut output = Vec::new();
        for piece in input.chunks(480) {
            output.extend(enhancer.process(piece, false, true).speech);
        }
        let peak = output
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak < 0.002, "шум поднялся до {peak}");
    }
}
