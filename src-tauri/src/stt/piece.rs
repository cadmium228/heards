//! Минимальный разбор модели SentencePiece (protobuf) — только декодирование
//! идентификаторов в текст, без нормализации и кодирования.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PieceKind {
    Normal,
    Unknown,
    Control,
    UserDefined,
    Unused,
    Byte,
}

#[derive(Clone)]
struct Piece {
    text: String,
    kind: PieceKind,
}

enum Wire<'a> {
    Varint(u64),
    Fixed64,
    Bytes(&'a [u8]),
    Fixed32,
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.data.get(self.position)?;
            self.position += 1;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn next(&mut self) -> Option<(u64, Wire<'a>)> {
        let key = self.varint()?;
        let field = key >> 3;
        let wire = match key & 0x7 {
            0 => Wire::Varint(self.varint()?),
            1 => {
                self.position += 8;
                Wire::Fixed64
            }
            2 => {
                let length = self.varint()? as usize;
                let bytes = self.data.get(self.position..self.position + length)?;
                self.position += length;
                Wire::Bytes(bytes)
            }
            5 => {
                self.position += 4;
                Wire::Fixed32
            }
            _ => return None,
        };
        Some((field, wire))
    }
}

#[derive(Clone)]
pub struct SentencePiece {
    pieces: Vec<Piece>,
}

impl SentencePiece {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut pieces = Vec::new();
        let mut reader = Reader {
            data: bytes,
            position: 0,
        };
        while let Some((field, wire)) = reader.next() {
            // Поле 1 модели — повторяющиеся сообщения SentencePiece.
            let Wire::Bytes(message) = wire else { continue };
            if field != 1 {
                continue;
            }
            let mut text = String::new();
            let mut kind = 1_u64;
            let mut inner = Reader {
                data: message,
                position: 0,
            };
            while let Some((inner_field, inner_wire)) = inner.next() {
                match (inner_field, inner_wire) {
                    (1, Wire::Bytes(value)) => text = String::from_utf8_lossy(value).into_owned(),
                    (3, Wire::Varint(value)) => kind = value,
                    _ => {}
                }
            }
            pieces.push(Piece {
                text,
                kind: match kind {
                    2 => PieceKind::Unknown,
                    3 => PieceKind::Control,
                    4 => PieceKind::UserDefined,
                    5 => PieceKind::Unused,
                    6 => PieceKind::Byte,
                    _ => PieceKind::Normal,
                },
            });
        }
        if pieces.is_empty() {
            return Err("Файл токенизатора не похож на модель SentencePiece.".to_string());
        }
        Ok(SentencePiece { pieces })
    }

    /// Декодирует последовательность идентификаторов так же, как SentencePiece:
    /// служебные куски пропускаются, `▁` становится пробелом,
    /// байтовые куски `<0xNN>` собираются обратно в символы.
    pub fn decode(&self, ids: &[i64]) -> String {
        let mut joined = String::new();
        for &id in ids {
            let Some(piece) = usize::try_from(id).ok().and_then(|id| self.pieces.get(id)) else {
                continue;
            };
            match piece.kind {
                PieceKind::Control | PieceKind::Unknown | PieceKind::Unused => {}
                PieceKind::Byte => joined.push_str(&piece.text),
                PieceKind::Normal | PieceKind::UserDefined => joined.push_str(&piece.text),
            }
        }
        let text = restore_bytes(&joined);
        text.strip_prefix('▁').unwrap_or(&text).replace('▁', " ")
    }
}

fn hex_pair(text: &str) -> Option<u8> {
    let bytes = text.as_bytes();
    if bytes.len() >= 6
        && bytes[0] == b'<'
        && bytes[1] == b'0'
        && bytes[2] == b'x'
        && bytes[5] == b'>'
    {
        let high = (bytes[3] as char).to_digit(16)?;
        let low = (bytes[4] as char).to_digit(16)?;
        Some((high * 16 + low) as u8)
    } else {
        None
    }
}

/// Заменяет серии `<0xNN>` на настоящие байты и раскодирует UTF-8.
fn restore_bytes(text: &str) -> String {
    if !text.contains("<0x") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut pending: Vec<u8> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match hex_pair(rest) {
            Some(byte) => {
                pending.push(byte);
                rest = &rest[6..];
            }
            None => {
                let ch = rest.chars().next().expect("строка не пуста");
                flush(&mut pending, &mut out);
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    flush(&mut pending, &mut out);
    out
}

fn flush(pending: &mut Vec<u8>, out: &mut String) {
    if !pending.is_empty() {
        out.push_str(&String::from_utf8_lossy(pending));
        pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Собирает protobuf вручную: поле, длина, содержимое.
    fn piece(text: &str, kind: Option<u64>) -> Vec<u8> {
        let mut message = vec![0x0A, text.len() as u8];
        message.extend_from_slice(text.as_bytes());
        if let Some(kind) = kind {
            message.extend_from_slice(&[0x18, kind as u8]);
        }
        let mut field = vec![0x0A, message.len() as u8];
        field.extend_from_slice(&message);
        field
    }

    fn model() -> SentencePiece {
        let mut bytes = Vec::new();
        bytes.extend(piece("▁Привет", None));
        bytes.extend(piece("▁мир", None));
        bytes.extend(piece("<s>", Some(3)));
        bytes.extend(piece("<0x41>", Some(6)));
        bytes.extend(piece("<0xD1>", Some(6)));
        bytes.extend(piece("<0x91>", Some(6)));
        SentencePiece::parse(&bytes).unwrap()
    }

    #[test]
    fn decodes_pieces_and_skips_control() {
        let sp = model();
        assert_eq!(sp.decode(&[0, 1]), "Привет мир");
        assert_eq!(sp.decode(&[0, 2, 1]), "Привет мир");
        assert_eq!(sp.decode(&[-1, 1]), "мир");
        assert_eq!(sp.decode(&[3]), "A");
        assert_eq!(sp.decode(&[4, 5]), "ё");
        assert_eq!(sp.decode(&[99]), "");
    }

    #[test]
    fn rejects_non_model_files() {
        assert!(SentencePiece::parse(b"definitely not a protobuf").is_err());
        assert!(SentencePiece::parse(&[]).is_err());
    }
}
