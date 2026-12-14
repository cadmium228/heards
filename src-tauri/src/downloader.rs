//! Скачивание файлов моделей: докачка после обрыва, автоматические повторы
//! и проверка контрольной суммы.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc,
    },
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

/// Прогресс сообщается не чаще, чем раз в этот промежуток.
const REPORT_EVERY: Duration = Duration::from_millis(150);
/// Первая попытка и повторы после обрывов.
const MAX_ATTEMPTS: u32 = 6;
const MAX_BACKOFF: Duration = Duration::from_secs(8);
const READ_BUFFER: usize = 512 * 1024;
const CANCELLED: &str = "Загрузка отменена.";

/// Флаг отмены загрузки.
pub type Cancel = Arc<AtomicBool>;

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub received: u64,
    pub total: Option<u64>,
    pub finished: bool,
}

/// Сбой загрузки.
#[derive(Debug)]
struct Failure {
    message: String,
    /// Стоит ли повторить после паузы: недокачанное сохраняется и докачивается.
    retry: bool,
    /// Сервер отдал файл с неверной контрольной суммой: повторять можно один раз.
    corrupt: bool,
}

impl Failure {
    fn new(message: impl Into<String>, retry: bool) -> Self {
        Failure {
            message: message.into(),
            retry,
            corrupt: false,
        }
    }

    fn corrupted(message: impl Into<String>) -> Self {
        Failure {
            message: message.into(),
            retry: true,
            corrupt: true,
        }
    }
}

fn cancelled(cancel: Option<&Cancel>) -> bool {
    cancel.is_some_and(|flag| flag.load(AtomicOrdering::Relaxed))
}

/// Пауза перед повтором: 1, 2, 4 и затем по 8 секунд.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1_u64 << attempt.saturating_sub(1).min(3)).min(MAX_BACKOFF)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Контрольная сумма и размер файла, если он существует.
fn file_sha256(path: &Path) -> Option<(String, u64)> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let size = hash_reader(&mut file, &mut hasher)?;
    Some((hex(&hasher.finalize()), size))
}

/// Читает до конца в хеш и возвращает количество байт.
fn hash_reader(reader: &mut impl Read, hasher: &mut Sha256) -> Option<u64> {
    let mut buffer = vec![0u8; READ_BUFFER];
    let mut size = 0_u64;
    loop {
        let read = reader.read(&mut buffer).ok()?;
        if read == 0 {
            return Some(size);
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
}

/// Контрольная сумма уже скачанной части и её размер.
fn hash_prefix(path: &Path, hasher: &mut Sha256) -> u64 {
    File::open(path)
        .ok()
        .and_then(|mut file| hash_reader(&mut file, hasher))
        .unwrap_or(0)
}

/// Ошибки соединения без технических подробностей.
fn connection_message(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "Сервер не отвечает.".to_string()
    } else if error.is_connect() {
        "Не удалось подключиться к серверу. Проверьте подключение к интернету.".to_string()
    } else {
        "Соединение прервалось.".to_string()
    }
}

fn check_status(status: reqwest::StatusCode) -> Result<(), Failure> {
    let code = status.as_u16();
    let failure = match code {
        429 => Some(("Сервер ограничивает число запросов (429). Загрузка продолжится через минуту.".to_string(), true)),
        404 | 410 => Some((format!("Файла больше нет на сервере ({code}). Возможно, вышел новый выпуск модели — обновите приложение."), false)),
        401 | 403 => Some((format!("Сервер отказал в доступе ({code})."), false)),
        500..=599 => Some((format!("Сервер временно недоступен ({code})."), true)),
        200..=299 => None,
        _ => Some((format!("Сервер вернул {code}."), false)),
    };
    match failure {
        None => Ok(()),
        Some((message, retry)) => Err(Failure::new(message, retry)),
    }
}

async fn send(
    client: &reqwest::Client,
    url: &str,
    offset: u64,
) -> Result<(reqwest::Response, u64), Failure> {
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|error| Failure::new(connection_message(&error), true))?;
    Ok((response, offset))
}

/// Запрашивает файл с докачкой от `offset`. Если сервер отказывает докачивать
/// уже цельный файл (416), удаляет недокачанный и начинает заново. Возвращает
/// ответ и число байтов, с которого он его продолжает.
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    offset: u64,
) -> Result<(reqwest::Response, u64), Failure> {
    let (mut response, mut from) = send(client, url, offset).await?;
    if response.status().as_u16() == 416 && from > 0 {
        let _ = fs::remove_file(part);
        let (again, restart) = send(client, url, 0).await?;
        response = again;
        from = restart;
    }
    check_status(response.status())?;
    // 206 — сервер продолжает с места обрыва; 200 — отдаёт файл целиком.
    let from = if response.status().as_u16() == 206 {
        from
    } else {
        0
    };
    Ok((response, from))
}

