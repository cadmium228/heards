//! Аудиослой: захват, воспроизведение, ресемплинг, разбор WAV.

pub mod capture;
pub mod devices;
pub mod enhance;
pub mod playback;
pub mod resample;
pub mod ring;
pub mod wav;

/// Короткий синтезированный сигнал: 0 — старт прослушивания, 1 — ошибка.
pub fn earcon(kind: usize, rate: u32) -> Vec<f32> {
    let (frequencies, duration): (&[f64], f64) = match kind {
        1 => (&[392.0, 311.1], 0.28),
        _ => (&[523.25, 783.99], 0.16),
    };
    let total = (duration * rate as f64) as usize;
    let per_tone = (total / frequencies.len()).max(1);
    (0..total)
        .map(|n| {
            let tone = (n / per_tone).min(frequencies.len() - 1);
            let local = (n % per_tone) as f64 / rate as f64;
            let attack = (local / 0.012).min(1.0);
            let release = ((per_tone as f64 / rate as f64 - local) / 0.06).clamp(0.0, 1.0);
            (2.0 * std::f64::consts::PI * frequencies[tone] * local).sin() as f32
                * 0.22
                * attack as f32
                * release as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earcons_are_short_and_not_silent() {
        let start = earcon(0, 48_000);
        let error = earcon(1, 48_000);
        assert_eq!(start.len(), 7680);
        assert_eq!(error.len(), 13440);
        assert!(start.iter().any(|sample| sample.abs() > 0.05));
        assert!(error.iter().any(|sample| sample.abs() > 0.05));
        assert!(start.iter().all(|sample| sample.abs() <= 0.23));
    }
}
