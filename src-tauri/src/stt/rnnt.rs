//! GigaAM RNN-T (офлайн): лог-мел из `mel.npz` → энкодер → `advance`-граф с
//! жадным декодированием → SentencePiece. Подходит и для GigaAM-v4 (ru/en),
//! и для GigaAM Multilingual-v2 (21 язык, с указанием языка).

use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

use ort::{
    session::Session,
    value::{DynValue, Tensor},
};
use realfft::RealFftPlanner;

use super::{
    npz::{read_npz, NpyArray},
    piece::SentencePiece,
};
use crate::util::unlock;

const HEAD_ORDER: [&str; 2] = ["e2e", "raw"];
const MIN_SAMPLES: usize = 320;
const MAX_SAMPLES: usize = 30 * 16_000;

#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RnntResult {
    /// Текст с пунктуацией и регистром.
    pub e2e: String,
    /// Сырой текст без форматирования.
    pub raw: String,
}

/// Параметры препроцессора NeMo, нужные для воспроизведения признаков.
#[derive(Clone, Debug)]
pub struct Preprocessor {
    pub sample_rate: u32,
    pub features: usize,
    pub win_length: usize,
    pub hop_length: usize,
}

impl Default for Preprocessor {
    fn default() -> Self {
        Preprocessor {
            sample_rate: 16_000,
            features: 64,
            win_length: 320,
            hop_length: 160,
        }
    }
}

/// Лог-мел-признаки: кадры по 320 отсчётов с шагом 160, БПФ, банк фильтров, логарифм.
pub struct MelExtractor {
    window: Vec<f32>,
    filterbank: Vec<f32>,
    freq_bins: usize,
    mel_bins: usize,
    hop: usize,
    fft: Arc<dyn realfft::RealToComplex<f32>>,
}

impl MelExtractor {
    pub fn new(
        window: NpyArray,
        filterbank: NpyArray,
        preprocessor: &Preprocessor,
    ) -> Result<Self, String> {
        let win_length = preprocessor.win_length;
        if window.data.len() != win_length {
            return Err(format!(
                "mel.npz: окно из {} отсчётов, ожидалось {win_length}.",
                window.data.len()
            ));
        }
        let freq_bins = win_length / 2 + 1;
        if filterbank.shape.len() != 2
            || filterbank.shape[0] != freq_bins
            || filterbank.shape[1] != preprocessor.features
        {
            return Err(format!(
                "mel.npz: банк фильтров {:?}, ожидалось [{freq_bins}, {}].",
                filterbank.shape, preprocessor.features
            ));
        }
        Ok(MelExtractor {
            filterbank: filterbank.data,
            freq_bins,
            mel_bins: preprocessor.features,
            hop: preprocessor.hop_length,
            window: window.data,
            fft: RealFftPlanner::new().plan_fft_forward(win_length),
        })
    }

    /// Возвращает признаки в раскладке `[mel, время]` и число кадров.
    pub fn compute(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        let win = self.window.len();
        if samples.len() < win {
            return (Vec::new(), 0);
        }
        let frames = (samples.len() - win) / self.hop + 1;
        let mut input = self.fft.make_input_vec();
        let mut spectrum = self.fft.make_output_vec();
        let mut power = vec![0.0_f32; frames * self.freq_bins];
        for (t, row) in power.chunks_exact_mut(self.freq_bins).enumerate() {
            let start = t * self.hop;
            for k in 0..win {
                input[k] = samples[start + k] * self.window[k];
            }
            if self.fft.process(&mut input, &mut spectrum).is_err() {
                return (Vec::new(), 0);
            }
            for (bin, value) in spectrum.iter().enumerate() {
                row[bin] = value.re * value.re + value.im * value.im;
            }
        }
        // Банк фильтров хранится как [частотный бин, полоса]: энергия полосы — сумма по бинам.
        let mut mel = vec![0.0_f32; self.mel_bins * frames];
        for (t, row) in power.chunks_exact(self.freq_bins).enumerate() {
            for band in 0..self.mel_bins {
                let energy: f32 = row
                    .iter()
                    .enumerate()
                    .map(|(bin, value)| value * self.filterbank[bin * self.mel_bins + band])
                    .sum();
                mel[band * frames + t] = energy.clamp(1e-9, 1e9).ln();
            }
        }
        (mel, frames)
    }
}

fn int64s(value: &DynValue) -> ort::Result<Vec<i64>> {
    match value.try_extract_tensor::<i64>() {
        Ok((_, data)) => Ok(data.to_vec()),
        Err(_) => Ok(value
            .try_extract_tensor::<i32>()?
            .1
            .iter()
            .map(|value| i64::from(*value))
            .collect()),
    }
}

fn input_names(session: &Session) -> Vec<String> {
    session
        .inputs()
        .iter()
        .map(|input| input.name().to_string())
        .collect()
}

fn clip(samples: &[f32]) -> &[f32] {
    if samples.len() > MAX_SAMPLES {
        &samples[samples.len() - MAX_SAMPLES..]
    } else {
        samples
    }
}

