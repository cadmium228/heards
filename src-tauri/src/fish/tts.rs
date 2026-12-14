//! Синтез речи: поток SSE с таймингами слов (`/v1/tts/stream/with-timestamp`)
//! и разовый запрос `/v1/tts`.

use std::collections::BTreeMap;

use base64::Engine;
use futures_util::StreamExt;
use serde::Serialize;

use super::{error_detail, format_info, FishClient, MAX_AUDIO_BYTES};
use crate::net::SseDecoder;

#[derive(Clone, Debug)]
pub struct SynthesizeRequest {
    pub text: String,
    /// Режиссёрское указание; Fish Audio принимает его в квадратных скобках перед текстом.
    pub instructions: String,
    pub model: String,
    pub voice_id: String,
    /// `wav`, `pcm`, `mp3` или `opus`.
    pub format: String,
    /// `low`, `balanced` или `normal`.
    pub latency: String,
    pub temperature: f32,
    pub top_p: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordTiming {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Synthesis {
    pub timings: Vec<WordTiming>,
    pub duration: Option<f64>,
    pub bytes: usize,
}

/// Слушатели потока: аудио приходит кусками по мере синтеза.
pub struct StreamCallbacks<'a> {
    pub audio: &'a (dyn Fn(&[u8]) + Send + Sync),
    /// Тайминги слов с абсолютным смещением и номером чанка: поздний снимок
    /// того же чанка заменяет ранний, а не добавляется повторно.
    pub timings: &'a (dyn Fn(i64, &[WordTiming]) + Send + Sync),
}

#[derive(Default, serde::Deserialize)]
struct TimestampAlignment {
    #[serde(default)]
    segments: Vec<RawTiming>,
    #[serde(default)]
    audio_duration: f64,
}

#[derive(Default, serde::Deserialize)]
struct RawTiming {
    #[serde(default)]
    text: String,
    #[serde(default)]
    start: f64,
    #[serde(default)]
    end: f64,
}

#[derive(Default, serde::Deserialize)]
struct TimestampEvent {
    #[serde(default)]
    audio_base64: String,
    #[serde(default)]
    chunk_seq: i64,
    #[serde(default)]
    chunk_audio_offset_sec: f64,
    #[serde(default)]
    alignment: Option<TimestampAlignment>,
}

impl SynthesizeRequest {
    fn validate(&self) -> Result<(), String> {
        if self.text.trim().is_empty() {
            return Err("Нет текста для озвучивания.".to_string());
        }
        if self.model.trim().is_empty() {
            return Err("Не выбрана модель Fish Audio.".to_string());
        }
        if format_info(&self.format).is_none() {
            return Err(format!(
                "Fish Audio не поддерживает формат «{}».",
                self.format
            ));
        }
        Ok(())
    }

    fn body(&self) -> serde_json::Value {
        let mut text = self.text.clone();
        let instructions = self.instructions.trim();
        if !instructions.is_empty() {
            text = format!("[{instructions}]\n{text}");
        }
        serde_json::json!({
            "text": text,
            "reference_id": self.voice_id.trim(),
            "format": self.format,
            "latency": self.latency,
            "temperature": crate::llm::number(self.temperature),
            "top_p": crate::llm::number(self.top_p),
        })
    }
}

fn decode_audio(event: &TimestampEvent) -> Result<Vec<u8>, String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(event.audio_base64.trim())
        .map_err(|error| format!("Не удалось декодировать аудио из потока Fish Audio: {error}"))?;
    Ok(decoded)
}

/// Разбирает события потока: собирает аудио и последние снимки таймингов по каждому чанку.
fn handle_event(
    data: &str,
    bytes: &mut usize,
    snapshots: &mut BTreeMap<i64, (f64, Vec<WordTiming>)>,
    callbacks: &StreamCallbacks<'_>,
) -> Result<(), String> {
    let event: TimestampEvent = serde_json::from_str(data).map_err(|error| {
        format!("Fish Audio прислал в потоке событие не в формате JSON: {error}")
    })?;
    let audio = decode_audio(&event)?;
    *bytes += audio.len();
    if *bytes > MAX_AUDIO_BYTES {
        return Err("Аудио превысило лимит в 64 МиБ.".to_string());
    }
    if !audio.is_empty() {
        (callbacks.audio)(&audio);
    }
    if let Some(alignment) = event.alignment {
        let offset = event.chunk_audio_offset_sec;
        let timings: Vec<WordTiming> = alignment
            .segments
            .into_iter()
            .map(|segment| WordTiming {
                text: segment.text,
                start: segment.start + offset,
                end: segment.end + offset,
            })
            .collect();
        let duration = offset + alignment.audio_duration;
        (callbacks.timings)(event.chunk_seq, &timings);
        snapshots.insert(event.chunk_seq, (duration, timings));
    }
    Ok(())
}

