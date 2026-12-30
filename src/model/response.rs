//! Модель HTTP-ответа, ошибок выполнения и разбор заголовков / метрик системного `curl`.

use std::time::Duration;

use super::formatters::{BodyFormat, JsonValue, detect_body_format, parse_json};
use super::prepared_request::{MAX_RESPONSE_BYTES, redact_text};

/// Один заголовок HTTP-ответа с сохранением исходного порядка и дубликатов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseHeader {
    pub name: String,
    pub value: String,
}

/// Полный результат одного выполненного HTTP-запроса (включая HTTP 4xx/5xx).
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status_code: u16,
    pub status_text: Option<String>,
    pub elapsed: Duration,
    pub body: Vec<u8>,
    pub body_size: usize,
    pub content_type: Option<String>,
    pub final_url: String,
    pub headers: Vec<ResponseHeader>,
    pub curl_exit_code: i32,
    pub num_redirects: u32,
    pub format: BodyFormat,
    /// Диагностические замечания (например, предупреждение о `--globoff`).
    pub diagnostics: Vec<String>,
}

impl HttpResponse {
    /// Возвращает `true` для ответов с ошибками клиента или сервера (4xx/5xx).
    pub fn is_http_error(&self) -> bool {
        self.status_code >= 400
    }

    /// Возвращает `true`, если ответ представляет собой валидный UTF-8 и не бинарный.
    pub fn body_as_utf8(&self) -> Option<&str> {
        if self.format == BodyFormat::Binary {
            return None;
        }
        std::str::from_utf8(&self.body).ok()
    }

    /// Возвращает отформатированную подпись статуса (`200 OK` или `200`).
    pub fn status_label(&self) -> String {
        match &self.status_text {
            Some(text) if !text.is_empty() => format!("{} {text}", self.status_code),
            _ => self.status_code.to_string(),
        }
    }
}

/// Категория ошибки выполнения запроса для понятного состояния в панели Response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionErrorKind {
    Dns,
    Connection,
    Tls,
    Timeout,
    ResponseTooLarge,
    Cancelled,
    MissingCurl,
    UnsupportedCurlVersion,
    InvalidRequest,
    CurlError,
}

impl ExecutionErrorKind {
    /// Возвращает короткий заголовок ошибки для интерфейса.
    pub fn title(self) -> &'static str {
        match self {
            Self::Dns => "DNS resolution failed",
            Self::Connection => "Connection failed",
            Self::Tls => "TLS verification failed",
            Self::Timeout => "Request timed out",
            Self::ResponseTooLarge => "Response exceeded size limit",
            Self::Cancelled => "Request cancelled",
            Self::MissingCurl => "System curl not found",
            Self::UnsupportedCurlVersion => "Unsupported curl version",
            Self::InvalidRequest => "Invalid request",
            Self::CurlError => "Request failed",
        }
    }
}

/// Подробная ошибка выполнения (без секретных значений).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionError {
    pub kind: ExecutionErrorKind,
    pub message: String,
    pub elapsed: Duration,
    pub curl_exit_code: Option<i32>,
    pub diagnostics: Vec<String>,
}

/// Разобранный последний HTTP-блок заголовков из файла `--dump-header`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedHeaderBlock {
    pub status_code: Option<u16>,
    pub status_text: Option<String>,
    pub headers: Vec<ResponseHeader>,
    pub content_type: Option<String>,
    pub block_count: usize,
}

/// Извлекает финальный блок заголовков ответа, корректно пропуская промежуточные
/// ответы `1xx` и перенаправления `3xx`, при этом сохраняя порядок и повторяющиеся заголовки.
pub fn parse_response_headers(raw: &[u8]) -> ParsedHeaderBlock {
    let text = String::from_utf8_lossy(raw);
    let mut blocks: Vec<ParsedHeaderBlock> = Vec::new();
    let mut current: Option<ParsedHeaderBlock> = None;

    for raw_line in text.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            continue;
        }
        if line.starts_with("HTTP/") {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            let (status_code, status_text) = parse_status_line(line);
            current = Some(ParsedHeaderBlock {
                status_code,
                status_text,
                headers: Vec::new(),
                content_type: None,
                block_count: 1,
            });
            continue;
        }
        if let Some(block) = current.as_mut()
            && let Some((name, val)) = line.split_once(':')
        {
            let header_name = name.trim().to_string();
            let header_val = val.trim().to_string();
            if header_name.eq_ignore_ascii_case("content-type") {
                block.content_type = Some(header_val.clone());
            }
            block.headers.push(ResponseHeader {
                name: header_name,
                value: header_val,
            });
        }
    }
    if let Some(block) = current {
        blocks.push(block);
    }

    let block_count = blocks.len();
    let mut final_block = blocks.pop().unwrap_or_default();
    final_block.block_count = block_count;
    final_block
}

