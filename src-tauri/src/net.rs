//! Server-Sent Events: разбор потока байтов на события.

/// Одно SSE-событие.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

#[derive(Default)]
pub struct SseDecoder {
    line: Vec<u8>,
    event: String,
    data: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        SseDecoder::default()
    }

    /// Передаёт очередную порцию байтов и возвращает завершённые события.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        let mut events = Vec::new();
        for &byte in chunk {
            self.line.push(byte);
            if byte == b'\n' {
                self.handle_line(&mut events);
            }
        }
        events
    }

    /// Отдаёт событие, если поток оборвался без завершающей пустой строки.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.line.is_empty() {
            self.handle_line(&mut events);
        }
        if !self.data.is_empty() {
            if let Some(event) = self.dispatch() {
                events.push(event);
            }
        }
        events
    }

    fn handle_line(&mut self, events: &mut Vec<SseEvent>) {
        let mut line = std::mem::take(&mut self.line);
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.first() == Some(&0xEF) {
            // BOM в начале потока.
            line.drain(0..3.min(line.len()));
        }
        if line.is_empty() {
            if let Some(event) = self.dispatch() {
                events.push(event);
            }
            return;
        }
        if line[0] == b':' {
            return;
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        let (field, value) = match text.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (text.as_str(), ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.event.is_empty() && self.data.is_empty() {
            return None;
        }
        let event = SseEvent {
            event: std::mem::take(&mut self.event),
            data: std::mem::take(&mut self.data).join("\n"),
        };
        Some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_events_across_chunks() {
        let mut decoder = SseDecoder::new();
        let first = decoder.push(b"data: {\"a\":1}\n\ndata: hel");
        assert_eq!(
            first,
            vec![SseEvent {
                event: String::new(),
                data: "{\"a\":1}".to_string()
            }]
        );
        // `id` — не имя события; комментарий игнорируется; CRLF схлопывается с LF.
        let events = decoder.push(b"lo\r\nid: 7\r\ndata: world\r\n\r\n: comment\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: String::new(),
                data: "hello\nworld".to_string()
            }]
        );
    }

    #[test]
    fn keeps_event_name_and_flushes_tail() {
        let mut decoder = SseDecoder::new();
        let events = decoder.push(b"event: error\ndata: boom\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: "error".to_string(),
                data: "boom".to_string()
            }]
        );
        assert_eq!(decoder.push(b"data: [DONE]"), Vec::new());
        let tail = decoder.finish();
        assert_eq!(
            tail,
            vec![SseEvent {
                event: String::new(),
                data: "[DONE]".to_string()
            }]
        );
    }

    #[test]
    fn ignores_bom_and_comments() {
        let mut decoder = SseDecoder::new();
        let events = decoder.push(b"\xEF\xBB\xBF: keep-alive\n\ndata: x\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "x");
    }
}