pub struct RnntEngine {
    encoder: Mutex<Session>,
    advance: Mutex<Session>,
    mel: MelExtractor,
    tokenizers: Vec<SentencePiece>,
    /// Коды языков; пусто, если модель не принимает указание языка.
    languages: Vec<String>,
    num_slots: usize,
}

impl RnntEngine {
    /// `prefix` — имя пакета, например `v4_rnnt` или `multilingual_v2_rnnt`.
    pub fn load(
        dir: &Path,
        prefix: &str,
        env: &ort::environment::Environment,
        threads: usize,
        language_conditioned: bool,
    ) -> Result<Self, String> {
        let read = |name: String| {
            fs::read(dir.join(&name))
                .map_err(|error| format!("Не удалось прочитать {name}: {error}"))
        };
        let (preprocessor, languages, num_slots) = if language_conditioned {
            let config: serde_json::Value =
                serde_json::from_slice(&read("config.json".to_string())?)
                    .map_err(|error| format!("config.json повреждён: {error}"))?;
            let cfg = config.get("cfg").ok_or("В config.json нет секции cfg.")?;
            let source = cfg
                .get("preprocessor")
                .ok_or("В config.json нет препроцессора.")?;
            let get = |key: &str| source.get(key).and_then(serde_json::Value::as_u64);
            let preprocessor = Preprocessor {
                sample_rate: get("sample_rate").unwrap_or(16_000) as u32,
                features: get("features").unwrap_or(64) as usize,
                win_length: get("win_length").unwrap_or(320) as usize,
                hop_length: get("hop_length").unwrap_or(160) as usize,
            };
            let conditioning = cfg
                .get("language_conditioning")
                .ok_or("В config.json нет language_conditioning.")?;
            let languages: Vec<String> = conditioning
                .get("languages")
                .and_then(serde_json::Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|code| code.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let num_slots = conditioning
                .get("num_slots")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as usize;
            (preprocessor, languages, num_slots)
        } else {
            (Preprocessor::default(), Vec::new(), 0)
        };

        let arrays = read_npz(&read(format!("{prefix}_mel.npz"))?)?;
        let window = arrays
            .get("window")
            .ok_or("В mel.npz нет массива window.")?;
        let filterbank = arrays
            .get("filterbank")
            .ok_or("В mel.npz нет массива filterbank.")?;
        let mel = MelExtractor::new(window.clone(), filterbank.clone(), &preprocessor)?;
        let tokenizers = HEAD_ORDER
            .iter()
            .map(|head| SentencePiece::parse(&read(format!("{prefix}_{head}_tokenizer.model"))?))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RnntEngine {
            encoder: Mutex::new(super::session(
                env,
                &dir.join(format!("{prefix}_encoder.int8.onnx")),
                threads,
            )?),
            advance: Mutex::new(super::session(
                env,
                &dir.join(format!("{prefix}_advance.onnx")),
                threads,
            )?),
            mel,
            tokenizers,
            languages,
            num_slots,
        })
    }

    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    pub fn transcribe(&self, samples: &[f32], language: &str) -> Result<RnntResult, String> {
        let samples = clip(samples);
        if samples.len() < MIN_SAMPLES {
            return Ok(RnntResult::default());
        }
        let (features, frames) = self.mel.compute(samples);
        if frames == 0 {
            return Ok(RnntResult::default());
        }
        let mel_bins = self.mel.mel_bins;
        let tensor = |shape: Vec<i64>, data: Vec<f32>| {
            Tensor::from_array((shape, data))
                .map_err(|error| format!("Не удалось подготовить данные: {error}"))
        };
        let feature_tensor = tensor(vec![1, mel_bins as i64, frames as i64], features)?;
        let sizes = Tensor::from_array(([1i64; 1], vec![frames as i64]))
            .map_err(|error| error.to_string())?;
        let (lengths, projected, projected_shape) = {
            let mut encoder = unlock(&self.encoder);
            let names = input_names(&encoder);
            let outputs = if names.len() >= 3 {
                let vector = self.language_vector(language);
                let language_tensor = tensor(vec![1, vector.len() as i64], vector)?;
                encoder
                    .run(ort::inputs![names[0].as_str() => feature_tensor, names[1].as_str() => sizes, names[2].as_str() => language_tensor])
                    .map_err(|error| format!("Ошибка энкодера GigaAM: {error}"))?
            } else {
                encoder
                    .run(ort::inputs![names[0].as_str() => feature_tensor, names[1].as_str() => sizes])
                    .map_err(|error| format!("Ошибка энкодера GigaAM: {error}"))?
            };
            let lengths = int64s(&outputs[0]).map_err(|error| error.to_string())?;
            let (shape, data) = outputs[1]
                .try_extract_tensor::<f32>()
                .map_err(|error| error.to_string())?;
            (lengths, data.to_vec(), shape.to_vec())
        };
        if lengths.len() != 1 || projected_shape.len() != 4 || projected_shape[1] != 1 {
            return Err(format!(
                "Энкодер GigaAM вернул неожиданную форму {:?} (длины {lengths:?}).",
                projected_shape
            ));
        }
        let expected: i64 = projected_shape.iter().product();
        if expected as usize != projected.len() {
            return Err("Энкодер GigaAM вернул неполные данные.".to_string());
        }
        // `advance` — это весь жадный цикл декодирования: ему уходят выходы обеих
        // голов целиком, `[головы, 1, кадры, 320]`, и длины от энкодера как есть.
        let projected_tensor = tensor(projected_shape, projected)?;
        let lengths_tensor =
            Tensor::from_array((vec![1i64; 1], lengths)).map_err(|error| error.to_string())?;
        let tokens = {
            let mut advance = unlock(&self.advance);
            let names = input_names(&advance);
            let outputs = advance
                .run(ort::inputs![names[0].as_str() => projected_tensor, names[1].as_str() => lengths_tensor])
                .map_err(|error| format!("Ошибка декодера GigaAM: {error}"))?;
            int64s(&outputs[0]).map_err(|error| error.to_string())?
        };
        // tokens: [время, головы, 1] → строки по головам.
        let heads = self.tokenizers.len();
        let steps = tokens.len() / heads.max(1);
        let decode = |head: usize| {
            let ids: Vec<i64> = (0..steps)
                .map(|t| tokens[t * heads + head])
                .filter(|id| *id >= 0)
                .collect();
            self.tokenizers[head].decode(&ids).trim().to_string()
        };
        let mut result = RnntResult::default();
        if heads > 0 {
            result.e2e = decode(0);
        }
        if heads > 1 {
            result.raw = decode(1);
        }
        Ok(result)
    }

