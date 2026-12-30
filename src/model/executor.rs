//! Безопасный запуск системного `curl` без shell-интерпретатора.
//!
//! - Аргумент `-q` всегда передаётся самым первым, чтобы отключить загрузку `.curlrc`.
//! - Секреты и параметры запроса передаются через stdin (`--config -`), а не через argv.
//! - Тело ответа читается потоково с жёстким лимитом `MAX_RESPONSE_BYTES` (20 МиБ).
//! - Заголовки и метрики разделены от тела и stderr через отдельные приватные файлы `0600`,
//!   которые гарантированно удаляются при завершении, отмене или ошибке (`Drop`).

use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use super::prepared_request::{MAX_RESPONSE_BYTES, PreparedRequest, redact_text};
use super::response::{
    ExecutionError, ExecutionErrorKind, HttpResponse, assemble_http_response,
    build_curl_error_message, classify_curl_exit_code, parse_curl_metrics,
};

/// Минимальная версия системного `curl`, необходимая для `%output{...}` в `--write-out`
/// (добавлена в curl 8.3.0), а также `--json` (7.82.0), `%{json}` (7.70.0) и строк config 10 МБ (8.2.0).
pub const MIN_CURL_VERSION: (u32, u32, u32) = (8, 3, 0);

/// Лимит чтения служебного файла заголовков ответа (2 МиБ).
const MAX_HEADERS_BYTES: usize = 2 * 1024 * 1024;
/// Лимит чтения stderr и метрик `curl` (64 КиБ).
const MAX_DIAG_BYTES: usize = 64 * 1024;

type CurlVersion = (u32, u32, u32);
type VersionCache = Mutex<HashMap<PathBuf, CurlVersion>>;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);
static VERIFIED_CURL_VERSIONS: OnceLock<VersionCache> = OnceLock::new();

/// Разбирает первую строку вывода `curl --version` (например `curl 8.18.0 (...)`).
pub fn parse_curl_version(output: &str) -> Option<(u32, u32, u32)> {
    let first_line = output.lines().next()?.trim();
    let rest = first_line.strip_prefix("curl")?.trim_start();
    let version_token = rest.split_whitespace().next()?;
    let mut parts = version_token.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch_raw = parts.next().unwrap_or("0");
    // Отбрасываем возможный суффикс вроде `-DEV` или `+git`.
    let patch_digits: String = patch_raw
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let patch: u32 = if patch_digits.is_empty() {
        0
    } else {
        patch_digits.parse().ok()?
    };
    Some((major, minor, patch))
}

/// Проверяет, что найденная версия `curl` не ниже `MIN_CURL_VERSION`.
pub fn validate_curl_version(version: (u32, u32, u32)) -> Result<(), String> {
    if version >= MIN_CURL_VERSION {
        return Ok(());
    }
    Err(format!(
        "Detected curl {}.{}.{}, but CurlForge requires curl {}.{}.{} or newer (needed for '--write-out %output{{...}}'). Please upgrade curl.",
        version.0, version.1, version.2, MIN_CURL_VERSION.0, MIN_CURL_VERSION.1, MIN_CURL_VERSION.2
    ))
}

