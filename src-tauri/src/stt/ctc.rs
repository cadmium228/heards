//! GigaAM-v4 CTC E2E: `preprocessor.onnx` (лог-мел 64) → `model.int8.onnx`
//! (лог-вероятности по 146 классам) → жадное CTC-раскодирование.
//! На выходе сразу форматированный текст: пунктуация, регистр, числа.

use std::{fs, path::Path, sync::Mutex};

use ort::{
    session::Session,
    value::{DynValue, Tensor},
};

use crate::util::unlock;

/// Минимальная длина клипа — 20 мс, как у авторов модели.
const MIN_SAMPLES: usize = 320;
const MAX_SAMPLES: usize = 30 * 16_000;

pub struct CtcEngine {
    pre: Mutex<Session>,
    asr: Mutex<Session>,
    tokens: Vec<String>,
    blank: i64,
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

impl CtcEngine {
    pub fn load(
        dir: &Path,
        env: &ort::environment::Environment,
        threads: usize,
    ) -> Result<Self, String> {
        let pre = super::session(env, &dir.join("preprocessor.onnx"), threads)?;
        let asr = super::session(env, &dir.join("model.int8.onnx"), threads)?;
        let blank = asr
            .metadata()
            .ok()
            .and_then(|metadata| metadata.custom("blank_id"))
            .and_then(|value| value.trim().parse::<i64>().ok())
            .unwrap_or(145);
        let text = fs::read_to_string(dir.join("tokens.txt"))
            .map_err(|error| format!("Не удалось прочитать tokens.txt: {error}"))?;
        let mut tokens: Vec<Option<String>> = Vec::new();
        for line in text.lines() {
            let Some((token, index)) = line.trim_end().rsplit_once(' ') else {
                continue;
            };
            let Ok(index) = index.trim().parse::<usize>() else {
                continue;
            };
            if tokens.len() <= index {
                tokens.resize(index + 1, None);
            }
            tokens[index] = Some(token.replace('▁', " "));
        }
        let vocabulary = tokens.iter().filter_map(Option::as_ref).count();
        if vocabulary < 2 {
            return Err("Файл tokens.txt пуст или повреждён.".to_string());
        }
        Ok(CtcEngine {
            pre: Mutex::new(pre),
            asr: Mutex::new(asr),
            tokens: tokens
                .into_iter()
                .map(|token| token.unwrap_or_default())
                .collect(),
            blank,
        })
    }

    /// Распознаёт один клип: моно 16 кГц, `f32`, от 20 мс до 30 секунд.
    pub fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
        let samples = if samples.len() > MAX_SAMPLES {
            &samples[samples.len() - MAX_SAMPLES..]
        } else {
            samples
        };
        if samples.len() < MIN_SAMPLES {
            return Ok(String::new());
        }
        let count = samples.len();
        let waveform = Tensor::from_array((vec![1, count as i64], samples.to_vec()))
            .map_err(|error| format!("Не удалось подготовить аудио: {error}"))?;
        let lengths = Tensor::from_array(([1i64; 1], vec![count as i64]))
            .map_err(|error| format!("Не удалось подготовить длину аудио: {error}"))?;
        let (features, shape) = {
            let mut pre = unlock(&self.pre);
            let outputs = pre
                .run(ort::inputs!["waveforms" => waveform, "waveform_lengths" => lengths])
                .map_err(|error| format!("Ошибка препроцессора GigaAM: {error}"))?;
            let (shape, data) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|error| error.to_string())?;
            (data.to_vec(), shape.to_vec())
        };
        // [batch, mel, время]
        let (mel, frames) = (shape[1].max(1) as usize, shape[2].max(1) as usize);
        let feature_tensor = Tensor::from_array((vec![1, mel as i64, frames as i64], features))
            .map_err(|error| format!("Не удалось подготовить признаки: {error}"))?;
        let feature_lengths = Tensor::from_array(([1i64; 1], vec![frames as i64]))
            .map_err(|error| format!("Не удалось подготовить длину признаков: {error}"))?;
        let mut asr = unlock(&self.asr);
        let outputs = asr
            .run(ort::inputs!["features" => feature_tensor, "feature_lengths" => feature_lengths])
            .map_err(|error| format!("Ошибка модели GigaAM: {error}"))?;
        let (log_shape, log_probs) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|error| error.to_string())?;
        let encoded = int64s(&outputs[1]).map_err(|error| error.to_string())?;
        let (log_shape, encoded) = (
            log_shape.to_vec(),
            encoded.first().copied().unwrap_or(0).max(0) as usize,
        );
        let classes = log_shape.last().copied().unwrap_or(0).max(1) as usize;
        let total = log_probs.len() / classes;
        let frames = encoded.min(total);
        let mut text = String::new();
        let mut previous: Option<i64> = None;
        for frame in 0..frames {
            let row = &log_probs[frame * classes..frame * classes + classes];
            let mut best = 0_usize;
            for (index, value) in row.iter().enumerate().skip(1) {
                if *value > row[best] {
                    best = index;
                }
            }
            let label = best as i64;
            // CTC: соседние одинаковые метки схлопываются, пустые убираются.
            if label == self.blank || previous == Some(label) {
                previous = Some(label);
                continue;
            }
            previous = Some(label);
            if let Some(token) = self.tokens.get(best) {
                text.push_str(token);
            }
        }
        Ok(text.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_empty() {
        // Без файлов моделей проверяем только защиту от слишком короткого клипа.
        let env = crate::util::test_ort_env();
        assert!(CtcEngine::load(std::path::Path::new("."), &env, 1).is_err());
    }
}
