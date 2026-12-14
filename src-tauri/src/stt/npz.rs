//! Чтение `.npz` (zip-архив с массивами `.npy`): mel-фильтры моделей GigaAM.

use std::{collections::HashMap, io::Read};

#[derive(Clone, Debug)]
pub struct NpyArray {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl NpyArray {
    pub fn dims(&self) -> &[usize] {
        &self.shape
    }
}

/// Достаёт значение ключа из словаря-заголовка: `{'descr': '<f4', ...}`.
fn header_value<'a>(header: &'a str, key: &str) -> Option<&'a str> {
    let start = header.find(&format!("'{key}'"))? + key.len() + 2;
    let rest = header[start..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with(['\'', '"']) {
        let quote = rest.chars().next().unwrap_or('\'');
        return rest[1..].split(quote).next();
    }
    if rest.starts_with('(') {
        // Кортеж формы читаем до закрывающей скобки целиком: внутри бывают запятые.
        return rest.split_once(')').map(|(value, _)| value);
    }
    rest.split([',', '}']).next().map(str::trim)
}

fn read_npy(bytes: &[u8]) -> Result<NpyArray, String> {
    if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
        return Err("Неизвестный формат массива .npy.".to_string());
    }
    let major = bytes[6];
    let header_len = if major == 1 {
        u16::from_le_bytes([bytes[8], bytes[9]]) as usize
    } else {
        u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize
    };
    let start = if major == 1 { 10 } else { 12 };
    let header_bytes = bytes
        .get(start..start + header_len)
        .ok_or("Повреждённый заголовок .npy.")?;
    let header = String::from_utf8_lossy(header_bytes)
        .trim_matches(|ch| ch == ' ' || ch == '\n')
        .to_string();
    let descr = header_value(&header, "descr").ok_or("В .npy нет типа данных.")?;
    let fortran =
        header_value(&header, "fortran_order").is_some_and(|value| value.contains("True"));
    let shape_text = header_value(&header, "shape").ok_or("В .npy нет формы.")?;
    let shape: Vec<usize> = shape_text
        .trim_start_matches('(')
        .split(',')
        .filter_map(|value| value.trim().trim_end_matches(')').parse::<usize>().ok())
        .collect();
    let count: usize = shape.iter().product();
    let data = &bytes[start + header_len..];

    let mut values = Vec::with_capacity(count);
    match descr
        .replace('_', "<")
        .trim_start_matches(|ch| matches!(ch, '=' | '<' | '>' | '|'))
        .to_ascii_lowercase()
        .as_str()
    {
        "f4" => {
            if data.len() < count * 4 {
                return Err("Массив .npy короче заявленной формы.".to_string());
            }
            values.extend(
                data[..count * 4]
                    .chunks_exact(4)
                    .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])),
            );
        }
        "f8" => {
            if data.len() < count * 8 {
                return Err("Массив .npy короче заявленной формы.".to_string());
            }
            values.extend(data[..count * 8].chunks_exact(8).map(|chunk| {
                let mut bytes = [0u8; 8];
                bytes.copy_from_slice(chunk);
                f64::from_le_bytes(bytes) as f32
            }));
        }
        other => return Err(format!("Неподдерживаемый тип массива .npy: {other}.")),
    }
    let mut array = NpyArray {
        shape,
        data: values,
    };
    // GigaAM хранит фильтры в C-порядке; на случай F-порядка переставляем оси.
    if fortran && array.shape.len() == 2 {
        let (rows, columns) = (array.shape[0], array.shape[1]);
        let mut transposed = vec![0.0; array.data.len()];
        for (index, value) in array.data.iter().enumerate() {
            transposed[index % rows * columns + index / rows] = *value;
        }
        array.data = transposed;
    }
    Ok(array)
}

pub fn read_npz(bytes: &[u8]) -> Result<HashMap<String, NpyArray>, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|error| format!("Не удалось открыть .npz: {error}"))?;
    let mut arrays = HashMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
        if !entry.name().ends_with(".npy") {
            continue;
        }
        let key = entry
            .name()
            .trim_end_matches(".npy")
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        arrays.insert(key, read_npy(&bytes)?);
    }
    Ok(arrays)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn npy_header(descr: &str, fortran: bool, shape: &str) -> Vec<u8> {
        let dict =
            format!("{{'descr': '{descr}', 'fortran_order': {fortran}, 'shape': {shape}, }}");
        let padding = (64 - (10 + dict.len() + 1) % 64) % 64;
        let mut header = format!("{dict}{}", " ".repeat(padding));
        header.push('\n');
        let mut bytes = b"\x93NUMPY".to_vec();
        bytes.extend_from_slice(&[1, 0]);
        bytes.extend_from_slice(&(header.len() as u16).to_le_bytes());
        bytes.extend_from_slice(header.as_bytes());
        bytes
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buffer);
            for (name, bytes) in entries {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        buffer.into_inner()
    }

    #[test]
    fn reads_float32_and_float64_arrays() {
        let mut a = npy_header("<f4", false, "(4,)");
        for value in [1.0_f32, 2.0, 3.0, 4.0] {
            a.extend_from_slice(&value.to_le_bytes());
        }
        let array = read_npy(&a).unwrap();
        assert_eq!(array.shape, vec![4]);
        assert_eq!(array.data, vec![1.0, 2.0, 3.0, 4.0]);

        let mut b = npy_header("<f8", false, "(2, 1)");
        for value in [0.5_f64, -1.5] {
            b.extend_from_slice(&value.to_le_bytes());
        }
        let array = read_npy(&b).unwrap();
        assert_eq!(array.shape, vec![2, 1]);
        assert_eq!(array.data, vec![0.5, -1.5]);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(read_npy(b"not an npy file at all").is_err());
        let mut short = npy_header("<f4", false, "(8,)");
        short.extend_from_slice(&1.0_f32.to_le_bytes());
        assert!(read_npy(&short).is_err());
        assert!(read_npz(b"zip? no").is_err());
    }

    #[test]
    fn reads_all_arrays_from_archive() {
        let mut window = npy_header("<f4", false, "(2,)");
        window.extend_from_slice(&[0u8; 8]);
        let mut bank = npy_header("<f4", false, "(3, 2)");
        bank.extend_from_slice(&[0u8; 24]);
        let arrays = read_npz(&zip_with(&[
            ("window.npy", &window),
            ("filterbank.npy", &bank),
        ]))
        .unwrap();
        assert_eq!(arrays["window"].shape, vec![2]);
        assert_eq!(arrays["filterbank"].shape, vec![3, 2]);
    }
}