/// Проверяет наличие и совместимость бинарного файла `curl` с кешированием успешного результата,
/// чтобы не запускать дополнительный процесс проверки версии при каждом HTTP-запросе.
fn ensure_curl_compatible(
    curl_bin: &Path,
) -> Result<(u32, u32, u32), (ExecutionErrorKind, String)> {
    let cache = VERIFIED_CURL_VERSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(&ver) = guard.get(curl_bin)
    {
        return Ok(ver);
    }

    let output = Command::new(curl_bin)
        .arg("-q")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                (
                    ExecutionErrorKind::MissingCurl,
                    "The system 'curl' executable was not found in PATH. Install curl 8.3.0 or newer to send HTTP requests.".to_string(),
                )
            } else {
                (
                    ExecutionErrorKind::CurlError,
                    format!("Failed to check curl version: {err}"),
                )
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err((
            ExecutionErrorKind::UnsupportedCurlVersion,
            format!(
                "Could not determine curl version (exit {:?}). {}",
                output.status.code(),
                stderr.trim()
            ),
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(version) = parse_curl_version(&stdout) else {
        return Err((
            ExecutionErrorKind::UnsupportedCurlVersion,
            format!(
                "Could not parse curl version from output. CurlForge requires curl {}.{}.{} or newer.",
                MIN_CURL_VERSION.0, MIN_CURL_VERSION.1, MIN_CURL_VERSION.2
            ),
        ));
    };

    if let Err(msg) = validate_curl_version(version) {
        return Err((ExecutionErrorKind::UnsupportedCurlVersion, msg));
    }

    if let Ok(mut guard) = cache.lock() {
        guard.insert(curl_bin.to_path_buf(), version);
    }
    Ok(version)
}

/// Потокобезопасный дескриптор отмены выполняющегося процесса `curl`.
#[derive(Clone, Default)]
pub struct CancellationHandle {
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl CancellationHandle {
    /// Создаёт новый дескриптор отмены.
    pub fn new() -> Self {
        Self::default()
    }

    /// Проверяет, была ли запрошена отмена.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Отменяет выполнение и завершает дочерний процесс `curl`, если он уже запущен.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
    }

    fn set_child(&self, child: Child) -> bool {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(child);
        if self.cancelled.load(Ordering::SeqCst) {
            if let Some(c) = guard.as_mut() {
                let _ = c.kill();
            }
            return false;
        }
        true
    }

    fn try_wait(&self) -> io::Result<Option<std::process::ExitStatus>> {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_mut() {
            Some(c) => c.try_wait(),
            None => Ok(None),
        }
    }

    fn kill_if_running(&self) {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = guard.as_mut() {
            let _ = c.kill();
        }
    }

    fn take_child(&self) -> Option<Child> {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    }
}

/// Приватный временный каталог (`0700`) для файлов заголовков и метрик ответа.
/// Не хранит конфигурацию запроса или пользовательские секреты и удаляется при `Drop`.
struct PrivateTempFiles {
    dir: PathBuf,
    headers_path: PathBuf,
    metrics_path: PathBuf,
}

impl PrivateTempFiles {
    fn create() -> io::Result<Self> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let pid = std::process::id();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("curlforge-{pid}-{seq}"));
        DirBuilder::new().mode(0o700).create(&dir)?;

        let headers_path = dir.join("headers");
        let metrics_path = dir.join("metrics");
        create_private_file(&headers_path)?;
        create_private_file(&metrics_path)?;

        Ok(Self {
            dir,
            headers_path,
            metrics_path,
        })
    }

    fn path_str(path: &Path) -> io::Result<&str> {
        path.to_str().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Temp path is not valid UTF-8.")
        })
    }
}

impl Drop for PrivateTempFiles {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.headers_path);
        let _ = fs::remove_file(&self.metrics_path);
        let _ = fs::remove_dir(&self.dir);
    }
}

fn create_private_file(path: &Path) -> io::Result<()> {
    let _ = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    Ok(())
}

/// Выполняет подготовленный запрос через системный `curl`.
pub fn execute_prepared_request(
    prepared: &PreparedRequest,
    cancel: &CancellationHandle,
) -> Result<HttpResponse, ExecutionError> {
    execute_prepared_request_with_bin(prepared, Path::new("curl"), cancel)
}

