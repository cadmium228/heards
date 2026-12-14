//! Распознавание речи: каталог моделей GigaAM, установка и загрузка.
//! Все модели — ONNX, работают локально через ONNX Runtime.

pub mod ctc;
pub mod npz;
pub mod piece;
pub mod rnnt;

#[cfg(test)]
mod real_tests;

pub use rnnt::RnntResult;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use ort::{
    environment::Environment,
    session::{builder::GraphOptimizationLevel, Session},
};

use crate::{
    downloader::{download, Cancel, DownloadProgress},
    util::unlock,
};

/// Ревизия ONNX-пакетов GigaAM-v4 (ai-babai), закреплённая контрольными суммами.
const V4_REPO: &str = "https://huggingface.co/ai-babai/gigaam-v4-onnx/resolve/v0.3.1";
const MULTI_REPO: &str =
    "https://huggingface.co/ai-babai/gigaam-multilingual-v2-onnx/resolve/v0.3.1";

pub struct RemoteFile {
    pub name: &'static str,
    pub url: String,
    pub sha256: &'static str,
    pub bytes: u64,
}

pub struct ModelPackage {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub languages: &'static [&'static str],
    /// Коды тех же языков в том же порядке — для передачи модели.
    pub codes: &'static [&'static str],
    pub bytes: u64,
    pub files: Vec<RemoteFile>,
}

const RU_EN: &[&str] = &["Русский", "Английский"];
const MULTI: &[&str] = &[
    "Русский",
    "Английский",
    "Казахский",
    "Киргизский",
    "Узбекский",
    "Белорусский",
    "Французский",
    "Испанский",
    "Башкирский",
    "Грузинский",
    "Армянский",
    "Румынский",
    "Туркменский",
    "Азербайджанский",
    "Таджикский",
    "Немецкий",
    "Итальянский",
    "Нидерландский",
    "Польский",
    "Португальский",
    "Татарский",
];
const MULTI_CODES: &[&str] = &[
    "ru", "en", "kk", "ky", "uz", "be", "fr", "es", "ba", "ka", "hy", "ro", "tk", "az", "tg", "de",
    "it", "nl", "pl", "pt", "tt",
];

fn files(repo: &str, dir: &str, specs: &[(&'static str, &'static str, u64)]) -> Vec<RemoteFile> {
    specs
        .iter()
        .map(|(name, sha256, bytes)| RemoteFile {
            name,
            url: if dir.is_empty() {
                format!("{repo}/{name}")
            } else {
                format!("{repo}/{dir}/{name}")
            },
            sha256,
            bytes: *bytes,
        })
        .collect()
}