/// Пишет тело ответа в файл, обновляя хеш и прогресс. Возвращает размер файла.
async fn stream_body(
    response: reqwest::Response,
    offset: u64,
    file: &mut File,
    hasher: &mut Sha256,
    on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    cancel: Option<&Cancel>,
) -> Result<u64, Failure> {
    let total = response.content_length().map(|length| length + offset);
    let mut received = offset;
    let mut last_report = Instant::now();
    on_progress(DownloadProgress {
        received,
        total,
        finished: false,
    });

    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancelled(cancel) {
            return Err(Failure::new(CANCELLED, false));
        }
        let chunk = chunk.map_err(|error| {
            log::warn!("загрузка прервалась: {error}");
            Failure::new(connection_message(&error), true)
        })?;
        hasher.update(&chunk);
        received += chunk.len() as u64;
        file.write_all(&chunk)
            .map_err(|error| Failure::new(format!("Не удалось записать файл: {error}"), false))?;
        if last_report.elapsed() >= REPORT_EVERY {
            on_progress(DownloadProgress {
                received,
                total,
                finished: false,
            });
            last_report = Instant::now();
        }
    }
    Ok(received)
}

/// Одна попытка: докачивает недокачанное, проверяет сумму и переносит файл на место.
async fn attempt_download(
    client: &reqwest::Client,
    url: &str,
    part: &Path,
    dest: &Path,
    name: &str,
    sha256: Option<&str>,
    on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    cancel: Option<&Cancel>,
) -> Result<(), Failure> {
    let mut hasher = Sha256::new();
    let resume_from = hash_prefix(part, &mut hasher);
    let (response, offset) = fetch(client, url, part, resume_from).await?;
    if offset != resume_from {
        // Сервер отдал файл целиком — недокачанное не пригодится.
        hasher = Sha256::new();
    }
    let mut file = if offset > 0 {
        fs::OpenOptions::new()
            .append(true)
            .open(part)
            .map_err(|error| {
                Failure::new(
                    format!("{name}: не удалось открыть недокачанный файл: {error}"),
                    false,
                )
            })?
    } else {
        File::create(part).map_err(|error| {
            Failure::new(format!("{name}: не удалось создать файл: {error}"), false)
        })?
    };
    let received = stream_body(
        response,
        offset,
        &mut file,
        &mut hasher,
        on_progress,
        cancel,
    )
    .await?;
    drop(file);

    if let Some(expected) = sha256 {
        let actual = hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(part);
            // Так бывает, если сервер отдал испорченное: один раз качаем заново.
            return Err(Failure::corrupted(format!(
                "{name}: файл скачался с ошибкой, контрольная сумма не совпала (получено {received} байт)."
            )));
        }
    }
    fs::rename(part, dest).map_err(|error| {
        Failure::new(format!("{name}: не удалось сохранить файл: {error}"), false)
    })?;
    on_progress(DownloadProgress {
        received,
        total: Some(received),
        finished: true,
    });
    Ok(())
}

/// Скачивает `url` в `dest`. Готовый файл с верной суммой не трогает,
/// недокачанный `.part` продолжает с места обрыва; после обрыва соединения
/// повторяет сам, до `MAX_ATTEMPTS` попыток.
pub async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    sha256: Option<&str>,
    on_progress: &(dyn Fn(DownloadProgress) + Send + Sync),
    cancel: Option<&Cancel>,
) -> Result<(), String> {
    if cancelled(cancel) {
        return Err(CANCELLED.to_string());
    }
    if let Some(expected) = sha256 {
        if let Some((actual, size)) = file_sha256(dest) {
            if actual.eq_ignore_ascii_case(expected) {
                on_progress(DownloadProgress {
                    received: size,
                    total: Some(size),
                    finished: true,
                });
                return Ok(());
            }
        }
    } else if let Ok(metadata) = fs::metadata(dest) {
        let size = metadata.len();
        on_progress(DownloadProgress {
            received: size,
            total: Some(size),
            finished: true,
        });
        return Ok(());
    }

    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).map_err(|error| format!("Не удалось создать каталог: {error}"))?;
    }
    let part = dest.with_extension("part");
    let name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Файл");

    let mut attempt = 0_u32;
    let mut redownloads = 0_u32;
    loop {
        attempt += 1;
        if cancelled(cancel) {
            return Err(CANCELLED.to_string());
        }
        match attempt_download(client, url, &part, dest, name, sha256, on_progress, cancel).await {
            Ok(()) => return Ok(()),
            Err(failure) => {
                redownloads += u32::from(failure.corrupt);
                let again = failure.retry
                    && attempt < MAX_ATTEMPTS
                    && redownloads <= 1
                    && !cancelled(cancel);
                log::warn!(
                    "{name}: {} (попытка {attempt} из {MAX_ATTEMPTS})",
                    failure.message
                );
                if !again {
                    return Err(if failure.retry {
                        format!("{} Попробуйте ещё раз.", failure.message)
                    } else {
                        failure.message
                    });
                }
                tokio::time::sleep(backoff(attempt)).await;
            }
        }
    }
}

