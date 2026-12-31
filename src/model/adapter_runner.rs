//! Изолированный запуск внешних адаптеров без shell-интерпретатора.
//!
//! - Исполняемый файл запускается напрямую в отдельной группе процессов (`process_group(0)`),
//!   чтобы отмена, тайм-аут и превышение лимита завершали и возможные дочерние процессы адаптера.
//! - Контроль тайм-аута и отмены действует на ВСЁ время выполнения, включая завершение
//!   чтения/записи `stdin`/`stdout`/`stderr` (а не только до выхода основного процесса).
//! - Идентификатор группы процессов (`PGID`) не сбрасывается и основной процесс не жнётся
//!   (`wait()`), пока не завершатся все потоки ввода-вывода или не сработает аварийное завершение
//!   группы, чтобы исключить переиспользование PID и зависание на дочерних процессах.
//! - Не смешивается с HTTP-движком `src/model/executor.rs`.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::adapter_protocol::{
    AdapterConversion, AdapterDomainError, AdapterInput, AdapterManifest, AdapterOutput,
    AdapterStatus, DEFAULT_ADAPTER_TIMEOUT, MAX_ADAPTER_INPUT_BYTES, MAX_ADAPTER_STDERR_BYTES,
    MAX_ADAPTER_STDOUT_BYTES, parse_and_validate_output, resolve_adapter_executable,
};

/// POSIX-сигнал принудительного завершения группы процессов на Linux.
const SIGKILL: i32 = 9;
/// Размер порции потокового чтения stdout/stderr.
const READ_CHUNK_BYTES: usize = 8192;
/// Пауза ожидания событий I/O и проверки отмены во время активного выполнения.
const ACTIVE_WAIT_POLL: Duration = Duration::from_millis(15);
/// Максимальное время ожидания завершения I/O-потоков после отправки `SIGKILL` группе процессов.
/// Защищает от вечной блокировки, если дочерний процесс отделился через `setsid()`.
const POST_KILL_DRAIN_TIMEOUT: Duration = Duration::from_millis(300);

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Ограничения ресурсов для одного запуска адаптера.
#[derive(Debug, Clone, Copy)]
pub struct AdapterLimits {
    pub max_input_bytes: usize,
    pub max_stdout_bytes: usize,
    pub max_stderr_bytes: usize,
    pub timeout: Duration,
}

impl Default for AdapterLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_ADAPTER_INPUT_BYTES,
            max_stdout_bytes: MAX_ADAPTER_STDOUT_BYTES,
            max_stderr_bytes: MAX_ADAPTER_STDERR_BYTES,
            timeout: DEFAULT_ADAPTER_TIMEOUT,
        }
    }
}

/// Классифицированная ошибка выполнения адаптера (без необработанного дампа stderr или секретов).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterRunError {
    InputTooLarge {
        actual: usize,
        limit: usize,
    },
    InvalidManifest(String),
    ExecutableMissing(String),
    NotExecutable(String),
    SpawnFailed(String),
    WriteFailed(String),
    StdoutTooLarge {
        limit: usize,
    },
    StderrTooLarge {
        limit: usize,
    },
    Timeout {
        timeout: Duration,
    },
    Cancelled,
    NonZeroExit {
        code: Option<i32>,
    },
    ProtocolError(String),
    DomainError {
        error: AdapterDomainError,
        warnings: Vec<String>,
    },
    IoError(String),
}

impl AdapterRunError {
    /// Короткое понятное сообщение для интерфейса.
    pub fn user_message(&self) -> String {
        match self {
            Self::InputTooLarge { actual, limit } => format!(
                "Input data is too large ({actual} bytes). Maximum allowed size is {limit} bytes."
            ),
            Self::InvalidManifest(msg)
            | Self::ExecutableMissing(msg)
            | Self::NotExecutable(msg) => msg.clone(),
            Self::SpawnFailed(msg) => format!("Failed to start adapter process: {msg}"),
            Self::WriteFailed(msg) => format!("Failed to send input data to adapter: {msg}"),
            Self::StdoutTooLarge { limit } => format!(
                "Adapter output exceeded the maximum allowed size ({limit} bytes) and was terminated."
            ),
            Self::StderrTooLarge { limit } => format!(
                "Adapter error stream exceeded the maximum allowed size ({limit} bytes) and was terminated."
            ),
            Self::Timeout { timeout } => format!(
                "Adapter timed out after {} seconds and was terminated.",
                timeout.as_secs()
            ),
            Self::Cancelled => "Conversion was cancelled.".to_string(),
            Self::NonZeroExit { code } => match code {
                Some(c) => format!("Adapter exited with non-zero status code {c}."),
                None => "Adapter was terminated by a signal.".to_string(),
            },
            Self::ProtocolError(msg) => format!("Adapter protocol error: {msg}"),
            Self::DomainError { error, .. } => format!("{} ({})", error.message, error.code),
            Self::IoError(msg) => format!("Adapter I/O error: {msg}"),
        }
    }
}

