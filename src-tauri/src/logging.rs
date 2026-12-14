//! Журнал приложения: в файл, а в отладочной сборке ещё и в консоль.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use log::{LevelFilter, Log, Metadata, Record};

struct FileLogger {
    file: Mutex<Option<File>>,
    stderr: bool,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= LevelFilter::Debug
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!(
            "{} [{}] {} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            record.level(),
            record.target(),
            record.args()
        );
        if let Ok(mut file) = self.file.lock() {
            if let Some(file) = file.as_mut() {
                let _ = file.write_all(line.as_bytes());
            }
        }
        if self.stderr {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock() {
            if let Some(file) = file.as_mut() {
                let _ = file.flush();
            }
        }
    }
}

/// Инициализирует журнал. Повторный вызов (например, в тестах) ничего не делает.
pub fn init(log_dir: &Path, stderr: bool) {
    let path: PathBuf = log_dir.join("heards.log");
    let file = fs::create_dir_all(log_dir).ok().and_then(|_| {
        // Слишком разросшийся журнал начинаем заново.
        if fs::metadata(&path)
            .map(|meta| meta.len() > 8 * 1024 * 1024)
            .unwrap_or(false)
        {
            let _ = fs::remove_file(&path);
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()
    });
    let logger = Box::leak(Box::new(FileLogger {
        file: Mutex::new(file),
        stderr,
    }));
    let _ = log::set_logger(logger);
    log::set_max_level(LevelFilter::Debug);
}
