//! Ресемплинг звука: оконный sinc-фильтр с таблицей фаз.
//! Один и тот же код понижает частоту микрофона до 16 кГц и подгоняет
//! синтезированную речь под частоту динамика.

/// Количество промежуточных фаз между отсчётами.
const PHASES: usize = 256;
/// Половина длины ядра в отсчётах при повышении или сохранении частоты.
const BASE_HALF: usize = 16;

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let pi_x = std::f64::consts::PI * x;
        pi_x.sin() / pi_x
    }
}

fn blackman(index: usize, len: usize) -> f64 {
    if len <= 1 {
        return 1.0;
    }
    let position = index as f64 / (len - 1) as f64;
    0.42 - 0.5 * (2.0 * std::f64::consts::PI * position).cos()
        + 0.08 * (4.0 * std::f64::consts::PI * position).cos()
}

#[derive(Clone)]
pub struct Resampler {
    channels: usize,
    /// Отсчётов входа на один отсчёт выхода.
    step: f64,
    half: usize,
    taps: usize,
    table: Vec<f32>,
    /// История по каналам с нулевой предысторией размером в ядро.
    history: Vec<Vec<f32>>,
    /// Позиция центра следующего выходного отсчёта внутри истории.
    position: f64,
    /// Счётчики кадров входа и выхода — по ним `flush` отрезает лишнюю тишину.
    input_frames: usize,
    output_frames: usize,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Self {
        let input_rate = input_rate.max(1) as f64;
        let output_rate = output_rate.max(1) as f64;
        let step = input_rate / output_rate;
        // При понижении частоты ядро растягивается вместе с периодом среза.
        let half = (BASE_HALF as f64 * step.max(1.0).ceil()) as usize;
        let taps = half * 2;
        let cutoff = (1.0 / step).min(1.0) * 0.92;
        let mut table = vec![0.0_f32; PHASES * taps];
        let mut kernel = vec![0.0_f64; taps];
        for phase in 0..PHASES {
            let frac = phase as f64 / PHASES as f64;
            let mut sum = 0.0;
            for (k, value) in kernel.iter_mut().enumerate() {
                let x = k as f64 - (half as f64 - 1.0) - frac;
                *value = sinc(cutoff * x) * cutoff * blackman(k, taps);
                sum += *value;
            }
            for (k, value) in kernel.iter().enumerate() {
                table[phase * taps + k] = (*value / sum) as f32;
            }
        }
        let channels = channels.max(1);
        Resampler {
            channels,
            step,
            half,
            taps,
            table,
            history: vec![vec![0.0; taps]; channels],
            position: taps as f64,
            input_frames: 0,
            output_frames: 0,
        }
    }

    pub fn reset(&mut self) {
        for channel in &mut self.history {
            channel.clear();
            channel.resize(self.taps, 0.0);
        }
        self.position = self.taps as f64;
        self.input_frames = 0;
        self.output_frames = 0;
    }

    /// Превращает чередующиеся отсчёты входа в выход с новой частотой.
    /// Не выделяет лишнего: результат пишется в `output`.
    pub fn process_into(&mut self, input: &[f32], output: &mut Vec<f32>) {
        let channels = self.channels;
        let frames_in = input.len() / channels;
        if self.step == 1.0 {
            output.extend_from_slice(&input[..frames_in * channels]);
            self.input_frames += frames_in;
            self.output_frames += frames_in;
            return;
        }
        let before = output.len();
        for (index, channel) in self.history.iter_mut().enumerate() {
            channel.extend((0..frames_in).map(|frame| input[frame * channels + index]));
        }
        let len = self.history[0].len();
        let last_base = len as isize - 1 - self.half as isize;
        while (self.position as isize) <= last_base {
            let base = self.position as usize;
            let frac = self.position - base as f64;
            let phase = ((frac * PHASES as f64) as usize).min(PHASES - 1);
            let kernel = &self.table[phase * self.taps..(phase + 1) * self.taps];
            let start = base + 1 - self.half;
            for channel in &self.history {
                let mut sum = 0.0_f32;
                for (k, weight) in kernel.iter().enumerate() {
                    sum += channel[start + k] * weight;
                }
                output.push(sum);
            }
            self.position += self.step;
        }
        self.input_frames += frames_in;
        self.output_frames += (output.len() - before) / channels;
        // Отбрасываем отсчёты, которые больше не понадобятся: впереди нужно
        // держать `half - 1` отсчётов до центра следующего выхода.
        let consumed = (self.position as usize + 1 - self.half).min(len);
        if consumed > 0 {
            for channel in &mut self.history {
                channel.drain(..consumed.min(channel.len()));
            }
            self.position -= consumed as f64;
        }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let mut output = Vec::with_capacity((input.len() as f64 / self.step) as usize + 16);
        self.process_into(input, &mut output);
        output
    }