fn catalog() -> &'static [ModelPackage] {
    static CATALOG: OnceLock<Vec<ModelPackage>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut models = vec![
            ModelPackage {
                id: "gigaam-v4-ctc-e2e",
                name: "GigaAM v4 · CTC E2E",
                description: "Самый быстрый. Сразу ставит пунктуацию, регистр и расписывает числа.",
                languages: RU_EN,
                codes: &["ru", "en"],
                files: files(
                    V4_REPO,
                    "ctc-e2e",
                    &[
                        (
                            "model.int8.onnx",
                            "0f61ec8ca69517cb68e24531c5000053b80ab84cf7071cc294571edfae493462",
                            242_080_937,
                        ),
                        (
                            "preprocessor.onnx",
                            "16766f24ee0b35f680854a1798e65dfc011fe818094b3e29c9fc3a86871d3a7b",
                            456_066,
                        ),
                        (
                            "tokens.txt",
                            "c6a37fab667d53c37e66835c90083808daa116c3993c5e93ce518b5a3896de6e",
                            843,
                        ),
                    ],
                ),
                ..package_defaults()
            },
            ModelPackage {
                id: "gigaam-v4-rnnt",
                name: "GigaAM v4 · RNN-T",
                description:
                    "Чуть точнее на быстрой речи, но медленнее. Тоже с пунктуацией и регистром.",
                languages: RU_EN,
                codes: &["ru", "en"],
                files: files(
                    V4_REPO,
                    "rnnt",
                    &[
                        (
                            "v4_rnnt_encoder.int8.onnx",
                            "4cc7dd3e2a5f1503239df920976d419287f67df87f1849fff0c34ce4b3d58e20",
                            242_532_777,
                        ),
                        (
                            "v4_rnnt_advance.onnx",
                            "d992302d83f03367202d4200cbdf2f74e65cb36d1e553f5ce330e73f26949b45",
                            12_753_376,
                        ),
                        (
                            "v4_rnnt_mel.npz",
                            "8c6fe983296b38324dc41bff809d65dd9199d064f7873936d0b9e71f2e53784d",
                            43_014,
                        ),
                        (
                            "v4_rnnt_e2e_tokenizer.model",
                            "f547bcb38e071694ef1ddb25d9d40c86b4ab88cd0b16ab9fd52f27dd52c48e39",
                            14_686,
                        ),
                        (
                            "v4_rnnt_raw_tokenizer.model",
                            "dcbe2598d1b374065091832970593a06065d498a43fbb1787de73e180d0556bc",
                            15_374,
                        ),
                    ],
                ),
                ..package_defaults()
            },
            ModelPackage {
                id: "gigaam-multilingual-v2-rnnt",
                name: "GigaAM Multilingual v2 · RNN-T",
                description:
                    "21 язык, включая русский и английский. Самый большой и медленный пакет.",
                languages: MULTI,
                codes: MULTI_CODES,
                files: files(
                    MULTI_REPO,
                    "",
                    &[
                        (
                            "multilingual_v2_rnnt_encoder.int8.onnx",
                            "0c460231ed0d57e2f6251601d5459dd05cf55ab6a50b55ae2de9333f5bf58d3d",
                            787_823_851,
                        ),
                        (
                            "multilingual_v2_rnnt_advance.onnx",
                            "7cba5f1245f9c14d2b9ec70c33d49b83babd864bb6753e8b6031dd4d7f1e80cc",
                            23_009_508,
                        ),
                        (
                            "multilingual_v2_rnnt_mel.npz",
                            "8c6fe983296b38324dc41bff809d65dd9199d064f7873936d0b9e71f2e53784d",
                            43_014,
                        ),
                        (
                            "multilingual_v2_rnnt_e2e_tokenizer.model",
                            "3b049685e51a893350452f31613b47f4bd7640857f53facdf32266de82df3c0a",
                            54_214,
                        ),
                        (
                            "multilingual_v2_rnnt_raw_tokenizer.model",
                            "c51fe228b747218891e3facdaeda12957065f4238452c377f38f76d3c2d4c423",
                            26_877,
                        ),
                        (
                            "config.json",
                            "a5d0b02874ba2956558a43a230b74faa71ae4dc491c26b68caf4f6c3cc862dda",
                            3_561,
                        ),
                    ],
                ),
                ..package_defaults()
            },
        ];
        for model in &mut models {
            model.bytes = model.files.iter().map(|file| file.bytes).sum();
        }
        models
    })
}

fn package_defaults() -> ModelPackage {
    ModelPackage {
        id: "",
        name: "",
        description: "",
        languages: &[],
        codes: &[],
        bytes: 0,
        files: Vec::new(),
    }
}

/// Пакет по идентификатору.
pub fn package(id: &str) -> Option<&'static ModelPackage> {
    catalog()
        .iter()
        .find(|package| package.id == id)
        .or_else(|| catalog().first().filter(|_| id.is_empty()))
}

/// Сессия ONNX Runtime с ограничением потоков.
fn session(env: &Environment, path: &Path, threads: usize) -> Result<Session, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("модель");
    if !path.is_file() {
        return Err(format!(
            "Файл {name} не найден. Скачайте модель распознавания в настройках."
        ));
    }
    let loaded = (|| -> ort::Result<Session> {
        Session::builder(env)?
            .with_intra_threads(threads)?
            .with_inter_threads(1)?
            .with_intra_op_spinning(false)?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .commit_from_file(path)
    })();
    loaded.map_err(|error| format!("Не удалось загрузить {name}: {error}"))
}

pub enum Engine {
    Ctc(ctc::CtcEngine),
    Rnnt {
        engine: rnnt::RnntEngine,
        multilingual: bool,
    },
}

