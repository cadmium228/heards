//! Клонирование голоса: `POST /model` с аудиофайлами (multipart).

use reqwest::multipart::{Form, Part};

use super::{voices::voice_from_json, FishClient, Voice, MAX_JSON_BYTES};

pub const MAX_CLONE_SAMPLES: usize = 20;
pub const MAX_CLONE_SAMPLE_BYTES: usize = 25 << 20;
pub const MAX_CLONE_TOTAL_BYTES: usize = 80 << 20;
const MAX_CLONE_TITLE_CHARS: usize = 80;
const MAX_CLONE_DESCRIPTION_CHARS: usize = 500;

pub struct CloneSample {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

pub struct CloneRequest {
    pub title: String,
    pub description: String,
    pub samples: Vec<CloneSample>,
    pub enhance_audio_quality: bool,
    pub generate_sample: bool,
}

/// MIME-тип по расширению файла.
pub fn audio_content_type(extension: &str) -> Option<&'static str> {
    match extension.to_ascii_lowercase().as_str() {
        "wav" => Some("audio/wav"),
        "mp3" => Some("audio/mpeg"),
        "m4a" => Some("audio/mp4"),
        "opus" => Some("audio/ogg"),
        _ => None,
    }
}

impl FishClient {
    /// Создаёт приватный клон голоса (`train_mode=fast`, `visibility=private`).
    /// Расходует кредиты Fish Audio.
    pub async fn clone_voice(&self, request: &CloneRequest) -> Result<Voice, String> {
        let title = request.title.trim();
        if title.is_empty() || title.chars().count() > MAX_CLONE_TITLE_CHARS {
            return Err(format!(
                "Название голоса должно быть от 1 до {MAX_CLONE_TITLE_CHARS} символов."
            ));
        }
        if request.description.chars().count() > MAX_CLONE_DESCRIPTION_CHARS {
            return Err(format!(
                "Описание не должно превышать {MAX_CLONE_DESCRIPTION_CHARS} символов."
            ));
        }
        if request.samples.is_empty() || request.samples.len() > MAX_CLONE_SAMPLES {
            return Err(format!("Выберите от 1 до {MAX_CLONE_SAMPLES} аудиофайлов."));
        }
        let mut total = 0_usize;
        for sample in &request.samples {
            if sample.data.is_empty() {
                return Err(format!("Файл «{}» пуст.", sample.name));
            }
            if sample.data.len() > MAX_CLONE_SAMPLE_BYTES {
                return Err(format!("Файл «{}» больше 25 МиБ.", sample.name));
            }
            total += sample.data.len();
        }
        if total > MAX_CLONE_TOTAL_BYTES {
            return Err("Суммарный размер аудио больше 80 МиБ.".to_string());
        }

        let mut form = Form::new()
            .text("type", "tts")
            .text("title", title.to_string())
            .text("train_mode", "fast")
            .text("visibility", "private")
            .text(
                "enhance_audio_quality",
                request.enhance_audio_quality.to_string(),
            )
            .text("generate_sample", request.generate_sample.to_string());
        if !request.description.trim().is_empty() {
            form = form.text("description", request.description.trim().to_string());
        }
        for sample in &request.samples {
            let part = Part::bytes(sample.data.clone())
                .file_name(sample.name.clone())
                .mime_str(&sample.content_type)
                .map_err(|error| error.to_string())?;
            form = form.part("voices", part);
        }

        let response = self
            .request(reqwest::Method::POST, "/model")
            .multipart(form)
            .send()
            .await
            .map_err(|error| format!("Не удалось отправить аудио в Fish Audio: {error}"))?;
        let response = self.check(response).await?;
        let body = crate::downloader::read_limited(response, MAX_JSON_BYTES)
            .await
            .map_err(|error| self.redact(&error))?;
        let value = serde_json::from_slice(&body).map_err(|error| {
            format!("Fish Audio прислал созданный голос не в формате JSON: {error}")
        })?;
        voice_from_json(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types_follow_extensions() {
        assert_eq!(audio_content_type("wav"), Some("audio/wav"));
        assert_eq!(audio_content_type("M4A"), Some("audio/mp4"));
        assert_eq!(audio_content_type("txt"), None);
    }

    #[tokio::test]
    async fn rejects_oversized_batches() {
        let client = FishClient::new("", "");
        let request = CloneRequest {
            title: "Мой голос".into(),
            description: String::new(),
            samples: (0..21)
                .map(|_| CloneSample {
                    name: "a.wav".into(),
                    content_type: "audio/wav".into(),
                    data: vec![0; 10],
                })
                .collect(),
            enhance_audio_quality: true,
            generate_sample: false,
        };
        assert!(client
            .clone_voice(&request)
            .await
            .unwrap_err()
            .contains("от 1 до 20"));
    }
}
