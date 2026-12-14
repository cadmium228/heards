//! Разбор WAV из потока: заголовок и PCM-отсчёты, разбитые по произвольным границам.

pub const TARGET_RATE: u32 = 44_100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    /// 16 для целочисленного PCM, 32 для float.
    pub bits: u16,
    pub float: bool,
}

#[derive(Default)]
pub struct WavStream {
    info: Option<WavInfo>,
    /// Байты, ждущие конца заголовка или очередного целого фрейма.
    pending: Vec<u8>,
}

fn read_u16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Разбирает заголовок WAV; возвращает описание и смещение начала данных.
pub fn parse_header(prefix: &[u8]) -> Option<(WavInfo, usize)> {
    if prefix.len() < 12 || &prefix[0..4] != b"RIFF" || &prefix[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12;
    let mut format: Option<WavInfo> = None;
    while offset + 8 <= prefix.len() {
        let id = &prefix[offset..offset + 4];
        let size = read_u32(&prefix[offset + 4..offset + 8]) as usize;
        let body = offset + 8;
        if id == b"fmt " {
            if prefix.len() < body + 16 {
                return None;
            }
            let tag = read_u16(&prefix[body..body + 2]);
            let channels = read_u16(&prefix[body + 2..body + 4]);
            let sample_rate = read_u32(&prefix[body + 4..body + 8]);
            let bits = read_u16(&prefix[body + 14..body + 16]);
            let float = tag == 3 || tag == 0xFFFE;
            format = Some(WavInfo {
                channels,
                sample_rate,
                bits,
                float,
            });
        } else if id == b"data" {
            return format.map(|info| (info, body));
        }
        // Размеры нечётных блоков выровнены до чётного.
        offset = body + size + (size & 1);
    }
    None
}

impl WavStream {
    pub fn info(&self) -> Option<WavInfo> {
        self.info
    }

    /// Превращает очередные байты WAV в моно-отсчёты `f32`.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<f32>, String> {
        let mut out = Vec::new();
        if let Some(info) = self.info {
            self.push_pcm(bytes, info, &mut out);
            return Ok(out);
        }
        self.pending.extend_from_slice(bytes);
        let Some((info, data_offset)) = parse_header(&self.pending) else {
            if self.pending.len() > 1 << 20 {
                return Err("Fish Audio прислал аудио не в формате WAV.".to_string());
            }
            // Ждём окончания заголовка.
            return Ok(out);
        };
        if info.channels == 0 || info.sample_rate == 0 {
            return Err("Fish Audio прислал WAV без указания каналов и частоты.".to_string());
        }
        self.info = Some(info);
        let body = self.pending.split_off(data_offset.min(self.pending.len()));
        self.pending.clear();
        self.push_pcm(&body, info, &mut out);
        Ok(out)
    }

    fn push_pcm(&mut self, bytes: &[u8], info: WavInfo, out: &mut Vec<f32>) {
        let stride = (info.bits / 8) as usize * info.channels as usize;
        if stride == 0 {
            return;
        }
        self.pending.extend_from_slice(bytes);
        let whole = self.pending.len() / stride * stride;
        for frame in self.pending[..whole].chunks_exact(stride) {
            push_frame(frame, info, out);
        }
        self.pending.drain(..whole);
    }

    pub fn reset(&mut self) {
        *self = WavStream::default();
    }
}

fn push_frame(frame: &[u8], info: WavInfo, out: &mut Vec<f32>) {
    let width = (info.bits / 8) as usize;
    let mut sum = 0.0_f32;
    for channel in 0..info.channels as usize {
        let sample = &frame[channel * width..channel * width + width];
        let value = match (info.float, info.bits) {
            (true, 32) => f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]),
            (true, 64) => {
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(sample);
                f64::from_le_bytes(bytes) as f32
            }
            (false, 16) => i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0,
            (false, 24) => {
                let raw = i32::from_le_bytes([sample[0], sample[1], sample[2], 0]);
                (raw << 8 >> 8) as f32 / 8388608.0
            }
            (false, 32) => {
                i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]) as f32
                    / 2147483648.0
            }
            (false, 8) => (sample[0] as f32 - 128.0) / 128.0,
            _ => 0.0,
        };
        sum += value;
    }
    out.push(sum / info.channels as f32);
}

/// Декодирует WAV целиком.
pub fn decode(bytes: &[u8]) -> Result<(WavInfo, Vec<f32>), String> {
    let mut stream = WavStream::default();
    let samples = stream.feed(bytes)?;
    let info = stream
        .info()
        .ok_or("Файл не похож на WAV: не найден заголовок.")?;
    Ok((info, samples))
}

/// Собирает WAV-заголовок для 16-битного моно- или стерео-Pcm.
pub fn wav_header(sample_rate: u32, channels: u16, data_bytes: usize) -> Vec<u8> {
    let byte_rate = sample_rate * channels as u32 * 2;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&((data_bytes + 36) as u32).to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&byte_rate.to_le_bytes());
    header.extend_from_slice(&(channels * 2).to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let mut bytes = wav_header(rate, channels, samples.len() * 2);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn parses_header() {
        let bytes = wav(2, 44_100, &[0, 16384, -16384, 0]);
        let (info, offset) = parse_header(&bytes).unwrap();
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.bits, 16);
        assert!(!info.float);
        assert_eq!(offset, 44);
        assert!(parse_header(b"OGGS something else here").is_none());
    }

    #[test]
    fn decodes_across_arbitrary_chunk_boundaries() {
        let samples: Vec<i16> = (0..3000).map(|n| (n % 32767) as i16 - 16000).collect();
        let bytes = wav(1, 16_000, &samples);
        let mut stream = WavStream::default();
        let mut out = Vec::new();
        for chunk in bytes.chunks(37) {
            out.extend(stream.feed(chunk).unwrap());
        }
        assert_eq!(out.len(), samples.len());
        for (n, sample) in samples.iter().enumerate() {
            assert!((out[n] - *sample as f32 / 32768.0).abs() < 1e-6);
        }
    }

    #[test]
    fn downmixes_stereo_to_mono() {
        let (info, samples) = decode(&wav(2, 24_000, &[16384, -16384, 8192, 8192])).unwrap();
        assert_eq!(info.channels, 2);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 0.25).abs() < 1e-6);
    }
}