impl Engine {
    pub fn load(
        model: &ModelPackage,
        dir: &Path,
        env: &Environment,
        threads: usize,
    ) -> Result<Self, String> {
        match model.id {
            "gigaam-v4-ctc-e2e" => Ok(Engine::Ctc(ctc::CtcEngine::load(dir, env, threads)?)),
            "gigaam-v4-rnnt" => Ok(Engine::Rnnt {
                engine: rnnt::RnntEngine::load(dir, "v4_rnnt", env, threads, false)?,
                multilingual: false,
            }),
            "gigaam-multilingual-v2-rnnt" => Ok(Engine::Rnnt {
                engine: rnnt::RnntEngine::load(dir, "multilingual_v2_rnnt", env, threads, true)?,
                multilingual: true,
            }),
            other => Err(format!("Неизвестная модель распознавания: {other}")),
        }
    }

    /// Возвращает форматированный текст (с пунктуацией и регистром).
    pub fn transcribe(&self, samples: &[f32], language: &str) -> Result<String, String> {
        match self {
            Engine::Ctc(engine) => engine.transcribe(samples),
            Engine::Rnnt {
                engine,
                multilingual,
            } => {
                let language = if *multilingual { language } else { "auto" };
                engine
                    .transcribe(samples, language)
                    .map(|result| result.e2e)
            }
        }
    }

    pub fn languages(&self) -> Vec<String> {
        match self {
            Engine::Ctc(_) => Vec::new(),
            Engine::Rnnt { engine, .. } => engine.languages().to_vec(),
        }
    }

    /// Прогон на тишине, чтобы первый запрос не тратил время на инициализацию.
    pub fn warm_up(&self) {
        let silence = vec![0.0_f32; 16_000];
        let _ = self.transcribe(&silence, "auto");
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub languages: &'static [&'static str],
    pub language_codes: &'static [&'static str],
    pub bytes: u64,
    pub installed: bool,
    pub loaded: bool,
}

struct Loaded {
    id: String,
    engine: Arc<Engine>,
}

pub struct SttManager {
    dir: PathBuf,
    env: Environment,
    loaded: std::sync::Mutex<Option<Loaded>>,
    /// Идущая загрузка и её флаг отмены.
    installing: std::sync::Mutex<Option<Cancel>>,
}

