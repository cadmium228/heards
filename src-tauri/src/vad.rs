//! Определение речи: Earshot (16 мс кадры) плюс счётчики паузы и недавней речи
//! для границы фразы.

use std::collections::VecDeque;

const FRAME_MS: u32 = 16;
/// Кадр Earshot: 256 отсчётов при 16 кГц.
const FRAME_SAMPLES: usize = 256;
/// Кольцо истории на 1,6 секунды.
const HISTORY: usize = 100;

pub struct VoiceActivity {
    detector: earshot::Detector,
    history: VecDeque<bool>,
    speech_run_ms: u32,
    silence_run_ms: u32,
}

impl Default for VoiceActivity {
    fn default() -> Self {
        VoiceActivity {
            detector: earshot::Detector::default(),
            history: VecDeque::from(vec![false; HISTORY]),
            speech_run_ms: 0,
            silence_run_ms: 0,
        }
    }
}

impl VoiceActivity {
    /// Подаёт кадр ровно из 256 отсчётов (16 мс, 16 кГц) и отвечает, есть ли в нём речь.
    pub fn process(&mut self, frame: &[i16]) -> bool {
        if frame.len() != FRAME_SAMPLES {
            return false;
        }
        let voice = self.detector.predict(frame).is_voice();
        self.history.push_back(voice);
        self.history.pop_front();
        if voice {
            self.speech_run_ms = (self.speech_run_ms + FRAME_MS).min(u32::MAX);
            self.silence_run_ms = 0;
        } else {
            self.silence_run_ms = (self.silence_run_ms + FRAME_MS).min(u32::MAX);
            self.speech_run_ms = 0;
        }
        voice
    }

    pub fn reset(&mut self) {
        self.detector.reset();
        self.history = VecDeque::from(vec![false; HISTORY]);
        self.speech_run_ms = 0;
        self.silence_run_ms = 0;
    }

    /// Сколько подряд длится речь.
    pub fn speech_run_ms(&self) -> u32 {
        self.speech_run_ms
    }

    /// Сколько подряд длится тишина.
    pub fn silence_run_ms(&self) -> u32 {
        self.silence_run_ms
    }

    /// Была ли речь в окне от `ago` до `ago + span` миллисекунд назад.
    pub fn speech_between(&self, ago: u32, span: u32) -> bool {
        let newest = (ago / FRAME_MS) as usize;
        let oldest = ((ago + span) / FRAME_MS) as usize;
        let len = self.history.len();
        let range = newest.min(len)..oldest.min(len);
        self.history
            .iter()
            .rev()
            .skip(range.start)
            .take(range.end - range.start)
            .any(|voice| *voice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frame: usize, frequency: f64) -> Vec<i16> {
        (0..256)
            .map(|n| {
                (0.3 * (2.0 * std::f64::consts::PI * frequency * ((frame * 256 + n) as f64)
                    / 16_000.0)
                    .sin()
                    * 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn silence_keeps_silence_run_growing() {
        let mut vad = VoiceActivity::default();
        let silence = vec![0_i16; 256];
        for _ in 0..10 {
            assert!(!vad.process(&silence));
        }
        assert_eq!(vad.silence_run_ms(), 160);
        assert_eq!(vad.speech_run_ms(), 0);
        assert!(!vad.speech_between(0, 640));
        vad.reset();
        assert_eq!(vad.silence_run_ms(), 0);
    }

    #[test]
    fn wrong_frame_size_is_ignored() {
        let mut vad = VoiceActivity::default();
        assert!(!vad.process(&vec![0; 100]));
        assert_eq!(vad.silence_run_ms(), 0);
    }

    #[test]
    fn speech_history_window_is_bounded() {
        let mut vad = VoiceActivity::default();
        for frame in 0..20 {
            vad.process(&tone(frame, 220.0));
        }
        // Гудок 220 Гц Earshot может счесть и речью, и не речью — проверяем только геометрию окна.
        assert!(!vad.speech_between(0, 0));
        assert!(!vad.speech_between(5000, 300));
    }
}