    /// Вектор языка: one-hot по слотам модели.
    fn language_vector(&self, language: &str) -> Vec<f32> {
        let slot = self.language_slot(language);
        let mut vector = vec![0.0_f32; self.num_slots.max(slot + 1)];
        vector[slot] = 1.0;
        vector
    }

    /// Индекс слота языка: 0 — авто, дальше в порядке списка языков модели.
    fn language_slot(&self, language: &str) -> usize {
        let code = if language == "kz" { "kk" } else { language };
        if code.is_empty() || code == "auto" {
            return 0;
        }
        self.languages
            .iter()
            .position(|known| known == code)
            .map_or(0, |index| index + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn array(shape: &[usize], data: &[f32]) -> NpyArray {
        NpyArray {
            shape: shape.to_vec(),
            data: data.to_vec(),
        }
    }

    #[test]
    fn mel_extractor_validates_shapes() {
        let window = array(&[320], &vec![1.0; 320]);
        let bank = array(&[161, 64], &vec![0.0; 161 * 64]);
        assert!(MelExtractor::new(
            array(&[160], &vec![1.0; 160]),
            bank.clone(),
            &Preprocessor::default()
        )
        .is_err());
        assert!(MelExtractor::new(
            window.clone(),
            array(&[161, 32], &vec![0.0; 161 * 32]),
            &Preprocessor::default()
        )
        .is_err());
        let mel = MelExtractor::new(window, bank, &Preprocessor::default()).unwrap();
        let (features, frames) = mel.compute(&vec![0.0; 1000]);
        assert_eq!(frames, 5);
        assert_eq!(features.len(), 64 * 5);
        assert_eq!(mel.compute(&vec![0.0; 100]).1, 0);
    }

    #[test]
    fn tone_energy_lands_in_the_right_band() {
        // Шаг спектра 50 Гц: тон 1 кГц попадает в бин 20.
        let mut bank = vec![0.0_f32; 161 * 64];
        for bin in 19..=21 {
            bank[bin * 64 + 7] = 1.0;
        }
        let samples: Vec<f32> = (0..3200)
            .map(|n| (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / 16_000.0).sin() as f32)
            .collect();
        let mel = MelExtractor::new(
            array(&[320], &vec![1.0; 320]),
            array(&[161, 64], &bank),
            &Preprocessor::default(),
        )
        .unwrap();
        let (features, frames) = mel.compute(&samples);
        let band = |index: usize| features[index * frames + 10];
        assert!(band(7) > 0.0, "энергия тона {}", band(7));
        assert!(band(0) < band(7) - 10.0);
        assert!(band(20) < band(7) - 10.0);
    }

    #[test]
    fn longer_audio_yields_one_frame_per_hop() {
        let mel = MelExtractor::new(
            array(&[320], &vec![1.0; 320]),
            array(&[161, 64], &vec![1.0; 161 * 64]),
            &Preprocessor::default(),
        )
        .unwrap();
        assert_eq!(mel.compute(&vec![0.25; 16_000]).1, 99);
        assert_eq!(clip(&vec![0.0; 40_000]).len(), 40_000);
        assert_eq!(clip(&vec![0.0; MAX_SAMPLES + 500]).len(), MAX_SAMPLES);
    }
}