impl SttManager {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("Не удалось создать каталог моделей: {error}"))?;
        let env = ort::init()
            .build()
            .map_err(|error| format!("Не удалось запустить ONNX Runtime: {error}"))?;
        Ok(SttManager {
            dir,
            env,
            loaded: std::sync::Mutex::new(None),
            installing: std::sync::Mutex::new(None),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.dir
    }

    /// Общая сессия ONNX Runtime — её же используют остальные локальные модели.
    pub fn environment(&self) -> Environment {
        self.env.clone()
    }

    pub fn status(&self) -> Vec<ModelStatus> {
        let loaded_id = self.loaded_id();
        catalog()
            .iter()
            .map(|model| ModelStatus {
                id: model.id,
                name: model.name,
                description: model.description,
                languages: model.languages,
                language_codes: model.codes,
                bytes: model.bytes,
                installed: self.is_installed(model),
                loaded: loaded_id.as_deref() == Some(model.id),
            })
            .collect()
    }

    pub fn is_installed(&self, model: &ModelPackage) -> bool {
        model
            .files
            .iter()
            .all(|file| self.dir.join(model.id).join(file.name).is_file())
    }

    /// Скачивает и проверяет все файлы пакета. Уже целые файлы не перекачиваются.
    /// Одна загрузка за раз: пока идёт одна, вторая не начинается.
    pub async fn install(
        &self,
        id: &str,
        on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    ) -> Result<(), String> {
        let Some(model) = catalog().iter().find(|model| model.id == id) else {
            return Err(format!("Неизвестная модель распознавания: {id}"));
        };
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut slot = unlock(&self.installing);
            if slot
                .as_ref()
                .is_some_and(|flag| !flag.load(std::sync::atomic::Ordering::Relaxed))
            {
                return Err(
                    "Другая модель уже скачивается. Дождитесь её или отмените загрузку."
                        .to_string(),
                );
            }
            *slot = Some(Arc::clone(&cancel));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(30))
            .read_timeout(std::time::Duration::from_secs(120))
            .user_agent(concat!("Heards/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| error.to_string())?;
        let result = self
            .install_package(model, &client, on_progress, &cancel)
            .await;
        // Слот освобождается, только если в нём всё ещё эта загрузка.
        let mut slot = unlock(&self.installing);
        if slot.as_ref().is_some_and(|flag| Arc::ptr_eq(flag, &cancel)) {
            *slot = None;
        }
        result
    }

    async fn install_package(
        &self,
        model: &ModelPackage,
        client: &reqwest::Client,
        on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
        cancel: &Cancel,
    ) -> Result<(), String> {
        let dir = self.dir.join(model.id);
        let total: u64 = model.files.iter().map(|file| file.bytes).sum();
        let done_before = std::sync::atomic::AtomicU64::new(0);
        for file in &model.files {
            let before = done_before.load(std::sync::atomic::Ordering::Relaxed);
            let on_file = |progress: DownloadProgress| {
                on_progress(DownloadProgress {
                    received: before + progress.received.min(file.bytes),
                    total: Some(total),
                    finished: false,
                })
            };
            download(
                &client,
                &file.url,
                &dir.join(file.name),
                Some(file.sha256),
                &on_file,
                Some(cancel),
            )
            .await?;
            done_before.store(before + file.bytes, std::sync::atomic::Ordering::Relaxed);
        }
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

    pub fn remove(&self, id: &str) -> Result<(), String> {
        if self.loaded_id().as_deref() == Some(id) {
            self.unload();
        }
        let dir = self.dir.join(id);
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Не удалось удалить модель: {error}")),
        }
    }

    pub fn loaded_id(&self) -> Option<String> {
        unlock(&self.loaded)
            .as_ref()
            .map(|loaded| loaded.id.clone())
    }

    pub fn unload(&self) {
        *unlock(&self.loaded) = None;
    }

    /// Загружает модель в память (долго: секунды) и держит до смены модели.
    pub fn load(&self, id: &str, threads: u8) -> Result<Arc<Engine>, String> {
        let mut loaded = unlock(&self.loaded);
        if let Some(current) = loaded.as_ref().filter(|current| current.id == id) {
            return Ok(Arc::clone(&current.engine));
        }
        let model = catalog()
            .iter()
            .find(|model| model.id == id)
            .ok_or_else(|| format!("Неизвестная модель распознавания: {id}"))?;
        if !self.is_installed(model) {
            return Err("Модель распознавания не скачана. Скачайте её в настройках.".to_string());
        }
        let threads = if threads == 0 {
            default_threads()
        } else {
            threads as usize
        };
        let started = std::time::Instant::now();
        let engine = Arc::new(Engine::load(
            model,
            &self.dir.join(model.id),
            &self.env,
            threads,
        )?);
        engine.warm_up();
        log::info!(
            "модель {} загружена за {:.2} с",
            model.name,
            started.elapsed().as_secs_f64()
        );
        *loaded = Some(Loaded {
            id: id.to_string(),
            engine: Arc::clone(&engine),
        });
        Ok(engine)
    }
}

/// Потоки по умолчанию: половина ядер, не меньше 2 и не больше 6.
pub fn default_threads() -> usize {
    std::thread::available_parallelism()
        .map(|cores| cores.get())
        .unwrap_or(4)
        .div_ceil(2)
        .clamp(2, 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_sha256(value: &str) -> bool {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    /// Опечатка в сумме делает модель нескачиваемой, поэтому формат проверяется на каждой сборке.
    #[test]
    fn catalog_checksums_are_well_formed() {
        for model in catalog() {
            assert!(!model.files.is_empty(), "{}: нет файлов", model.id);
            let total: u64 = model.files.iter().map(|file| file.bytes).sum();
            assert_eq!(
                total, model.bytes,
                "{}: размер пакета не сходится",
                model.id
            );
            assert_eq!(
                model.languages.len(),
                model.codes.len(),
                "{}: языки и коды разной длины",
                model.id
            );
            for file in &model.files {
                assert!(
                    is_sha256(file.sha256),
                    "{}: неверная контрольная сумма {}",
                    model.id,
                    file.name
                );
                assert!(file.bytes > 0, "{}: нулевой размер {}", model.id, file.name);
                assert!(
                    file.url.ends_with(file.name),
                    "{}: ссылка не ведёт на файл {}",
                    model.id,
                    file.name
                );
            }
        }
        let ids: Vec<&str> = catalog().iter().map(|model| model.id).collect();
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(
            ids.len(),
            unique.len(),
            "идентификаторы моделей повторяются"
        );
    }

    #[test]
    fn empty_id_means_first_package() {
        assert_eq!(package("").map(|model| model.id), Some("gigaam-v4-ctc-e2e"));
        assert!(package("no-such-model").is_none());
    }
}
