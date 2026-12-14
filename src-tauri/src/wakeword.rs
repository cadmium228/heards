//! Wake word: один движок openWakeWord через `aria-wake`.
//! Aria-wake сам собирает мел-спектрограмму, эмбеддинги и классификатор;
//! приложению остаётся скачать модели, выбрать фразу и отдать звук 16 кГц.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use aria_kit::wake_word::{WakeWordDetector, WakeWordMatch};
use aria_wake::openwakeword::{Config, OpenWakeWord};
use ort::environment::Environment;

use crate::{
    downloader::{download, Cancel, DownloadProgress},
    util::unlock,
};

const RELEASE: &str = "https://github.com/dscripka/openWakeWord/releases/download/v0.5.1";
pub const CUSTOM_ID: &str = "custom";
const CUSTOM_FILE: &str = "custom_wake_word.onnx";

/// Общие модели для всех wake word.
const BASE_FILES: &[(&str, &str, u64)] = &[
    (
        "melspectrogram.onnx",
        "ba2b0e0f8b7b875369a2c89cb13360ff53bac436f2895cced9f479fa65eb176f",
        1_087_958,
    ),
    (
        "embedding_model.onnx",
        "70d164290c1d095d1d4ee149bc5e00543250a7316b59f31d056cff7bd3075c1f",
        1_326_578,
    ),
];

pub struct WakeModel {
    pub id: &'static str,
    pub name: &'static str,
    pub phrase: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

/// Готовые модели openWakeWord (обучены на английском).
pub static MODELS: &[WakeModel] = &[
    WakeModel {
        id: "hey_jarvis",
        name: "Hey Jarvis",
        phrase: "Hey Jarvis",
        file: "hey_jarvis_v0.1.onnx",
        sha256: "94a13cfe60075b132f6a472e7e462e8123ee70861bc3fb58434a73712ee0d2cb",
        bytes: 1_271_370,
    },
    WakeModel {
        id: "hey_mycroft",
        name: "Hey Mycroft",
        phrase: "Hey Mycroft",
        file: "hey_mycroft_v0.1.onnx",
        sha256: "c2a311e8fa1338de89c31b3b46dc4dffd4af2f9a8d6ddead48893c2d301b1f18",
        bytes: 857_691,
    },
    WakeModel {
        id: "alexa",
        name: "Alexa",
        phrase: "Alexa",
        file: "alexa_v0.1.onnx",
        sha256: "6ff566a01d12670e8d9e3c59da32651db1575d17272a601b7f8a39283dfbae3e",
        bytes: 854_246,
    },
];

pub fn model(id: &str) -> Option<&'static WakeModel> {
    MODELS.iter().find(|model| model.id == id)
}

/// Один детектор openWakeWord. Aria-wake отдаёт не оценку, а готовое
/// срабатывание, поэтому наружу выходит 1.0 в кадре, где фраза услышана.
pub struct WakeDetector {
    classifier: PathBuf,
    threshold: f32,
    detector: OpenWakeWord,
}

impl WakeDetector {
    fn load(classifier: &Path, threshold: f32) -> Result<Self, String> {
        let threshold = threshold.clamp(0.01, 0.99);
        let config = Config::new(classifier.to_path_buf(), threshold)
            .map_err(|error| format!("Неверный порог wake word: {error}"))?;
        let detector = OpenWakeWord::load_from(&config)
            .map_err(|error| format!("Не удалось загрузить wake word: {error}"))?;
        Ok(WakeDetector {
            classifier: classifier.to_path_buf(),
            threshold,
            detector,
        })
    }

