//! Проверка распознавания на настоящих моделях и звуке. Дорого: скачивает пакет
//! моделей из сети. Запускается только явно: `cargo test --lib real_ -- --ignored`.

use std::{path::PathBuf, time::Instant};

use crate::{
    audio::{resample::Resampler, wav},
    stt::{Engine, SttManager},
};

const AUDIO_DIR: &str = "GOLOS_TEST_AUDIO";
/// Каталог для моделей; по умолчанию — во временной папке, чтобы не трогать данные приложения.
const MODEL_DIR: &str = "GOLOS_TEST_MODELS";

fn audio_dir() -> PathBuf {
    std::env::var_os(AUDIO_DIR)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\user\AppData\Local\Temp\golos-stt-test"))
}

fn model_dir() -> PathBuf {
    std::env::var_os(MODEL_DIR)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("golos-stt-models"))
}

/// Читает WAV и приводит его к моно 16 кГц.
fn load(name: &str) -> Vec<f32> {
    let bytes = std::fs::read(audio_dir().join(name)).expect("тестовый WAV не найден");
    let (info, samples) = wav::decode(&bytes).unwrap();
    if info.sample_rate == 16_000 {
        return samples;
    }
    let mut resampler = Resampler::new(info.sample_rate, 16_000, 1);
    let mut out = resampler.process(&samples);
    out.extend(resampler.flush());
    out
}

fn transcribe(engine: &Engine, name: &str, language: &str) -> (String, f64) {
    let samples = load(name);
    let started = Instant::now();
    let text = engine.transcribe(&samples, language).unwrap();
    (text, started.elapsed().as_secs_f64())
}

/// Скачивает (если нужно) и загружает пакет модели.
fn engine(id: &str) -> Engine {
    // Повторы и обрывы загрузки видны в консоли.
    crate::logging::init(&std::env::temp_dir().join("golos-real-tests-logs"), true);
    let manager = SttManager::new(model_dir()).unwrap();
    let package = crate::stt::package(id).expect("неизвестная модель");
    if !manager.is_installed(package) {
        let started = Instant::now();
        tauri::async_runtime::block_on(async { manager.install(id, &|_| {}).await }).unwrap();
        eprintln!(
            "{} скачан за {:.1} с",
            package.name,
            started.elapsed().as_secs_f64()
        );
    }
    let env = manager.environment();
    let dir = model_dir().join(package.id);
    let started = Instant::now();
    let engine = Engine::load(package, &dir, &env, crate::stt::default_threads()).unwrap();
    eprintln!(
        "{} загружен за {:.2} с",
        package.name,
        started.elapsed().as_secs_f64()
    );
    let warmed = Instant::now();
    engine.warm_up();
    eprintln!("прогон на тишине: {:.2} с", warmed.elapsed().as_secs_f64());
    engine
}

fn assert_similar(expected: &str, actual: &str) {
    fn words(text: &str) -> Vec<String> {
        text.to_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect()
    }
    let expected = words(expected);
    let actual = words(actual);
    let hits = expected.iter().filter(|word| actual.contains(word)).count();
    assert!(hits * 100 >= expected.len() * 75, "распознано «{actual:?}», ожидалось не хуже 75% слов из «{expected:?}» (совпало {hits} из {})", expected.len());
}

#[test]
#[ignore]
fn real_ctc_transcribes_russian_and_english() {
    let engine = engine("gigaam-v4-ctc-e2e");
    let (text, seconds) = transcribe(&engine, "ru.wav", "auto");
    eprintln!("CTC ru ({seconds:.2} с): {text}");
    assert_similar(
        "привет как у тебя дела расскажи какая завтра будет погода в москве",
        &text,
    );
    let (text, seconds) = transcribe(&engine, "en.wav", "auto");
    eprintln!("CTC en ({seconds:.2} с): {text}");
    assert_similar(
        "hello how are you today please tell me a short joke about the weather",
        &text,
    );
    let (text, _) = transcribe(&engine, "wake-ru.wav", "auto");
    eprintln!("CTC wake ({text})");
    let stripped = crate::voice::listener::strip_wake_word(&text, "hey_jarvis");
    eprintln!("после удаления wake word: {stripped}");
}