/// Выполняет подготовленный запрос через указанный бинарный файл `curl`.
/// Позволяет тестировать сценарий отсутствующего `curl` без изменения `PATH`.
pub fn execute_prepared_request_with_bin(
    prepared: &PreparedRequest,
    curl_bin: &Path,
    cancel: &CancellationHandle,
) -> Result<HttpResponse, ExecutionError> {
    let started = Instant::now();
    let diagnostics: Vec<String> = prepared
        .diagnostics
        .iter()
        .map(|d| redact_text(&d.message, prepared.secret_values()))
        .collect();

    if cancel.is_cancelled() {
        return Err(ExecutionError {
            kind: ExecutionErrorKind::Cancelled,
            message: "The request was cancelled before it started.".to_string(),
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics,
        });
    }

    if let Err((kind, message)) = ensure_curl_compatible(curl_bin) {
        return Err(ExecutionError {
            kind,
            message,
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics,
        });
    }

    let temp = PrivateTempFiles::create().map_err(|err| ExecutionError {
        kind: ExecutionErrorKind::CurlError,
        message: format!("Could not create private temporary buffers: {err}"),
        elapsed: started.elapsed(),
        curl_exit_code: None,
        diagnostics: diagnostics.clone(),
    })?;

    let headers_str =
        PrivateTempFiles::path_str(&temp.headers_path).map_err(|err| ExecutionError {
            kind: ExecutionErrorKind::CurlError,
            message: err.to_string(),
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics: diagnostics.clone(),
        })?;
    let metrics_str =
        PrivateTempFiles::path_str(&temp.metrics_path).map_err(|err| ExecutionError {
            kind: ExecutionErrorKind::CurlError,
            message: err.to_string(),
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics: diagnostics.clone(),
        })?;

    // Для безопасности `-w '%output{...}'` проверяем отсутствие управляющих символов и `{`/`}` в пути.
    if metrics_str.contains('{') || metrics_str.contains('}') {
        return Err(ExecutionError {
            kind: ExecutionErrorKind::CurlError,
            message: "Temporary runtime directory path contains unsupported characters."
                .to_string(),
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics,
        });
    }

    let config_payload = prepared.to_curl_config(headers_str, metrics_str);

    // `-q` обязан быть самым первым аргументом curl, чтобы отключить загрузку `.curlrc`.
    let mut cmd = Command::new(curl_bin);
    cmd.arg("-q")
        .arg("--globoff")
        .arg("--proto")
        .arg(&prepared.proto)
        .arg("--proto-redir")
        .arg(&prepared.proto_redir)
        .arg("--config")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            ExecutionError {
                kind: ExecutionErrorKind::MissingCurl,
                message: "The system 'curl' executable was not found in PATH. Install curl to send HTTP requests.".to_string(),
                elapsed: started.elapsed(),
                curl_exit_code: None,
                diagnostics: diagnostics.clone(),
            }
        } else {
            ExecutionError {
                kind: ExecutionErrorKind::CurlError,
                message: redact_text(
                    &format!("Failed to start curl: {err}"),
                    prepared.secret_values(),
                ),
                elapsed: started.elapsed(),
                curl_exit_code: None,
                diagnostics: diagnostics.clone(),
            }
        }
    })?;

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    if !cancel.set_child(child) {
        if let Some(mut c) = cancel.take_child() {
            let _ = c.wait();
        }
        return Err(ExecutionError {
            kind: ExecutionErrorKind::Cancelled,
            message: "The request was cancelled.".to_string(),
            elapsed: started.elapsed(),
            curl_exit_code: None,
            diagnostics,
        });
    }

    // Пишем конфигурацию в stdin в отдельном потоке, чтобы избежать блокировки при большом теле.
    let writer_handle = stdin.map(|mut pipe| {
        let bytes = config_payload.into_bytes();
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
            let _ = pipe.flush();
        })
    });

    let exceeded_limit = Arc::new(AtomicBool::new(false));
    let cancel_for_stdout = cancel.clone();
    let limit_for_stdout = Arc::clone(&exceeded_limit);

    // Читаем stdout потоково, обрывая процесс сразу при превышении 20 МиБ.
    let stdout_handle = stdout.map(|mut pipe| {
        thread::spawn(move || {
            let mut body = Vec::new();
            let mut buf = [0u8; 64 * 1024];
            loop {
                if cancel_for_stdout.is_cancelled() {
                    break;
                }
                match pipe.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if body.len().saturating_add(n) > MAX_RESPONSE_BYTES {
                            limit_for_stdout.store(true, Ordering::SeqCst);
                            cancel_for_stdout.kill_if_running();
                            break;
                        }
                        body.extend_from_slice(&buf[..n]);
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            body
        })
    });

    let stderr_handle = stderr.map(|pipe| thread::spawn(move || read_capped(pipe, MAX_DIAG_BYTES)));

    // Ждём завершения curl, мгновенно реагируя на отмену и превышение лимита.
    let exit_status = loop {
        match cancel.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(_) => break None,
        }
    };

    if let Some(mut c) = cancel.take_child() {
        let _ = c.wait();
    }
    if let Some(h) = writer_handle {
        let _ = h.join();
    }
    let body = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    let elapsed = started.elapsed();

    if exceeded_limit.load(Ordering::SeqCst) {
        return Err(ExecutionError {
            kind: ExecutionErrorKind::ResponseTooLarge,
            message: build_curl_error_message(
                ExecutionErrorKind::ResponseTooLarge,
                63,
                "",
                prepared.secret_values(),
            ),
            elapsed,
            curl_exit_code: Some(63),
            diagnostics,
        });
    }

    if cancel.is_cancelled() {
        return Err(ExecutionError {
            kind: ExecutionErrorKind::Cancelled,
            message: "The request was cancelled.".to_string(),
            elapsed,
            curl_exit_code: exit_status.and_then(|s| s.code()),
            diagnostics,
        });
    }

    let header_bytes = read_file_capped(&temp.headers_path, MAX_HEADERS_BYTES);
    let metrics_bytes = read_file_capped(&temp.metrics_path, MAX_DIAG_BYTES);
    let metrics = parse_curl_metrics(&String::from_utf8_lossy(&metrics_bytes));
    let exit_code = exit_status
        .and_then(|s| s.code())
        .or(metrics.exitcode)
        .unwrap_or(-1);

    if exit_code == 0 {
        if let Some(resp) = assemble_http_response(
            body,
            &header_bytes,
            &metrics,
            &prepared.url,
            elapsed,
            exit_code,
            diagnostics.clone(),
        ) {
            return Ok(resp);
        }
        return Err(ExecutionError {
            kind: ExecutionErrorKind::CurlError,
            message: "curl completed without returning an HTTP status line.".to_string(),
            elapsed,
            curl_exit_code: Some(exit_code),
            diagnostics,
        });
    }

    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    let detail = if !stderr_text.trim().is_empty() {
        stderr_text.into_owned()
    } else {
        metrics.errormsg.clone().unwrap_or_default()
    };
    let kind = classify_curl_exit_code(exit_code, &detail);
    let message = build_curl_error_message(kind, exit_code, &detail, prepared.secret_values());

    Err(ExecutionError {
        kind,
        message,
        elapsed,
        curl_exit_code: Some(exit_code),
        diagnostics,
    })
}