impl fmt::Display for AdapterRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message())
    }
}

impl std::error::Error for AdapterRunError {}

/// Потокобезопасный дескриптор отмены запуска адаптера.
#[derive(Clone, Default)]
pub struct AdapterCancellationHandle {
    cancelled: Arc<AtomicBool>,
    /// PID/PGID активного дочернего процесса (`0`, если процесс ещё не запущен или уже сжат `wait()`).
    active_pgid: Arc<AtomicU32>,
    kill_lock: Arc<Mutex<()>>,
}

impl AdapterCancellationHandle {
    /// Создаёт новый дескриптор отмены.
    pub fn new() -> Self {
        Self::default()
    }

    /// Возвращает `true`, если отмена уже запрошена.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Запрашивает отмену и принудительно завершает группу процессов адаптера.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.kill_active_group();
    }

    fn register_pgid(&self, pid: u32) -> bool {
        let _guard = self.kill_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.active_pgid.store(pid, Ordering::SeqCst);
        if self.cancelled.load(Ordering::SeqCst) {
            send_sigkill_process_group(pid);
            return false;
        }
        true
    }

    fn kill_active_group(&self) {
        let _guard = self.kill_lock.lock().unwrap_or_else(|e| e.into_inner());
        let pgid = self.active_pgid.load(Ordering::SeqCst);
        if pgid != 0 {
            send_sigkill_process_group(pgid);
        }
    }

    fn clear_pgid(&self) {
        // Сбрасываем PGID под тем же мьютексом ДО вызова `wait()`, чтобы исключить сигнал по переиспользованному PID.
        let _guard = self.kill_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.active_pgid.store(0, Ordering::SeqCst);
    }
}

fn send_sigkill_process_group(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    // SAFETY: отрицательный PID отправляет SIGKILL всей группе процессов адаптера,
    // созданной через `process_group(0)`. Вызов защищён `kill_lock` до `child.wait()`.
    unsafe {
        let _ = kill(-(pgid as i32), SIGKILL);
    }
}

/// Результат потокового чтения одного из выходных потоков процесса.
struct StreamReadOutcome {
    bytes: Vec<u8>,
    overflowed: bool,
    io_error: Option<String>,
}

/// Сообщение о завершении одного из трёх независимых потоков ввода-вывода.
enum IoEvent {
    Stdin(Option<String>),
    Stdout(StreamReadOutcome),
    Stderr(StreamReadOutcome),
}