#[test]
#[ignore]
fn real_rnnt_transcribes_russian() {
    let engine = engine("gigaam-v4-rnnt");
    let (text, seconds) = transcribe(&engine, "ru.wav", "auto");
    eprintln!("RNN-T ru ({seconds:.2} с): {text}");
    assert_similar(
        "привет как у тебя дела расскажи какая завтра будет погода в москве",
        &text,
    );
}

#[test]
#[ignore]
fn real_multilingual_transcribes_russian() {
    let engine = engine("gigaam-multilingual-v2-rnnt");
    let (text, seconds) = transcribe(&engine, "ru.wav", "ru");
    eprintln!("Multilingual ru ({seconds:.2} с): {text}");
    assert_similar(
        "привет как у тебя дела расскажи какая завтра будет погода в москве",
        &text,
    );
}

#[test]
#[ignore]
fn real_rnnt_transcribes_english_with_both_heads() {
    let engine = engine("gigaam-v4-rnnt");
    let (text, seconds) = transcribe(&engine, "en.wav", "auto");
    eprintln!("RNN-T en ({seconds:.2} с): {text}");
    assert_similar(
        "hello how are you today please tell me a short joke about the weather",
        &text,
    );
}

/// Читает WAV 16 кГц моно как i16 — в таком виде звук приходит с микрофона.
fn load_i16(name: &str) -> Vec<i16> {
    let bytes = std::fs::read(audio_dir().join(name)).expect("тестовый WAV не найден");
    let (info, samples) = wav::decode(&bytes).unwrap();
    assert_eq!(info.sample_rate, 16_000);
    samples
        .iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0) as i16)
        .collect()
}

/// Оценки детектора на записи; звук подаётся кусками по 80 мс, как это делает слушатель.
fn wake_scores(detector: &mut crate::wakeword::WakeDetector, name: &str) -> Vec<f32> {
    detector.reset();
    let samples = load_i16(name);
    let mut scores = Vec::new();
    for chunk in samples.chunks(1280) {
        scores.extend(detector.process(chunk).unwrap());
    }
    // Для отчёта: кадры, где модель хоть немного уверена.
    let notable: Vec<String> = scores
        .iter()
        .enumerate()
        .filter(|(_, score)| **score >= 0.1)
        .map(|(index, score)| format!("{index}:{score:.2}"))
        .collect();
    eprintln!(
        "{name}: {} кадров, заметные {}",
        scores.len(),
        notable.join(" ")
    );
    scores
}

/// Срабатывание так, как его решает слушатель: `patience` кадров подряд не ниже порога.
fn triggers(scores: &[f32], threshold: f32, patience: usize) -> usize {
    let mut run = 0;
    let mut hits = 0;
    for score in scores {
        run = if *score >= threshold { run + 1 } else { 0 };
        if run == patience {
            hits += 1;
            run = 0;
        }
    }
    hits
}

#[test]
#[ignore]
fn real_wake_word_hears_the_phrase_and_ignores_the_rest() {
    let dir = std::env::temp_dir().join("golos-wake-models");
    let env = crate::util::test_ort_env();
    let manager = crate::wakeword::WakeManager::new(dir, env).unwrap();
    if !manager.is_installed("hey_jarvis") {
        tauri::async_runtime::block_on(async { manager.install("hey_jarvis", &|_| {}).await })
            .unwrap();
    }
    let detector = manager.load("hey_jarvis", 0.5).unwrap();
    let mut detector = detector.lock().unwrap();

    let positives = [
        "hey-jarvis.wav",
        "hey-jarvis-slow.wav",
        "hey-jarvis-fast.wav",
    ];
    let negatives = ["no-wake.wav", "no-wake-jarvis.wav"];
    for name in positives.iter().chain(negatives.iter()) {
        wake_scores(&mut detector, name);
    }

    // Правило слушателя: порог по умолчанию и несколько кадров подряд.
    let (threshold, patience) = (
        crate::settings::VoiceSettings::default().wake_word_threshold,
        crate::voice::listener::WAKE_PATIENCE,
    );
    for name in positives {
        let scores = wake_scores(&mut detector, name);
        assert!(
            triggers(&scores, threshold, patience) > 0,
            "{name}: wake word не услышан"
        );
    }
    for name in negatives {
        let scores = wake_scores(&mut detector, name);
        assert_eq!(
            triggers(&scores, threshold, patience),
            0,
            "{name}: ложное срабатывание"
        );
    }
}