/// Разбирает строку статуса вида `HTTP/1.1 404 Not Found` или `HTTP/2 200`.
fn parse_status_line(line: &str) -> (Option<u16>, Option<String>) {
    let mut parts = line.splitn(3, ' ');
    let _version = parts.next();
    let code = parts.next().and_then(|s| s.parse::<u16>().ok());
    let reason = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    (code, reason)
}

/// Структурированные метрики из `curl --write-out '%{json}'`.
#[derive(Debug, Clone, Default)]
pub struct CurlMetrics {
    pub http_code: Option<u16>,
    pub content_type: Option<String>,
    pub url_effective: Option<String>,
    pub time_total: Option<Duration>,
    pub size_download: Option<usize>,
    pub num_redirects: u32,
    pub exitcode: Option<i32>,
    pub errormsg: Option<String>,
}

/// Разбирает JSON-метрики `curl`, используя встроенный парсер без лишних зависимостей.
pub fn parse_curl_metrics(raw: &str) -> CurlMetrics {
    let Ok(JsonValue::Object(entries)) = parse_json(raw.trim()) else {
        return CurlMetrics::default();
    };
    let mut m = CurlMetrics::default();
    for (key, val) in entries {
        match key.as_str() {
            "http_code" | "response_code" => {
                if let JsonValue::Number(n) = val
                    && let Ok(code) = n.parse::<u16>()
                    && code > 0
                {
                    m.http_code = Some(code);
                }
            }
            "content_type" => {
                if let JsonValue::String(s) = val
                    && !s.is_empty()
                {
                    m.content_type = Some(s);
                }
            }
            "url_effective" => {
                if let JsonValue::String(s) = val
                    && !s.is_empty()
                {
                    m.url_effective = Some(s);
                }
            }
            "time_total" => {
                if let JsonValue::Number(n) = val
                    && let Ok(secs) = n.parse::<f64>()
                    && secs.is_finite()
                    && secs >= 0.0
                {
                    m.time_total = Some(Duration::from_secs_f64(secs));
                }
            }
            "size_download" => {
                if let JsonValue::Number(n) = val
                    && let Ok(sz) = n.parse::<usize>()
                {
                    m.size_download = Some(sz);
                }
            }
            "num_redirects" => {
                if let JsonValue::Number(n) = val
                    && let Ok(cnt) = n.parse::<u32>()
                {
                    m.num_redirects = cnt;
                }
            }
            "exitcode" => {
                if let JsonValue::Number(n) = val
                    && let Ok(ec) = n.parse::<i32>()
                {
                    m.exitcode = Some(ec);
                }
            }
            "errormsg" => {
                if let JsonValue::String(s) = val
                    && !s.is_empty()
                {
                    m.errormsg = Some(s);
                }
            }
            _ => {}
        }
    }
    m
}

/// Сопоставляет код выхода `curl` с категорией ошибки для понятной индикации в UI.
pub fn classify_curl_exit_code(code: i32, stderr: &str) -> ExecutionErrorKind {
    match code {
        5 | 6 => ExecutionErrorKind::Dns,
        7 => ExecutionErrorKind::Connection,
        28 => ExecutionErrorKind::Timeout,
        35 | 51 | 53 | 54 | 58 | 59 | 60 | 64 | 66 | 77 | 80 | 82 | 83 | 90 | 91 => {
            ExecutionErrorKind::Tls
        }
        63 => ExecutionErrorKind::ResponseTooLarge,
        _ => {
            let lower = stderr.to_ascii_lowercase();
            if lower.contains("could not resolve host") {
                ExecutionErrorKind::Dns
            } else if lower.contains("ssl")
                || lower.contains("tls")
                || lower.contains("certificate")
            {
                ExecutionErrorKind::Tls
            } else if lower.contains("timed out") {
                ExecutionErrorKind::Timeout
            } else if lower.contains("failed to connect") || lower.contains("connection refused") {
                ExecutionErrorKind::Connection
            } else {
                ExecutionErrorKind::CurlError
            }
        }
    }
}