/// Выполняет один запуск адаптера с проверкой манифеста, ограничением I/O, тайм-аутом и отменой.
///
/// Тайм-аут и отмена действуют вплоть до завершения чтения/записи всех каналов (включая случай,
/// когда основной процесс завершился, но дочерний процесс продолжает удерживать stdout/stderr).
pub fn run_adapter(
    adapter_dir: &Path,
    manifest: &AdapterManifest,
    input: &AdapterInput,
    limits: AdapterLimits,
    cancel: &AdapterCancellationHandle,
) -> Result<AdapterConversion, AdapterRunError> {
    if cancel.is_cancelled() {
        return Err(AdapterRunError::Cancelled);
    }

    let input_bytes = input
        .to_json_bytes(limits.max_input_bytes)
        .map_err(|actual| AdapterRunError::InputTooLarge {
            actual,
            limit: limits.max_input_bytes,
        })?;

    let executable = match resolve_adapter_executable(adapter_dir, &manifest.command) {
        Ok(path) => path,
        Err(AdapterStatus::InvalidManifest(msg)) => {
            return Err(AdapterRunError::InvalidManifest(msg));
        }
        Err(AdapterStatus::ExecutableMissing(msg)) => {
            return Err(AdapterRunError::ExecutableMissing(msg));
        }
        Err(AdapterStatus::NotExecutable(msg)) => return Err(AdapterRunError::NotExecutable(msg)),
        Err(AdapterStatus::UnsupportedProtocol { found, supported }) => {
            return Err(AdapterRunError::InvalidManifest(format!(
                "Protocol version {found} is not supported (expected {supported})."
            )));
        }
        Err(AdapterStatus::Ready) => unreachable!(),
    };

    if cancel.is_cancelled() {
        return Err(AdapterRunError::Cancelled);
    }

    let mut cmd = Command::new(&executable);
    cmd.args(&manifest.args)
        .current_dir(adapter_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Выделенная группа процессов гарантирует завершение дочерних процессов при отмене/тайм-ауте.
        .process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy => {
            // На Linux при многопоточном `fork()` соседний поток может кратковременно удерживать
            // дескриптор записи свежесозданного скрипта до `execve()` (ETXTBSY).
            thread::sleep(Duration::from_millis(20));
            cmd.spawn()
                .map_err(|e| AdapterRunError::SpawnFailed(e.to_string()))?
        }
        Err(err) => return Err(AdapterRunError::SpawnFailed(err.to_string())),
    };

    let pid = child.id();
    let keep_running = cancel.register_pgid(pid);

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let abort_io = Arc::new(AtomicBool::new(!keep_running));
    let stdout_overflow = Arc::new(AtomicBool::new(false));
    let stderr_overflow = Arc::new(AtomicBool::new(false));
    let (io_tx, io_rx) = mpsc::channel::<IoEvent>();

    let tx_in = io_tx.clone();
    if let Err(err) = thread::Builder::new()
        .name("curlforge-adapter-stdin".into())
        .spawn(move || {
            let outcome = (|| -> Option<String> {
                let mut pipe = stdin?;
                let result = pipe.write_all(&input_bytes);
                // Закрываем stdin сразу после отправки, чтобы адаптер получил EOF.
                drop(pipe);
                match result {
                    Ok(()) => None,
                    Err(err) if err.kind() == io::ErrorKind::BrokenPipe => None,
                    Err(err) => Some(err.to_string()),
                }
            })();
            let _ = tx_in.send(IoEvent::Stdin(outcome));
        })
    {
        cleanup_child_early(&mut child, cancel);
        return Err(AdapterRunError::IoError(err.to_string()));
    }

    let out_abort = Arc::clone(&abort_io);
    let out_flag = Arc::clone(&stdout_overflow);
    let out_cancel = cancel.clone();
    let max_stdout = limits.max_stdout_bytes;
    let tx_out = io_tx.clone();
    if let Err(err) = thread::Builder::new()
        .name("curlforge-adapter-stdout".into())
        .spawn(move || {
            let outcome = match stdout {
                Some(pipe) => read_bounded(pipe, max_stdout, &out_abort, &out_flag, &out_cancel),
                None => StreamReadOutcome {
                    bytes: Vec::new(),
                    overflowed: false,
                    io_error: Some("Missing stdout pipe.".to_string()),
                },
            };
            let _ = tx_out.send(IoEvent::Stdout(outcome));
        })
    {
        abort_io.store(true, Ordering::SeqCst);
        cleanup_child_early(&mut child, cancel);
        return Err(AdapterRunError::IoError(err.to_string()));
    }

    let err_abort = Arc::clone(&abort_io);
    let err_flag = Arc::clone(&stderr_overflow);
    let err_cancel = cancel.clone();
    let max_stderr = limits.max_stderr_bytes;
    let tx_err = io_tx;
    if let Err(err) = thread::Builder::new()
        .name("curlforge-adapter-stderr".into())
        .spawn(move || {
            let outcome = match stderr {
                Some(pipe) => read_bounded(pipe, max_stderr, &err_abort, &err_flag, &err_cancel),
                None => StreamReadOutcome {
                    bytes: Vec::new(),
                    overflowed: false,
                    io_error: Some("Missing stderr pipe.".to_string()),
                },
            };
            let _ = tx_err.send(IoEvent::Stderr(outcome));
        })
    {
        abort_io.store(true, Ordering::SeqCst);
        cleanup_child_early(&mut child, cancel);
        return Err(AdapterRunError::IoError(err.to_string()));
    }

    let started = Instant::now();
    let mut stdin_done = false;
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut write_err: Option<String> = None;
    let mut stdout_out: Option<StreamReadOutcome> = None;
    let mut stderr_out: Option<StreamReadOutcome> = None;

    let mut aborted = !keep_running;
    let mut cancelled = !keep_running;
    let mut timed_out = false;
    let mut exit_status: Option<io::Result<ExitStatus>> = None;
    let mut drain_deadline: Option<Instant> = if aborted {
        Some(Instant::now() + POST_KILL_DRAIN_TIMEOUT)
    } else {
        None
    };

    // Основной цикл держит PGID активным и не вызывает `wait()` до закрытия всех каналов
    // либо срабатывания отмены/тайм-аута/переполнения.
    loop {
        while let Ok(ev) = io_rx.try_recv() {
            record_io_event(
                ev,
                &mut stdin_done,
                &mut stdout_done,
                &mut stderr_done,
                &mut write_err,
                &mut stdout_out,
                &mut stderr_out,
            );
        }

        let all_io_done = stdin_done && stdout_done && stderr_done;

        if !aborted {
            if cancel.is_cancelled() {
                cancelled = true;
                aborted = true;
                abort_io.store(true, Ordering::SeqCst);
                cancel.kill_active_group();
                let _ = child.kill();
                drain_deadline = Some(Instant::now() + POST_KILL_DRAIN_TIMEOUT);
            } else if stdout_overflow.load(Ordering::SeqCst)
                || stderr_overflow.load(Ordering::SeqCst)
            {
                aborted = true;
                abort_io.store(true, Ordering::SeqCst);
                cancel.kill_active_group();
                let _ = child.kill();
                drain_deadline = Some(Instant::now() + POST_KILL_DRAIN_TIMEOUT);
            } else if started.elapsed() >= limits.timeout {
                timed_out = true;
                aborted = true;
                abort_io.store(true, Ordering::SeqCst);
                cancel.kill_active_group();
                let _ = child.kill();
                drain_deadline = Some(Instant::now() + POST_KILL_DRAIN_TIMEOUT);
            }
        }

        if all_io_done {
            if aborted {
                // Дожимаем основной процесс после убийства группы и сбрасываем PGID до `wait()`.
                cancel.clear_pgid();
                exit_status = Some(child.wait());
                break;
            }
            if exit_status.is_none() {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        // Все потоки уже завершились и основной процесс вышел: чистим возможные
                        // фоновые потомки в той же группе (если они закрыли stdio и остались жить).
                        cancel.kill_active_group();
                        cancel.clear_pgid();
                        exit_status = Some(Ok(st));
                        break;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        cancel.kill_active_group();
                        cancel.clear_pgid();
                        exit_status = Some(Err(err));
                        break;
                    }
                }
            }
        }

        if aborted
            && let Some(deadline) = drain_deadline
            && Instant::now() >= deadline
        {
            // Процесс мог отделиться в новую сессию (`setsid`) и удерживать канал: не зависаем вечно.
            cancel.clear_pgid();
            exit_status = Some(child.wait());
            break;
        }

        let wait_slice = if let Some(deadline) = drain_deadline {
            deadline
                .saturating_duration_since(Instant::now())
                .min(ACTIVE_WAIT_POLL)
        } else {
            limits
                .timeout
                .saturating_sub(started.elapsed())
                .min(ACTIVE_WAIT_POLL)
        };
        if let Ok(ev) = io_rx.recv_timeout(wait_slice.max(Duration::from_millis(1))) {
            record_io_event(
                ev,
                &mut stdin_done,
                &mut stdout_done,
                &mut stderr_done,
                &mut write_err,
                &mut stdout_out,
                &mut stderr_out,
            );
        }
    }

    if cancelled || cancel.is_cancelled() {
        return Err(AdapterRunError::Cancelled);
    }
    if stdout_overflow.load(Ordering::SeqCst) || stdout_out.as_ref().is_some_and(|o| o.overflowed) {
        return Err(AdapterRunError::StdoutTooLarge {
            limit: limits.max_stdout_bytes,
        });
    }
    if stderr_overflow.load(Ordering::SeqCst) || stderr_out.as_ref().is_some_and(|o| o.overflowed) {
        return Err(AdapterRunError::StderrTooLarge {
            limit: limits.max_stderr_bytes,
        });
    }
    if timed_out {
        return Err(AdapterRunError::Timeout {
            timeout: limits.timeout,
        });
    }

    let status = exit_status
        .unwrap_or_else(|| child.wait())
        .map_err(|err| AdapterRunError::IoError(err.to_string()))?;
    if !status.success() {
        return Err(AdapterRunError::NonZeroExit {
            code: status.code(),
        });
    }
    if let Some(msg) = write_err {
        return Err(AdapterRunError::WriteFailed(msg));
    }
    let Some(stdout_res) = stdout_out else {
        return Err(AdapterRunError::IoError(
            "Adapter stdout stream did not finish cleanly.".to_string(),
        ));
    };
    if let Some(msg) = stdout_res.io_error {
        return Err(AdapterRunError::IoError(msg));
    }
    if let Some(stderr_res) = stderr_out
        && let Some(msg) = stderr_res.io_error
    {
        return Err(AdapterRunError::IoError(msg));
    }

    match parse_and_validate_output(&stdout_res.bytes) {
        Ok(AdapterOutput::Success(conversion)) => Ok(conversion),
        Ok(AdapterOutput::Error { error, warnings }) => {
            Err(AdapterRunError::DomainError { error, warnings })
        }
        Err(msg) => Err(AdapterRunError::ProtocolError(msg)),
    }
}