    /// Выдаёт хвост, «дописав» тишину, и сбрасывает состояние для следующего потока.
    pub fn flush(&mut self) -> Vec<f32> {
        if self.step == 1.0 {
            self.reset();
            return Vec::new();
        }
        let silence = vec![0.0; self.taps * 2 * self.channels];
        // Выход должен содержать ровно input / step кадров настоящего звука.
        let wanted = (self.input_frames as f64 / self.step).round() as usize;
        let mut tail = self.process(&silence);
        let extra = self.output_frames.saturating_sub(wanted);
        tail.truncate(tail.len().saturating_sub(extra * self.channels));
        self.reset();
        tail
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, frequency: f64, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|n| (2.0 * std::f64::consts::PI * frequency * n as f64 / rate as f64).sin() as f32)
            .collect()
    }

    /// Прогоняет сигнал целиком, с достраиванием хвоста.
    fn run(input_rate: u32, output_rate: u32, input: &[f32]) -> Vec<f32> {
        let mut resampler = Resampler::new(input_rate, output_rate, 1);
        let mut output = resampler.process(input);
        output.extend(resampler.flush());
        output
    }

    /// Наибольшее отклонение от эталонной синусоиды (без краевых эффектов).
    fn error_vs_ideal(output: &[f32], rate: u32, frequency: f64) -> f32 {
        output
            .iter()
            .enumerate()
            .skip(64)
            .take(output.len().saturating_sub(128))
            .map(|(n, sample)| {
                (sample
                    - (2.0 * std::f64::consts::PI * frequency * n as f64 / rate as f64).sin()
                        as f32)
                    .abs()
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn downsamples_a_tone_cleanly() {
        let output = run(48_000, 16_000, &sine(48_000, 1000.0, 0.5));
        assert_eq!(output.len(), 8000, "длина {}", output.len());
        assert!(
            error_vs_ideal(&output, 16_000, 1000.0) < 0.01,
            "ошибка {}",
            error_vs_ideal(&output, 16_000, 1000.0)
        );
    }

    #[test]
    fn upsamples_a_tone_cleanly() {
        let output = run(16_000, 48_000, &sine(16_000, 1000.0, 0.25));
        assert_eq!(output.len(), 12000, "длина {}", output.len());
        assert!(error_vs_ideal(&output, 48_000, 1000.0) < 0.01);
    }

    #[test]
    fn suppresses_frequencies_above_new_nyquist() {
        // Тон выше частоты Найквиста выхода (8 кГц) не должен пролезть в результат.
        let output = run(48_000, 16_000, &sine(48_000, 12_000.0, 0.5));
        // Края не считаем: на обрыве сигнала фильтр даёт короткий переходный процесс.
        let steady = output
            .iter()
            .skip(128)
            .take(output.len().saturating_sub(256));
        let peak = steady.fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak < 0.02, "остаток алиасинга {peak}");
    }

    #[test]
    fn fractional_ratio_keeps_tone_and_length() {
        let output = run(44_100, 48_000, &sine(44_100, 440.0, 0.5));
        assert_eq!(output.len(), 24000, "длина {}", output.len());
        assert!(error_vs_ideal(&output, 48_000, 440.0) < 0.01);
    }

    #[test]
    fn chunked_input_matches_single_pass() {
        let input = sine(48_000, 250.0, 0.3);
        let mut whole = Resampler::new(48_000, 16_000, 1);
        let reference = whole.process(&input);
        let mut chunked = Resampler::new(48_000, 16_000, 1);
        let mut actual = Vec::new();
        for piece in input.chunks(137) {
            chunked.process_into(piece, &mut actual);
        }
        let common = reference.len().min(actual.len());
        for n in 0..common {
            assert!(
                (reference[n] - actual[n]).abs() < 1e-5,
                "расхождение в отсчёте {n}"
            );
        }
    }

    #[test]
    fn stereo_is_resampled_per_channel() {
        let mut resampler = Resampler::new(48_000, 16_000, 2);
        let left = sine(48_000, 500.0, 0.1);
        let mut interleaved = Vec::new();
        for sample in &left {
            interleaved.extend_from_slice(&[*sample, -*sample]);
        }
        let output = resampler.process(&interleaved);
        assert_eq!(output.len() % 2, 0);
        for frame in output.chunks_exact(2) {
            assert!((frame[0] + frame[1]).abs() < 1e-4);
        }
    }
}