impl FishClient {
    /// Синтезирует речь потоком. Аудио отдаётся в `callbacks.audio` по мере готовности,
    /// тайминги слов — в `callbacks.timings`.
    pub async fn synthesize_stream(
        &self,
        request: &SynthesizeRequest,
        callbacks: StreamCallbacks<'_>,
    ) -> Result<Synthesis, String> {
        request.validate()?;
        let response = self
            .request(reqwest::Method::POST, "/v1/tts/stream/with-timestamp")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .header("model", request.model.trim())
            .json(&request.body())
            .send()
            .await
            .map_err(|error| format!("Не удалось подключиться к Fish Audio: {error}"))?;
        let response = self.check(response).await?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !content_type.is_empty() && !content_type.contains("text/event-stream") {
            return Err("Fish Audio вернул не поток событий. Возможно, у выбранной модели нет поддержки таймингов — попробуйте другую модель.".to_string());
        }

        let mut decoder = SseDecoder::new();
        let mut bytes = 0_usize;
        let mut snapshots: BTreeMap<i64, (f64, Vec<WordTiming>)> = BTreeMap::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| format!("Поток Fish Audio прервался: {error}"))?;
            for event in decoder.push(&chunk) {
                if event.event == "error" {
                    let detail = error_detail(event.data.as_bytes());
                    return Err(if detail.is_empty() {
                        "Fish Audio прислал ошибку в потоке.".to_string()
                    } else {
                        self.redact(&format!("Fish Audio прислал ошибку в потоке: {detail}"))
                    });
                }
                if !event.event.is_empty() && event.event != "message" {
                    continue;
                }
                handle_event(&event.data, &mut bytes, &mut snapshots, &callbacks)?;
            }
        }
        for event in decoder.finish() {
            handle_event(&event.data, &mut bytes, &mut snapshots, &callbacks)?;
        }

        let duration = snapshots
            .values()
            .next_back()
            .map(|(duration, _)| *duration)
            .filter(|duration| *duration > 0.0);
        let timings: Vec<WordTiming> = snapshots
            .into_values()
            .flat_map(|(_, timings)| timings)
            .collect();
        Ok(Synthesis {
            timings,
            duration,
            bytes,
        })
    }

    /// Разовый синтез: возвращает аудио целиком.
    pub async fn synthesize(
        &self,
        request: &SynthesizeRequest,
    ) -> Result<(Vec<u8>, &'static str, &'static str), String> {
        request.validate()?;
        let (mime, extension) = format_info(&request.format).expect("формат проверен выше");
        let response = self
            .request(reqwest::Method::POST, "/v1/tts")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("model", request.model.trim())
            .json(&request.body())
            .send()
            .await
            .map_err(|error| format!("Не удалось подключиться к Fish Audio: {error}"))?;
        let response = self.check(response).await?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if content_type.starts_with("application/json") || content_type.starts_with("text/") {
            return Err(
                "Fish Audio вернул текст вместо аудио. Попробуйте другую модель или формат."
                    .to_string(),
            );
        }
        let audio = crate::downloader::read_limited(response, MAX_AUDIO_BYTES)
            .await
            .map_err(|error| self.redact(&error))?;
        if audio.is_empty() {
            return Err("Fish Audio вернул пустое аудио.".to_string());
        }
        Ok((audio, extension, mime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::AtomicUsize, Mutex};

    fn request() -> SynthesizeRequest {
        SynthesizeRequest {
            text: "Привет".into(),
            instructions: String::new(),
            model: "s3-pro".into(),
            voice_id: "voice".into(),
            format: "wav".into(),
            latency: "balanced".into(),
            temperature: 0.7,
            top_p: 0.7,
        }
    }

    #[test]
    fn validates_input_like_wrapper() {
        let mut req = request();
        assert!(req.validate().is_ok());
        req.format = "flac".into();
        assert!(req.validate().unwrap_err().contains("flac"));
        req.format = "wav".into();
        req.text = "  ".into();
        assert!(req.validate().unwrap_err().contains("текста"));
    }

    #[test]
    fn instructions_go_into_brackets_before_text() {
        let mut req = request();
        req.instructions = "спокойно, тепло".into();
        assert_eq!(req.body()["text"], "[спокойно, тепло]\nПривет");
        req.instructions = String::new();
        assert_eq!(req.body()["text"], "Привет");
        assert!(req.body().get("prosody").is_none());
    }

    #[test]
    fn stream_events_assemble_audio_and_timings() {
        let client = FishClient::new("", "");
        let audio = Mutex::new(Vec::new());
        let seen_timings = AtomicUsize::new(0);
        let callbacks = StreamCallbacks {
            audio: &|chunk: &[u8]| audio.lock().unwrap().extend_from_slice(chunk),
            timings: &|_: i64, _: &[WordTiming]| {
                seen_timings.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            },
        };
        let payload = |seq: i64, offset: f64, text: &str, start: f64| {
            format!(
                r#"{{"audio_base64":"{}","chunk_seq":{seq},"chunk_audio_offset_sec":{offset},"alignment":{{"segments":[{{"text":"{text}","start":{start},"end":{}}}],"audio_duration":1.5}}}}"#,
                base64::engine::general_purpose::STANDARD.encode(b"ab"),
                start + 0.4
            )
        };
        let mut bytes = 0;
        let mut snapshots = BTreeMap::new();
        handle_event(
            &payload(1, 0.0, "Привет", 0.1),
            &mut bytes,
            &mut snapshots,
            &callbacks,
        )
        .unwrap();
        // Поздний снимок того же чанка заменяет ранний.
        handle_event(
            &payload(2, 1.5, "мир", 0.0),
            &mut bytes,
            &mut snapshots,
            &callbacks,
        )
        .unwrap();
        handle_event(
            &payload(1, 0.0, "Привет,", 0.05),
            &mut bytes,
            &mut snapshots,
            &callbacks,
        )
        .unwrap();
        assert_eq!(audio.into_inner().unwrap(), b"ababab");
        assert_eq!(bytes, 6);
        assert_eq!(seen_timings.load(std::sync::atomic::Ordering::Relaxed), 3);
        let synthesis = Synthesis {
            duration: snapshots
                .values()
                .next_back()
                .map(|(duration, _)| *duration),
            timings: snapshots
                .into_values()
                .flat_map(|(_, timings)| timings)
                .collect(),
            bytes,
        };
        assert_eq!(synthesis.duration, Some(3.0));
        assert_eq!(synthesis.timings.len(), 2);
        assert_eq!(synthesis.timings[0].text, "Привет,");
        assert_eq!(synthesis.timings[1].start, 1.5);
        assert!(client.base_url.starts_with("https://"));
    }
}