fn read_capped(mut reader: impl Read, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(out.len());
                if remaining > 0 {
                    out.extend_from_slice(&buf[..n.min(remaining)]);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    out
}

fn read_file_capped(path: &Path, max_bytes: usize) -> Vec<u8> {
    match fs::File::open(path) {
        Ok(file) => read_capped(file, max_bytes),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::prepared_request::prepare_request;
    use std::collections::BTreeMap;

    #[test]
    fn reports_missing_curl_cleanly() {
        let prepared =
            prepare_request("curl 'http://127.0.0.1:1/'", &[], &BTreeMap::new()).unwrap();
        let err = execute_prepared_request_with_bin(
            &prepared,
            Path::new("/nonexistent/curlforge-no-such-curl"),
            &CancellationHandle::new(),
        )
        .expect_err("missing binary should fail");
        assert_eq!(err.kind, ExecutionErrorKind::MissingCurl);
    }

    #[test]
    fn honors_pre_cancelled_handle() {
        let prepared =
            prepare_request("curl 'http://127.0.0.1:1/'", &[], &BTreeMap::new()).unwrap();
        let cancel = CancellationHandle::new();
        cancel.cancel();
        let err = execute_prepared_request(&prepared, &cancel).expect_err("should cancel");
        assert_eq!(err.kind, ExecutionErrorKind::Cancelled);
    }

    #[test]
    fn parses_and_validates_curl_versions() {
        assert_eq!(
            parse_curl_version("curl 8.18.0 (x86_64-redhat-linux-gnu) libcurl/8.18.0"),
            Some((8, 18, 0))
        );
        assert_eq!(parse_curl_version("curl 8.3.0 (linux)"), Some((8, 3, 0)));
        assert_eq!(parse_curl_version("curl 8.4.0-DEV"), Some((8, 4, 0)));
        assert_eq!(parse_curl_version("curl 8.2.1"), Some((8, 2, 1)));
        assert_eq!(parse_curl_version("not curl output"), None);

        assert!(validate_curl_version((8, 3, 0)).is_ok());
        assert!(validate_curl_version((8, 18, 0)).is_ok());
        let old_err = validate_curl_version((8, 2, 1)).expect_err("8.2.1 lacks %output{}");
        assert!(old_err.contains("8.3.0"));
        assert!(old_err.contains("8.2.1"));
    }

    #[test]
    fn rejects_older_curl_binary_with_clear_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("curlforge-old-curl-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let script = dir.join("fake-curl");
        fs::write(
            &script,
            "#!/bin/sh\necho 'curl 7.88.1 (x86_64-pc-linux-gnu)'\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&script, perms).unwrap();

        let prepared =
            prepare_request("curl 'http://127.0.0.1:1/'", &[], &BTreeMap::new()).unwrap();
        let err = execute_prepared_request_with_bin(&prepared, &script, &CancellationHandle::new())
            .expect_err("old curl should fail");
        assert_eq!(err.kind, ExecutionErrorKind::UnsupportedCurlVersion);
        assert!(err.message.contains("7.88.1"));
        assert!(err.message.contains("8.3.0"));

        let _ = fs::remove_file(&script);
        let _ = fs::remove_dir(&dir);
    }
}