/// Читает тело ответа с ограничением размера.
pub async fn read_limited(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if body.len() + chunk.len() > limit {
            return Err("Ответ сервера слишком большой".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Читает заголовки запроса до пустой строки.
    fn read_request(socket: &mut std::net::TcpStream) -> String {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
        }
        String::from_utf8_lossy(&request).to_string()
    }

    fn local_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn hashes_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            file_sha256(&path),
            Some((
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_string(),
                3
            ))
        );
        assert_eq!(file_sha256(&dir.path().join("missing")), None);
    }

    #[test]
    fn backoff_grows_then_holds() {
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(4));
        assert_eq!(backoff(5), MAX_BACKOFF);
    }

    #[test]
    fn statuses_sort_by_retry() {
        let retry = |code: u16| match check_status(reqwest::StatusCode::from_u16(code).unwrap()) {
            Ok(()) => None,
            Err(failure) => Some(failure.retry),
        };
        assert_eq!(retry(200), None);
        assert_eq!(retry(206), None);
        assert_eq!(retry(429), Some(true));
        assert_eq!(retry(503), Some(true));
        assert_eq!(retry(404), Some(false));
        assert_eq!(retry(403), Some(false));
    }

    #[tokio::test]
    async fn resumes_after_interruption_and_verifies_checksum() {
        // Локальный сервер: первый запрос обрывается на середине, второй отдаёт остаток.
        let body: Vec<u8> = (0..300_000_u32).map(|index| (index % 251) as u8).collect();
        let expected = hex(&Sha256::digest(&body));
        let payload = Arc::new(body);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let serve = {
            let payload = Arc::clone(&payload);
            std::thread::spawn(move || {
                for request_number in 0..2 {
                    let (mut socket, _) = listener.accept().unwrap();
                    let request = read_request(&mut socket);
                    let resume = request
                        .lines()
                        .find_map(|line| line.strip_prefix("range: bytes="))
                        .and_then(|value| value.trim().parse::<usize>().ok());
                    let (start, cut) = match resume {
                        Some(start) => {
                            assert_eq!(
                                request_number, 1,
                                "первый запрос не должен просить докачку"
                            );
                            (start, payload.len())
                        }
                        None => (
                            0,
                            if request_number == 0 {
                                payload.len() / 2
                            } else {
                                payload.len()
                            },
                        ),
                    };
                    let head = format!(
                        "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        if resume.is_some() {
                            "206 Partial Content"
                        } else {
                            "200 OK"
                        },
                        payload.len() - start
                    );
                    socket.write_all(head.as_bytes()).unwrap();
                    socket.write_all(&payload[start..cut]).unwrap();
                    socket.shutdown(std::net::Shutdown::Write).unwrap();
                }
            })
        };

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        download(
            &local_client(),
            &format!("http://{address}/model.bin"),
            &dest,
            Some(&expected),
            &|_| {},
            None,
        )
        .await
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), payload.as_slice());
        assert!(!dest.with_extension("part").exists());
        serve.join().unwrap();
    }

    #[tokio::test]
    async fn keeps_file_when_checksum_never_matches() {
        // Сервер всегда отдаёт не то, что заявлено: двух скачиваний хватает, чтобы сдаться.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let serve = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let _ = read_request(&mut socket);
                let _ = socket.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-length: 3\r\nconnection: close\r\n\r\nabc",
                );
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        let error = download(
            &local_client(),
            &format!("http://{address}/model.bin"),
            &dest,
            Some(&"0".repeat(64)),
            &|_| {},
            None,
        )
        .await
        .unwrap_err();
        assert!(error.contains("контрольная сумма не совпала"), "{error}");
        assert!(error.contains("Попробуйте ещё раз"), "{error}");
        assert!(!dest.exists());
        serve.join().unwrap();
    }

    #[tokio::test]
    async fn honours_cancellation() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = read_request(&mut socket);
            let _ = socket.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-length: 1000\r\nconnection: close\r\n\r\nabc",
            );
        });
        let cancel = Arc::new(AtomicBool::new(true));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        let error = download(
            &local_client(),
            &format!("http://{address}/model.bin"),
            &dest,
            None,
            &|_| {},
            Some(&cancel),
        )
        .await
        .unwrap_err();
        assert_eq!(error, CANCELLED);
        assert!(!dest.exists());
    }
}