    /// `samples` — моно 16 кГц, кусками по 1280 отсчётов (80 мс).
    pub fn process(&mut self, samples: &[i16]) -> Result<Vec<f32>, String> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        match self.detector.detect(samples) {
            Ok(WakeWordMatch::Detected) => Ok(vec![1.0]),
            Ok(_) => Ok(vec![0.0]),
            Err(error) => Err(format!("wake word: {error}")),
        }
    }

    pub fn reset(&mut self) {
        self.detector.reset();
    }

    /// Порог из настроек. Aria-wake задаёт его при загрузке, поэтому при
    /// заметном изменении детектор пересобирается.
    pub fn set_threshold(&mut self, threshold: f32) {
        let threshold = threshold.clamp(0.01, 0.99);
        if (threshold - self.threshold).abs() < 0.02 {
            return;
        }
        if let Ok(next) = Self::load(&self.classifier, threshold) {
            *self = next;
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub phrase: &'static str,
    pub bytes: u64,
    pub installed: bool,
    pub loaded: bool,
}

struct Loaded {
    id: String,
    detector: Arc<Mutex<WakeDetector>>,
}

pub struct WakeManager {
    dir: PathBuf,
    /// Оставлено для единого окружения ONNX Runtime с распознаванием.
    _env: Environment,
    loaded: Mutex<Option<Loaded>>,
    /// Идущая загрузка и её флаг отмены.
    installing: Mutex<Option<Cancel>>,
}

impl WakeManager {
    pub fn new(dir: PathBuf, env: Environment) -> Result<Self, String> {
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("Не удалось создать каталог wake word: {error}"))?;
        // Aria-wake держит собственный глобальный слот окружения ONNX Runtime.
        // Отдаём ему то же окружение, что у распознавания, иначе второй
        // `ort::init()` в процессе невозможен.
        let _ = aria_kit::backend::onnx::set_environment(env.clone());
        Ok(WakeManager {
            dir,
            _env: env,
            loaded: Mutex::new(None),
            installing: Mutex::new(None),
        })
    }

    pub fn status(&self) -> Vec<WakeStatus> {
        let loaded = unlock(&self.loaded)
            .as_ref()
            .map(|loaded| loaded.id.clone());
        let mut status: Vec<WakeStatus> = MODELS
            .iter()
            .map(|model| WakeStatus {
                id: model.id,
                name: model.name,
                phrase: model.phrase,
                bytes: model.bytes,
                installed: self.is_installed(model.id),
                loaded: loaded.as_deref() == Some(model.id),
            })
            .collect();
        status.push(WakeStatus {
            id: CUSTOM_ID,
            name: "Своё слово",
            phrase: "Модель .onnx, обученная в openWakeWord",
            bytes: 0,
            installed: self.is_installed(CUSTOM_ID),
            loaded: loaded.as_deref() == Some(CUSTOM_ID),
        });
        status
    }

    fn base_ready(&self) -> bool {
        BASE_FILES
            .iter()
            .all(|(name, _, _)| self.dir.join(name).is_file())
    }

    pub fn is_installed(&self, id: &str) -> bool {
        if id == CUSTOM_ID {
            return self.base_ready() && self.dir.join(CUSTOM_FILE).is_file();
        }
        model(id).is_some_and(|model| self.base_ready() && self.dir.join(model.file).is_file())
    }

    pub fn loaded_id(&self) -> Option<String> {
        unlock(&self.loaded)
            .as_ref()
            .map(|loaded| loaded.id.clone())
    }

    pub fn unload(&self) {
        *unlock(&self.loaded) = None;
    }

    /// Скачивает общие модели и классификатор выбранного слова.
    pub async fn install(
        &self,
        id: &str,
        on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    ) -> Result<(), String> {
        let mut jobs: Vec<(String, PathBuf, &'static str, u64)> = BASE_FILES
            .iter()
            .map(|(name, sha256, bytes)| {
                (
                    format!("{RELEASE}/{name}"),
                    self.dir.join(name),
                    *sha256,
                    *bytes,
                )
            })
            .collect();
        if id != CUSTOM_ID {
            let model = model(id).ok_or_else(|| format!("Неизвестная модель wake word: {id}"))?;
            jobs.push((
                format!("{RELEASE}/{}", model.file),
                self.dir.join(model.file),
                model.sha256,
                model.bytes,
            ));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .read_timeout(std::time::Duration::from_secs(120))
            .user_agent(concat!("Heards/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| error.to_string())?;
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut slot = unlock(&self.installing);
            if slot
                .as_ref()
                .is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Relaxed))
            {
                return Err(
                    "Другая модель wake word уже скачивается. Дождитесь её или отмените загрузку."
                        .to_string(),
                );
            }
            *slot = Some(Arc::clone(&cancel));
        }
        let total: u64 = jobs.iter().map(|(_, _, _, bytes)| bytes).sum();
        let done_before = std::sync::atomic::AtomicU64::new(0);
        let mut result = Ok(());
        for (url, path, sha256, bytes) in jobs {
            let before = done_before.load(std::sync::atomic::Ordering::Relaxed);
            let on_file = |progress: DownloadProgress| {
                on_progress(DownloadProgress {
                    received: before + progress.received.min(bytes),
                    total: Some(total),
                    finished: false,
                })
            };
            result = download(&client, &url, &path, Some(sha256), &on_file, Some(&cancel)).await;
            if result.is_err() {
                break;
            }
            done_before.store(before + bytes, std::sync::atomic::Ordering::Relaxed);
        }
        // Слот освобождается, только если в нём всё ещё эта загрузка.
        let mut slot = unlock(&self.installing);
        if slot.as_ref().is_some_and(|flag| Arc::ptr_eq(flag, &cancel)) {
            *slot = None;
        }
        result?;
        on_progress(DownloadProgress {
            received: total,
            total: Some(total),
            finished: true,
        });
        self.unload();
        Ok(())
    }

    /// Останавливает идущую загрузку. Недокачанное остаётся на диске и будет докачано.
    pub fn cancel_install(&self) {
        if let Some(flag) = unlock(&self.installing).as_ref() {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Подключает обученный пользователем классификатор, скопировав его в каталог приложения.
    pub fn install_custom(&self, source: &Path) -> Result<(), String> {
        if source
            .extension()
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("onnx"))
        {
            return Err("Нужен файл .onnx — классификатор, обученный в openWakeWord.".to_string());
        }
        if !self.base_ready() {
            return Err(
                "Сначала скачайте любую готовую модель wake word: она приносит общие модели."
                    .to_string(),
            );
        }
        let bytes =
            std::fs::read(source).map_err(|error| format!("Не удалось прочитать файл: {error}"))?;
        std::fs::write(self.dir.join(CUSTOM_FILE), bytes)
            .map_err(|error| format!("Не удалось сохранить модель: {error}"))?;
        self.unload();
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        if self.loaded_id().as_deref() == Some(id) {
            self.unload();
        }
        let path = if id == CUSTOM_ID {
            self.dir.join(CUSTOM_FILE)
        } else {
            self.dir
                .join(model(id).ok_or("Неизвестная модель wake word")?.file)
        };
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Не удалось удалить модель: {error}")),
        }
    }

    /// Загружает детектор. Для своей модели передайте `CUSTOM_ID`.
    pub fn load(&self, id: &str, threshold: f32) -> Result<Arc<Mutex<WakeDetector>>, String> {
        let mut loaded = unlock(&self.loaded);
        if let Some(current) = loaded.as_ref().filter(|current| current.id == id) {
            return Ok(Arc::clone(&current.detector));
        }
        if !self.is_installed(id) {
            return Err(
                "Модель wake word не установлена. Выберите и скачайте её в настройках.".to_string(),
            );
        }
        let classifier = if id == CUSTOM_ID {
            self.dir.join(CUSTOM_FILE)
        } else {
            self.dir
                .join(model(id).ok_or("Неизвестная модель wake word")?.file)
        };
        let detector = Arc::new(Mutex::new(WakeDetector::load(&classifier, threshold)?));
        *loaded = Some(Loaded {
            id: id.to_string(),
            detector: Arc::clone(&detector),
        });
        Ok(detector)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Опечатка в сумме делает модель нескачиваемой, поэтому формат проверяется на каждой сборке.
    #[test]
    fn checksums_are_well_formed() {
        let is_sha256 = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        for (name, sha256, bytes) in BASE_FILES.iter().copied() {
            assert!(is_sha256(sha256), "неверная контрольная сумма {name}");
            assert!(bytes > 0, "нулевой размер {name}");
        }
        for model in MODELS {
            assert!(
                is_sha256(model.sha256),
                "неверная контрольная сумма {}",
                model.file
            );
            assert!(model.bytes > 0, "нулевой размер {}", model.file);
        }
    }

    #[test]
    fn status_lists_pretrained_and_custom_models() {
        let dir = tempfile::tempdir().unwrap();
        let env = crate::util::test_ort_env();
        let manager = WakeManager::new(dir.path().to_path_buf(), env).unwrap();
        let status = manager.status();
        assert_eq!(status.len(), MODELS.len() + 1);
        assert!(status.iter().all(|model| !model.installed));
        assert!(!manager.is_installed("hey_jarvis"));
        assert!(manager.load("hey_jarvis", 0.5).is_err());
    }

    #[test]
    fn custom_model_needs_onnx_and_base_models() {
        let dir = tempfile::tempdir().unwrap();
        let env = crate::util::test_ort_env();
        let manager = WakeManager::new(dir.path().to_path_buf(), env).unwrap();
        assert!(manager
            .install_custom(Path::new("model.tflite"))
            .unwrap_err()
            .contains(".onnx"));
        assert!(manager
            .install_custom(Path::new("model.onnx"))
            .unwrap_err()
            .contains("общие модели"));
    }

    /// Гоняет произвольный `.onnx`-классификатор openWakeWord:
    /// `GOLOS_WAKE_CLASSIFIER` и `GOLOS_WAKE_WAV`.
    #[test]
    #[ignore]
    fn real_custom_classifier_on_file() {
        let classifier = std::env::var("GOLOS_WAKE_CLASSIFIER").expect("GOLOS_WAKE_CLASSIFIER");
        let audio = std::env::var("GOLOS_WAKE_WAV").expect("GOLOS_WAKE_WAV");
        let dir = tempfile::tempdir().unwrap();
        let manager =
            WakeManager::new(dir.path().to_path_buf(), crate::util::test_ort_env()).unwrap();
        tauri::async_runtime::block_on(async {
            manager.install("alexa", &|_| {}).await.unwrap();
            manager.install_custom(Path::new(&classifier)).unwrap();
        });
        let detector = manager.load(CUSTOM_ID, 0.5).unwrap();
        let mut detector = detector.lock().unwrap();
        let bytes = std::fs::read(&audio).unwrap();
        let (info, samples) = crate::audio::wav::decode(&bytes).unwrap();
        assert_eq!(info.sample_rate, 16_000);
        let pcm: Vec<i16> = samples
            .iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        let mut best = 0.0_f32;
        for chunk in pcm.chunks(1280) {
            for score in detector.process(chunk).unwrap() {
                best = best.max(score);
            }
        }
        eprintln!("{classifier} на {audio}: лучшая оценка {best:.3}");
        assert!(best > 0.5, "openWakeWord не услышал фразу: {best:.3}");
    }

    /// Гоняет openWakeWord по произвольному WAV: `GOLOS_WAKE_MODEL`,
    /// `GOLOS_WAKE_WAV`. Печатает лучшую оценку — удобно проверять микрофон.
    #[test]
    #[ignore]
    fn real_openww_on_file() {
        let id = std::env::var("GOLOS_WAKE_MODEL").unwrap_or_else(|_| "alexa".to_string());
        let audio = std::env::var("GOLOS_WAKE_WAV").expect("GOLOS_WAKE_WAV");
        let dir = tempfile::tempdir().unwrap();
        let manager =
            WakeManager::new(dir.path().to_path_buf(), crate::util::test_ort_env()).unwrap();
        tauri::async_runtime::block_on(async { manager.install(&id, &|_| {}).await.unwrap() });
        let detector = manager.load(&id, 0.5).unwrap();
        let mut detector = detector.lock().unwrap();
        let bytes = std::fs::read(&audio).unwrap();
        let (info, samples) = crate::audio::wav::decode(&bytes).unwrap();
        assert_eq!(info.sample_rate, 16_000);
        let pcm: Vec<i16> = samples
            .iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        let mut best = 0.0_f32;
        for chunk in pcm.chunks(1280) {
            for score in detector.process(chunk).unwrap() {
                best = best.max(score);
            }
        }
        eprintln!("{id} на {audio}: лучшая оценка {best:.3}");
        assert!(best > 0.5, "openWakeWord не услышал фразу: {best:.3}");
    }
}