fn record_io_event(
    ev: IoEvent,
    stdin_done: &mut bool,
    stdout_done: &mut bool,
    stderr_done: &mut bool,
    write_err: &mut Option<String>,
    stdout_out: &mut Option<StreamReadOutcome>,
    stderr_out: &mut Option<StreamReadOutcome>,
) {
    match ev {
        IoEvent::Stdin(err) => {
            *stdin_done = true;
            *write_err = err;
        }
        IoEvent::Stdout(out) => {
            *stdout_done = true;
            *stdout_out = Some(out);
        }
        IoEvent::Stderr(out) => {
            *stderr_done = true;
            *stderr_out = Some(out);
        }
    }
}

fn cleanup_child_early(child: &mut Child, cancel: &AdapterCancellationHandle) {
    cancel.kill_active_group();
    let _ = child.kill();
    cancel.clear_pgid();
    let _ = child.wait();
}

/// Читает поток частями, жёстко останавливаясь при превышении `limit` байт.
fn read_bounded<R: Read>(
    mut reader: R,
    limit: usize,
    abort_io: &AtomicBool,
    overflow_flag: &AtomicBool,
    cancel: &AdapterCancellationHandle,
) -> StreamReadOutcome {
    let mut buf = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        if abort_io.load(Ordering::SeqCst) {
            return StreamReadOutcome {
                bytes: buf,
                overflowed: overflow_flag.load(Ordering::SeqCst),
                io_error: None,
            };
        }
        match reader.read(&mut chunk) {
            Ok(0) => {
                return StreamReadOutcome {
                    bytes: buf,
                    overflowed: false,
                    io_error: None,
                };
            }
            Ok(n) => {
                if buf.len().saturating_add(n) > limit {
                    overflow_flag.store(true, Ordering::SeqCst);
                    abort_io.store(true, Ordering::SeqCst);
                    cancel.kill_active_group();
                    return StreamReadOutcome {
                        bytes: Vec::new(),
                        overflowed: true,
                        io_error: None,
                    };
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return StreamReadOutcome {
                    bytes: buf,
                    overflowed: false,
                    io_error: Some(err.to_string()),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;
    use crate::model::adapter_protocol::parse_manifest_json;

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("curlforge-test-{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_script(dir: &Path, name: &str, body: &str, executable: bool) -> AdapterManifest {
        let path = dir.join(name);
        fs::write(&path, body).expect("write script");
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod");
        let manifest_json = format!(
            r#"{{
                "id": "test-adapter",
                "name": "Test Adapter",
                "version": "1.0.0",
                "protocol_version": 1,
                "command": "./{name}"
            }}"#
        );
        parse_manifest_json(&manifest_json).expect("manifest")
    }

    /// Запускает замыкание в отдельном потоке с жёстким лимитом времени, чтобы тест никогда не завис.
    fn run_with_watchdog<T: Send + 'static>(
        limit: Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(limit)
            .expect("regression test timed out (hang detected)")
    }

    fn wait_pid_dead(pid: i32, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            // SAFETY: сигнал 0 только проверяет существование процесса.
            if unsafe { kill(pid, 0) } != 0 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn runs_successful_adapter_and_returns_validated_conversion() {
        let dir = make_temp_dir("ok");
        let manifest = write_script(
            &dir,
            "ok.py",
            r#"#!/usr/bin/env python3
import json, sys
msg = json.load(sys.stdin)
assert msg["protocol_version"] == 1
assert "hello" in msg["input"]["content"]
print(json.dumps({
    "protocol_version": 1,
    "status": "success",
    "request": {
        "name": "Demo",
        "curl": "curl -G 'https://example.com/api' --data-urlencode 'id={{item_id}}'",
        "variables": [{"name": "item_id", "type": "number", "value": "42"}]
    },
    "warnings": []
}))
"#,
            true,
        );
        let conv = run_adapter(
            &dir,
            &manifest,
            &AdapterInput::new("text", "hello world"),
            AdapterLimits::default(),
            &AdapterCancellationHandle::new(),
        )
        .expect("run ok");
        assert_eq!(conv.name, "Demo");
        assert_eq!(conv.variables.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn distinguishes_domain_error_from_process_failure() {
        let dir = make_temp_dir("domain-err");
        let manifest = write_script(
            &dir,
            "domain.py",
            r#"#!/usr/bin/env python3
import json, sys
_ = sys.stdin.read()
print(json.dumps({
    "protocol_version": 1,
    "status": "error",
    "error": {"code": "unsupported_provider", "message": "Provider is not supported."},
    "warnings": ["hint"]
}))
"#,
            true,
        );
        let err = run_adapter(
            &dir,
            &manifest,
            &AdapterInput::new("json", "{}"),
            AdapterLimits::default(),
            &AdapterCancellationHandle::new(),
        )
        .unwrap_err();
        assert!(
            matches!(
                &err,
                AdapterRunError::DomainError {
                    error: AdapterDomainError { code, .. },
                    warnings
                } if code == "unsupported_provider" && warnings == &vec!["hint".to_string()]
            ),
            "unexpected error: {err:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_missing_non_executable_and_nonzero_exit() {
        let dir = make_temp_dir("exec-errs");
        let missing_manifest = parse_manifest_json(
            r#"{"id":"x","name":"X","version":"1","protocol_version":1,"command":"./nope"}"#,
        )
        .unwrap();
        assert!(matches!(
            run_adapter(
                &dir,
                &missing_manifest,
                &AdapterInput::new("text", ""),
                AdapterLimits::default(),
                &AdapterCancellationHandle::new()
            ),
            Err(AdapterRunError::ExecutableMissing(_))
        ));

        let no_exec = write_script(&dir, "noexec.sh", "#!/bin/sh\n", false);
        assert!(matches!(
            run_adapter(
                &dir,
                &no_exec,
                &AdapterInput::new("text", ""),
                AdapterLimits::default(),
                &AdapterCancellationHandle::new()
            ),
            Err(AdapterRunError::NotExecutable(_))
        ));

        let fail_script = write_script(
            &dir,
            "fail.py",
            "#!/usr/bin/env python3\nimport sys\nsys.stderr.write('secret-stderr-detail')\nsys.exit(7)\n",
            true,
        );
        let err = run_adapter(
            &dir,
            &fail_script,
            &AdapterInput::new("text", ""),
            AdapterLimits::default(),
            &AdapterCancellationHandle::new(),
        )
        .unwrap_err();
        assert_eq!(err, AdapterRunError::NonZeroExit { code: Some(7) });
        assert!(!err.user_message().contains("secret-stderr-detail"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_input_stdout_and_stderr_limits_without_deadlock() {
        let dir = make_temp_dir("limits");
        let small = AdapterLimits {
            max_input_bytes: 128,
            max_stdout_bytes: 4096,
            max_stderr_bytes: 2048,
            timeout: Duration::from_secs(5),
        };

        let ok = write_script(&dir, "noop.py", "#!/usr/bin/env python3\n", true);
        assert!(matches!(
            run_adapter(
                &dir,
                &ok,
                &AdapterInput::new("text", "x".repeat(300)),
                small,
                &AdapterCancellationHandle::new()
            ),
            Err(AdapterRunError::InputTooLarge { .. })
        ));

        let big_out = write_script(
            &dir,
            "bigout.py",
            "#!/usr/bin/env python3\nimport sys\n_ = sys.stdin.read()\nsys.stdout.write('a' * 100000)\n",
            true,
        );
        assert!(matches!(
            run_adapter(
                &dir,
                &big_out,
                &AdapterInput::new("text", "ok"),
                small,
                &AdapterCancellationHandle::new()
            ),
            Err(AdapterRunError::StdoutTooLarge { limit: 4096 })
        ));

        let big_err = write_script(
            &dir,
            "bigerr.py",
            "#!/usr/bin/env python3\nimport sys\n_ = sys.stdin.read()\nsys.stderr.write('e' * 100000)\n",
            true,
        );
        assert!(matches!(
            run_adapter(
                &dir,
                &big_err,
                &AdapterInput::new("text", "ok"),
                small,
                &AdapterCancellationHandle::new()
            ),
            Err(AdapterRunError::StderrTooLarge { limit: 2048 })
        ));

        // Одновременная запись больших данных в stdout и stderr в пределах лимита не блокируется.
        let both = write_script(
            &dir,
            "both.py",
            r#"#!/usr/bin/env python3
import json, sys
_ = sys.stdin.read()
sys.stderr.write('w' * 200000)
sys.stderr.flush()
pad = 'p' * 200000
print(json.dumps({
    "protocol_version": 1,
    "status": "success",
    "request": {"name": "Both", "curl": "curl 'https://example.com/'", "variables": []},
    "warnings": [pad[:100]]
}))
"#,
            true,
        );
        let res = run_adapter(
            &dir,
            &both,
            &AdapterInput::new("text", "big"),
            AdapterLimits::default(),
            &AdapterCancellationHandle::new(),
        );
        assert!(res.is_ok(), "unexpected error: {res:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn times_out_and_kills_child_holding_stdout_or_stderr_after_parent_exits() {
        for stream in ["stdout", "stderr"] {
            let dir = make_temp_dir(&format!("hold-{stream}"));
            let pid_file = dir.join("child.pid");
            let script_body = format!(
                r#"#!/usr/bin/env python3
import subprocess, sys
# Основной процесс завершается сразу, но дочерний наследует {stream} и держит канал открытым.
kw = {{"close_fds": False, "stdin": subprocess.DEVNULL}}
if {stream:?} == "stdout":
    kw["stderr"] = subprocess.DEVNULL
else:
    kw["stdout"] = subprocess.DEVNULL
p = subprocess.Popen(["sleep", "30"], **kw)
with open({:?}, "w") as f:
    f.write(str(p.pid))
sys.exit(0)
"#,
                pid_file.to_string_lossy()
            );
            let manifest = write_script(&dir, "hold.py", &script_body, true);
            let dir_run = dir.clone();

            let err = run_with_watchdog(Duration::from_secs(4), move || {
                run_adapter(
                    &dir_run,
                    &manifest,
                    &AdapterInput::new("text", "hi"),
                    AdapterLimits {
                        timeout: Duration::from_millis(300),
                        ..AdapterLimits::default()
                    },
                    &AdapterCancellationHandle::new(),
                )
                .unwrap_err()
            });
            assert!(
                matches!(err, AdapterRunError::Timeout { .. }),
                "{stream}: expected Timeout, got {err:?}"
            );
            if let Ok(pid_str) = fs::read_to_string(&pid_file)
                && let Ok(pid) = pid_str.trim().parse::<i32>()
            {
                assert!(
                    wait_pid_dead(pid, Duration::from_secs(1)),
                    "{stream}: child {pid} was not killed"
                );
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn times_out_when_adapter_ignores_large_stdin() {
        let dir = make_temp_dir("ignore-stdin");
        let manifest = write_script(
            &dir,
            "nostdin.py",
            "#!/usr/bin/env python3\nimport time\ntime.sleep(30)\n",
            true,
        );
        let dir_run = dir.clone();
        // 256 КиБ превышает размер буфера pipe на Linux (64 КиБ) и блокирует поток записи.
        let large_input = AdapterInput::new("text", "x".repeat(256 * 1024));
        let err = run_with_watchdog(Duration::from_secs(4), move || {
            run_adapter(
                &dir_run,
                &manifest,
                &large_input,
                AdapterLimits {
                    timeout: Duration::from_millis(250),
                    ..AdapterLimits::default()
                },
                &AdapterCancellationHandle::new(),
            )
            .unwrap_err()
        });
        assert!(
            matches!(err, AdapterRunError::Timeout { .. }),
            "got {err:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancels_child_holding_stdout_after_main_process_exits() {
        let dir = make_temp_dir("cancel-after-main");
        let pid_file = dir.join("child.pid");
        let manifest = write_script(
            &dir,
            "orphan.py",
            &format!(
                r#"#!/usr/bin/env python3
import subprocess, sys
p = subprocess.Popen(["sleep", "30"], close_fds=False, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
with open({:?}, "w") as f:
    f.write(str(p.pid))
sys.exit(0)
"#,
                pid_file.to_string_lossy()
            ),
            true,
        );
        let cancel = AdapterCancellationHandle::new();
        let cancel_bg = cancel.clone();
        let pid_wait = pid_file.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !pid_wait.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            thread::sleep(Duration::from_millis(120));
            cancel_bg.cancel();
        });

        let dir_run = dir.clone();
        let err = run_with_watchdog(Duration::from_secs(4), move || {
            run_adapter(
                &dir_run,
                &manifest,
                &AdapterInput::new("text", ""),
                AdapterLimits {
                    timeout: Duration::from_secs(5),
                    ..AdapterLimits::default()
                },
                &cancel,
            )
            .unwrap_err()
        });
        assert_eq!(err, AdapterRunError::Cancelled);
        if let Ok(pid_str) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid_str.trim().parse::<i32>()
        {
            assert!(
                wait_pid_dead(pid, Duration::from_secs(1)),
                "child {pid} must be terminated on cancel"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_stdout_limit_when_child_floods_pipe_after_parent_exits() {
        let dir = make_temp_dir("child-overflow");
        let manifest = write_script(
            &dir,
            "flood.py",
            r#"#!/usr/bin/env python3
import subprocess, sys
subprocess.Popen(
    ["python3", "-c", "import sys; sys.stdout.write('z' * 500000); sys.stdout.flush()"],
    close_fds=False,
    stdin=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
)
sys.exit(0)
"#,
            true,
        );
        let dir_run = dir.clone();
        let err = run_with_watchdog(Duration::from_secs(4), move || {
            run_adapter(
                &dir_run,
                &manifest,
                &AdapterInput::new("text", ""),
                AdapterLimits {
                    max_stdout_bytes: 2048,
                    timeout: Duration::from_secs(5),
                    ..AdapterLimits::default()
                },
                &AdapterCancellationHandle::new(),
            )
            .unwrap_err()
        });
        assert!(
            matches!(err, AdapterRunError::StdoutTooLarge { limit: 2048 }),
            "got {err:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_timeout_and_cancellation_and_kills_child_group() {
        let dir = make_temp_dir("cancel");
        let pid_file = dir.join("child.pid");
        let sleep_script = write_script(
            &dir,
            "sleep.py",
            &format!(
                r#"#!/usr/bin/env python3
import subprocess, time
p = subprocess.Popen(["sleep", "30"])
with open({:?}, "w") as f:
    f.write(str(p.pid))
time.sleep(30)
"#,
                pid_file.to_string_lossy()
            ),
            true,
        );

        let err = run_adapter(
            &dir,
            &sleep_script,
            &AdapterInput::new("text", ""),
            AdapterLimits {
                timeout: Duration::from_millis(250),
                ..AdapterLimits::default()
            },
            &AdapterCancellationHandle::new(),
        )
        .unwrap_err();
        assert!(matches!(err, AdapterRunError::Timeout { .. }));

        if let Ok(pid_str) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid_str.trim().parse::<i32>()
        {
            assert!(
                wait_pid_dead(pid, Duration::from_secs(1)),
                "orphan child process {pid} should be terminated"
            );
        }

        let handle = AdapterCancellationHandle::new();
        let handle_bg = handle.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            handle_bg.cancel();
        });
        let err = run_adapter(
            &dir,
            &sleep_script,
            &AdapterInput::new("text", ""),
            AdapterLimits::default(),
            &handle,
        )
        .unwrap_err();
        assert_eq!(err, AdapterRunError::Cancelled);
        let _ = fs::remove_dir_all(&dir);
    }
}
