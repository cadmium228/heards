//! Журнал приложения: в файл, а в отладочной сборке ещё и в консоль.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};

use log::{LevelFilter, Log, Metadata, Record};

const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LEVEL: LevelFilter = if cfg!(debug_assertions) {
    LevelFilter::Debug
} else {
    LevelFilter::Warn
};

fn open_log(log_dir: &Path) -> io::Result<File> {
    fs::create_dir_all(log_dir)?;
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(log_dir.join("heards.log"))?;
    prepare_write(&mut file, 0)?;
    Ok(file)
}

fn prepare_write(file: &mut File, bytes: u64) -> io::Result<()> {
    if file.seek(SeekFrom::End(0))? > MAX_LOG_BYTES - bytes {
        file.set_len(0)?;
        file.rewind()?;
    }
    Ok(())
}

fn write_line(file: &mut File, line: &str) -> io::Result<()> {
    let bytes = line.len() as u64;
    if bytes > MAX_LOG_BYTES {
        return Ok(());
    }
    prepare_write(file, bytes)?;
    file.write_all(line.as_bytes())
}

struct FileLogger {
    file: Mutex<Option<File>>,
    stderr: bool,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= MAX_LEVEL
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
                let _ = write_line(file, &line);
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
    let logger = Box::leak(Box::new(FileLogger {
        file: Mutex::new(open_log(log_dir).ok()),
        stderr,
    }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(MAX_LEVEL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_before_a_line_would_exceed_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = open_log(dir.path()).unwrap();
        file.set_len(MAX_LOG_BYTES - 3).unwrap();
        write_line(&mut file, "б\n").unwrap();
        assert_eq!(file.metadata().unwrap().len(), MAX_LOG_BYTES);

        file.set_len(MAX_LOG_BYTES - 2).unwrap();
        write_line(&mut file, "б\n").unwrap();
        write_line(&mut file, "c\n").unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("heards.log")).unwrap(),
            "б\nc\n"
        );
    }

    #[test]
    fn skips_oversized_line_without_erasing_previous_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = open_log(dir.path()).unwrap();
        write_line(&mut file, "ok\n").unwrap();
        write_line(&mut file, &"x".repeat(MAX_LOG_BYTES as usize + 1)).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("heards.log")).unwrap(),
            "ok\n"
        );
    }

    #[test]
    fn resets_oversized_log_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("heards.log");
        File::create(path)
            .unwrap()
            .set_len(MAX_LOG_BYTES + 1)
            .unwrap();
        let file = open_log(dir.path()).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 0);
    }
}