/// Форматирует человекочитаемое сообщение об ошибке выполнения (с обязательным скрытием секретов).
pub fn build_curl_error_message(
    kind: ExecutionErrorKind,
    exit_code: i32,
    raw_detail: &str,
    secrets: &[String],
) -> String {
    let base = match kind {
        ExecutionErrorKind::ResponseTooLarge => {
            let limit_mib = MAX_RESPONSE_BYTES / (1024 * 1024);
            format!("Response exceeded the {limit_mib} MiB safety limit and was stopped.")
        }
        ExecutionErrorKind::Dns => "Could not resolve the server hostname.".to_string(),
        ExecutionErrorKind::Connection => "Could not connect to the server.".to_string(),
        ExecutionErrorKind::Tls => {
            "TLS certificate check or handshake failed. Verification stays enabled by default."
                .to_string()
        }
        ExecutionErrorKind::Timeout => "The request exceeded its timeout.".to_string(),
        ExecutionErrorKind::Cancelled => "The request was cancelled.".to_string(),
        ExecutionErrorKind::MissingCurl => {
            "The system 'curl' binary could not be found in PATH.".to_string()
        }
        ExecutionErrorKind::UnsupportedCurlVersion => {
            "The installed system 'curl' version is too old for CurlForge.".to_string()
        }
        _ => format!("curl exited with code {exit_code}."),
    };
    let detail = redact_text(raw_detail.trim(), secrets);
    if detail.is_empty() {
        base
    } else {
        format!("{base}\n{detail}")
    }
}

/// Собирает итоговый `HttpResponse` из потоков `curl`.
pub fn assemble_http_response(
    body: Vec<u8>,
    header_bytes: &[u8],
    metrics: &CurlMetrics,
    fallback_url: &str,
    wall_elapsed: Duration,
    curl_exit_code: i32,
    diagnostics: Vec<String>,
) -> Option<HttpResponse> {
    let parsed_headers = parse_response_headers(header_bytes);
    let status_code = metrics.http_code.or(parsed_headers.status_code)?;
    let content_type = metrics.content_type.clone().or(parsed_headers.content_type);
    let format = detect_body_format(&body, content_type.as_deref());
    let body_size = body.len();
    let elapsed = metrics.time_total.unwrap_or(wall_elapsed);
    let final_url = metrics
        .url_effective
        .clone()
        .unwrap_or_else(|| fallback_url.to_string());

    Some(HttpResponse {
        status_code,
        status_text: parsed_headers.status_text,
        elapsed,
        body,
        body_size,
        content_type,
        final_url,
        headers: parsed_headers.headers,
        curl_exit_code,
        num_redirects: metrics.num_redirects,
        format,
        diagnostics,
    })
}

/// Форматирует размер тела ответа в удобный для человека вид (`B`, `KiB`, `MiB`).
pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Форматирует длительность ответа (`42 ms`, `1.25 s`).
pub fn format_duration_display(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", duration.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_final_header_block_across_redirects_and_duplicates() {
        let raw = b"HTTP/1.1 302 Found\r\nLocation: /next\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Dup: first\r\nX-Dup: second\r\n\r\n";
        let parsed = parse_response_headers(raw);
        assert_eq!(parsed.status_code, Some(200));
        assert_eq!(parsed.status_text.as_deref(), Some("OK"));
        assert_eq!(parsed.content_type.as_deref(), Some("application/json"));
        assert_eq!(parsed.block_count, 2);
        let dups: Vec<_> = parsed
            .headers
            .iter()
            .filter(|h| h.name == "X-Dup")
            .map(|h| h.value.as_str())
            .collect();
        assert_eq!(dups, vec!["first", "second"]);
    }

    #[test]
    fn parses_curl_metrics_json() {
        let raw = r#"{"http_code":404,"content_type":"application/json","url_effective":"http://127.0.0.1:8080/missing","time_total":0.123,"size_download":19,"num_redirects":1,"exitcode":0,"errormsg":""}"#;
        let m = parse_curl_metrics(raw);
        assert_eq!(m.http_code, Some(404));
        assert_eq!(m.num_redirects, 1);
        assert_eq!(m.size_download, Some(19));
        assert_eq!(m.content_type.as_deref(), Some("application/json"));
    }

    #[test]
    fn classifies_common_curl_errors_and_redacts_secrets() {
        assert_eq!(classify_curl_exit_code(6, ""), ExecutionErrorKind::Dns);
        assert_eq!(
            classify_curl_exit_code(7, ""),
            ExecutionErrorKind::Connection
        );
        assert_eq!(classify_curl_exit_code(28, ""), ExecutionErrorKind::Timeout);
        assert_eq!(classify_curl_exit_code(60, ""), ExecutionErrorKind::Tls);
        assert_eq!(
            classify_curl_exit_code(63, ""),
            ExecutionErrorKind::ResponseTooLarge
        );

        let msg = build_curl_error_message(
            ExecutionErrorKind::Connection,
            7,
            "token leaked_secret_999 failed",
            &["leaked_secret_999".to_string()],
        );
        assert!(!msg.contains("leaked_secret_999"));
        assert!(msg.contains("[REDACTED]"));
    }
}
