//! Доменная модель истории выполнения HTTP-запросов, настроек хранения и правил приватности.
//!
//! Модуль не зависит от GPUI. Значения переменных типа `Secret` НИКОГДА не сохраняются
//! в исторических снимках. Сырые байты тела ответа сохраняются без модификации.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::ids::{HistoryRunId, ProfileId, RequestId};
use super::prepared_request::redact_text;
use super::request::RequestTemplate;
use super::response::{ExecutionError, ExecutionErrorKind, HttpResponse, ResponseHeader};
use super::variable::VariableType;

/// Значение по умолчанию для срока хранения истории (в днях).
pub const DEFAULT_HISTORY_MAX_AGE_DAYS: u32 = 30;
/// Значение по умолчанию для максимума выполнений на один запрос.
pub const DEFAULT_HISTORY_MAX_RUNS_PER_REQUEST: u32 = 100;
/// Значение по умолчанию для общего логического объёма истории (500 МиБ).
pub const DEFAULT_HISTORY_MAX_TOTAL_BYTES: u64 = 500 * 1024 * 1024;

/// Заголовки ответа, значения которых маскируются в сохраняемых метаданных истории.
const SENSITIVE_RESPONSE_HEADERS: &[&str] = &[
    "set-cookie",
    "authorization",
    "proxy-authorization",
    "cookie",
    "x-api-key",
    "x-auth-token",
    "x-access-token",
    "www-authenticate",
    "proxy-authenticate",
];

/// Классификация результата одного выполненного HTTP-запроса.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOutcome {
    Success,
    HttpError,
    NetworkError,
    Timeout,
    Cancelled,
}

impl HistoryOutcome {
    /// Короткое строковое представление для SQLite.
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::HttpError => "http_error",
            Self::NetworkError => "network_error",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
        }
    }

    /// Восстанавливает значение из строки SQLite.
    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "success" => Some(Self::Success),
            "http_error" => Some(Self::HttpError),
            "network_error" => Some(Self::NetworkError),
            "timeout" => Some(Self::Timeout),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Короткая подпись для интерфейса.
    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "Success",
            Self::HttpError => "HTTP Error",
            Self::NetworkError => "Network Error",
            Self::Timeout => "Timeout",
            Self::Cancelled => "Cancelled",
        }
    }

    /// Определяет категорию истории из ошибки выполнения.
    pub fn from_execution_error(kind: ExecutionErrorKind) -> Self {
        match kind {
            ExecutionErrorKind::Timeout => Self::Timeout,
            ExecutionErrorKind::Cancelled => Self::Cancelled,
            _ => Self::NetworkError,
        }
    }
}

/// Фильтр списка истории.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryFilter {
    #[default]
    All,
    Success,
    Errors,
    Pinned,
}

/// Настройки сохранения и ограничений истории.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySettings {
    pub enabled: bool,
    pub save_bodies: bool,
    pub max_age_days: Option<u32>,
    pub max_runs_per_request: Option<u32>,
    pub max_total_bytes: Option<u64>,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            save_bodies: true,
            max_age_days: Some(DEFAULT_HISTORY_MAX_AGE_DAYS),
            max_runs_per_request: Some(DEFAULT_HISTORY_MAX_RUNS_PER_REQUEST),
            max_total_bytes: Some(DEFAULT_HISTORY_MAX_TOTAL_BYTES),
        }
    }
}

/// Сериализуемая запись заголовка ответа для SQLite `headers_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredHeader {
    pub name: String,
    pub value: String,
}

/// Неизменяемый снимок одной переменной на момент запуска запроса.
/// Для переменных типа `Secret` поле `value` всегда `None`, а `secret_omitted = true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryVariableSnapshot {
    pub id: String,
    pub name: String,
    pub var_type: String,
    pub value: Option<String>,
    pub secret_omitted: bool,
}

impl HistoryVariableSnapshot {
    /// Возвращает тип переменной в доменной модели.
    pub fn parsed_type(&self) -> VariableType {
        VariableType::from_db_str(&self.var_type).unwrap_or(VariableType::Text)
    }

    /// Возвращает `true`, если переменная является секретом.
    pub fn is_secret(&self) -> bool {
        self.secret_omitted || self.parsed_type() == VariableType::Secret
    }
}

/// Неизменяемый снимок запроса и активного профиля на момент старта HTTP-выполнения.
/// Полная команда `Resolved` с подставленными секретами здесь никогда не хранится.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionSnapshot {
    pub request_id: RequestId,
    pub profile_id: ProfileId,
    pub request_name: String,
    pub profile_name: String,
    pub started_at_ms: i64,
    pub template: String,
    pub variables: Vec<HistoryVariableSnapshot>,
}

impl ExecutionSnapshot {
    /// Формирует снимок из текущего состояния запроса. Значения `Secret` принудительно исключаются.
    pub fn from_request(req: &RequestTemplate, started_at_ms: i64) -> Self {
        let profile = req.active_profile();
        let variables = req
            .definitions()
            .iter()
            .map(|def| {
                let is_secret = def.var_type == VariableType::Secret;
                HistoryVariableSnapshot {
                    id: def.id.0.clone(),
                    name: def.name.clone(),
                    var_type: def.var_type.as_db_str().to_string(),
                    value: if is_secret {
                        None
                    } else {
                        Some(profile.value_str(&def.id).to_string())
                    },
                    secret_omitted: is_secret,
                }
            })
            .collect();

        Self {
            request_id: req.id.clone(),
            profile_id: profile.id.clone(),
            request_name: req.name.clone(),
            profile_name: profile.name.clone(),
            started_at_ms,
            template: req.template.clone(),
            variables,
        }
    }
}

/// Полная запись завершённого выполнения, передаваемая в `StorageWorker`.
#[derive(Debug, Clone)]
pub struct CompletedHistoryRun {
    pub id: HistoryRunId,
    pub snapshot: ExecutionSnapshot,
    pub finished_at_ms: i64,
    pub outcome: HistoryOutcome,
    pub status_code: Option<u16>,
    pub status_text: Option<String>,
    pub duration_ms: u64,
    pub response_size: u64,
    pub headers: Vec<ResponseHeader>,
    pub content_type: Option<String>,
    pub final_url: Option<String>,
    pub num_redirects: u32,
    pub curl_exit_code: Option<i32>,
    pub error_message: Option<String>,
    pub diagnostics: Vec<String>,
    pub body: Option<Vec<u8>>,
    pub pinned: bool,
}

impl CompletedHistoryRun {
    /// Создаёт запись истории из успешного (или HTTP 4xx/5xx) ответа.
    /// Все известные секреты из запущенного снимка маскируются в метаданных (включая URL и диагностику),
    /// а исходное тело ответа остаётся байт-в-байт неизменным.
    pub fn from_response(
        snapshot: ExecutionSnapshot,
        resp: &HttpResponse,
        finished_at_ms: i64,
        secret_hints: &[String],
    ) -> Self {
        let outcome = if resp.is_http_error() {
            HistoryOutcome::HttpError
        } else {
            HistoryOutcome::Success
        };
        let masked_headers = mask_sensitive_headers(&resp.headers)
            .into_iter()
            .map(|h| ResponseHeader {
                name: h.name,
                value: redact_text(&h.value, secret_hints),
            })
            .collect();
        let diagnostics = resp
            .diagnostics
            .iter()
            .map(|d| redact_text(d, secret_hints))
            .collect();
        Self {
            id: HistoryRunId::new(),
            snapshot,
            finished_at_ms,
            outcome,
            status_code: Some(resp.status_code),
            status_text: resp
                .status_text
                .as_deref()
                .map(|t| redact_text(t, secret_hints)),
            duration_ms: resp.elapsed.as_millis().min(u64::MAX as u128) as u64,
            response_size: resp.body_size as u64,
            headers: masked_headers,
            content_type: resp
                .content_type
                .as_deref()
                .map(|ct| redact_text(ct, secret_hints)),
            final_url: Some(redact_text(&resp.final_url, secret_hints)),
            num_redirects: resp.num_redirects,
            curl_exit_code: Some(resp.curl_exit_code),
            error_message: None,
            diagnostics,
            body: Some(resp.body.clone()),
            pinned: false,
        }
    }

    /// Создаёт запись истории из ошибки выполнения (сеть, таймаут, отмена).
    /// Ошибки валидации до запуска HTTP не должны попадать сюда.
    pub fn from_error(
        snapshot: ExecutionSnapshot,
        err: &ExecutionError,
        finished_at_ms: i64,
        secret_hints: &[String],
    ) -> Self {
        let diagnostics = err
            .diagnostics
            .iter()
            .map(|d| redact_text(d, secret_hints))
            .collect();
        Self {
            id: HistoryRunId::new(),
            snapshot,
            finished_at_ms,
            outcome: HistoryOutcome::from_execution_error(err.kind),
            status_code: None,
            status_text: None,
            duration_ms: err.elapsed.as_millis().min(u64::MAX as u128) as u64,
            response_size: 0,
            headers: Vec::new(),
            content_type: None,
            final_url: None,
            num_redirects: 0,
            curl_exit_code: err.curl_exit_code,
            error_message: Some(redact_text(&err.message, secret_hints)),
            diagnostics,
            body: None,
            pinned: false,
        }
    }
}

/// Маскирует значения известных чувствительных заголовков в сохраняемых метаданных.
pub fn mask_sensitive_headers(headers: &[ResponseHeader]) -> Vec<ResponseHeader> {
    headers
        .iter()
        .map(|h| {
            let is_sensitive = SENSITIVE_RESPONSE_HEADERS
                .iter()
                .any(|name| h.name.eq_ignore_ascii_case(name));
            ResponseHeader {
                name: h.name.clone(),
                value: if is_sensitive {
                    "[REDACTED]".to_string()
                } else {
                    h.value.clone()
                },
            }
        })
        .collect()
}

/// Лёгкие метаданные выполнения для отображения в списке истории (без загрузки тела с диска).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRunMeta {
    pub id: HistoryRunId,
    pub request_id: RequestId,
    pub profile_id: ProfileId,
    pub request_name: String,
    pub profile_name: String,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub outcome: HistoryOutcome,
    pub status_code: Option<u16>,
    pub status_text: Option<String>,
    pub duration_ms: u64,
    pub response_size: u64,
    pub stored_body_size: u64,
    pub has_body: bool,
    pub pinned: bool,
    pub error_message: Option<String>,
}

impl HistoryRunMeta {
    /// Короткая метка статуса или типа ошибки для строки списка.
    pub fn status_badge(&self) -> String {
        if let Some(code) = self.status_code {
            match &self.status_text {
                Some(text) if !text.is_empty() => format!("{code} {text}"),
                _ => code.to_string(),
            }
        } else {
            self.outcome.label().to_string()
        }
    }
}

/// Полные детали выбранной записи истории, включая тело ответа (загружается по требованию).
#[derive(Debug, Clone)]
pub struct HistoryRunDetail {
    pub meta: HistoryRunMeta,
    pub template: String,
    pub variables: Vec<HistoryVariableSnapshot>,
    pub headers: Vec<ResponseHeader>,
    pub content_type: Option<String>,
    pub final_url: Option<String>,
    pub num_redirects: u32,
    pub curl_exit_code: Option<i32>,
    pub diagnostics: Vec<String>,
    pub body: Option<Vec<u8>>,
    pub body_missing: bool,
}

impl HistoryRunDetail {
    /// Преобразует детали исторического выполнения в `HttpResponse` для повторного использования
    /// существующей панели просмотра (Pretty / Tree / Raw / Headers).
    pub fn to_http_response(&self) -> Option<HttpResponse> {
        let status_code = self.meta.status_code?;
        let body = self.body.clone().unwrap_or_default();
        let format = super::formatters::detect_body_format(&body, self.content_type.as_deref());
        let mut diagnostics = self.diagnostics.clone();
        if self.body_missing {
            diagnostics.push(
                "Saved response body file is missing on disk. Metadata and headers are shown."
                    .to_string(),
            );
        } else if !self.meta.has_body && self.meta.response_size > 0 {
            diagnostics.push(
                "Response body was not saved (body saving was disabled when this request ran)."
                    .to_string(),
            );
        }
        Some(HttpResponse {
            status_code,
            status_text: self.meta.status_text.clone(),
            elapsed: std::time::Duration::from_millis(self.meta.duration_ms),
            body_size: if self.meta.has_body && !self.body_missing {
                body.len()
            } else {
                self.meta.response_size as usize
            },
            body,
            content_type: self.content_type.clone(),
            final_url: self.final_url.clone().unwrap_or_default(),
            headers: self.headers.clone(),
            curl_exit_code: self.curl_exit_code.unwrap_or(0),
            num_redirects: self.num_redirects,
            format,
            diagnostics,
        })
    }

    /// Проверяет, содержит ли снимок секретные переменные, значения которых нужно ввести заново.
    pub fn has_omitted_secrets(&self) -> bool {
        self.variables
            .iter()
            .any(HistoryVariableSnapshot::is_secret)
    }

    /// Собирает новый `RequestTemplate` из исторического снимка (значения Secret остаются пустыми).
    pub fn to_new_request_template(&self, new_id: RequestId, name: String) -> RequestTemplate {
        let mut req = RequestTemplate::new_in_collection(new_id, None, name, self.template.clone());
        for var in &self.variables {
            let val = if var.is_secret() {
                ""
            } else {
                var.value.as_deref().unwrap_or("")
            };
            let _ = req.define_variable(&var.name, var.parsed_type(), val);
        }
        req
    }
}

/// Результат проверки совместимости исторического снимка с текущим шаблоном запроса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotRestoreCompatibility {
    /// Можно безопасно восстановить значения переменных в текущий профиль (кроме Secret).
    Compatible,
    /// Шаблон или определения переменных изменились — безопаснее создать новый запрос.
    Incompatible { reason: String },
}

/// Проверяет, совместимы ли определения переменных снимка с текущим запросом.
pub fn check_snapshot_compatibility(
    detail: &HistoryRunDetail,
    current: &RequestTemplate,
) -> SnapshotRestoreCompatibility {
    if detail.template != current.template {
        return SnapshotRestoreCompatibility::Incompatible {
            reason: "The current cURL template differs from the historical snapshot.".to_string(),
        };
    }
    let current_defs = current.definitions();
    if current_defs.len() != detail.variables.len() {
        return SnapshotRestoreCompatibility::Incompatible {
            reason: "Variable definitions have changed since this run.".to_string(),
        };
    }
    for snap_var in &detail.variables {
        let Some(cur_def) = current.definition(&snap_var.name) else {
            return SnapshotRestoreCompatibility::Incompatible {
                reason: format!(
                    "Variable '{}' no longer exists in this request.",
                    snap_var.name
                ),
            };
        };
        if cur_def.var_type != snap_var.parsed_type() {
            return SnapshotRestoreCompatibility::Incompatible {
                reason: format!("Variable '{}' changed type since this run.", snap_var.name),
            };
        }
    }
    SnapshotRestoreCompatibility::Compatible
}

/// Применяет значения из совместимого исторического снимка к активному профилю запроса.
/// При `clear_secrets == false` секретные переменные, их `secret_refs` и `dirty_secrets`
/// вообще не затрагиваются, чтобы не спровоцировать перезапись или удаление токенов в keyring.
/// Другие профили никогда не изменяются.
pub fn apply_snapshot_to_active_profile(
    req: &mut RequestTemplate,
    detail: &HistoryRunDetail,
    clear_secrets: bool,
) {
    for var in &detail.variables {
        if var.is_secret() {
            if clear_secrets {
                let _ = req.set_variable_value(&var.name, "");
            }
        } else if let Some(val) = &var.value {
            let _ = req.set_variable_value(&var.name, val);
        }
    }
}

/// Результат сохранения записи истории (ошибки записи не уничтожают полученный HTTP-ответ).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistorySaveResult {
    pub saved: bool,
    pub run_id: Option<HistoryRunId>,
    pub skipped_reason: Option<String>,
    pub pruned_count: usize,
    pub warning: Option<String>,
}

/// Сводная статистика логического объёма истории.
/// Учитывается сумма размеров сохранённых тел и сериализованных метаданных (не физический размер файла SQLite).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryStorageStats {
    pub total_runs: u64,
    pub pinned_runs: u64,
    pub logical_bytes: u64,
}

/// Счётчик записей истории для подтверждения удаления запроса/коллекции.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryCount {
    pub total: u64,
    pub pinned: u64,
}

/// Возвращает текущее время в миллисекундах Unix epoch.
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

/// Форматирует timestamp (мс) в читаемый UTC-вид `YYYY-MM-DD HH:MM:SS` без тяжёлых зависимостей.
pub fn format_timestamp_utc(unix_ms: i64) -> String {
    let total_secs = unix_ms.div_euclid(1000);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

/// Алгоритм Говарда Хиннанта для преобразования дней с 1970-01-01 в григорианскую дату.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_sensitive_response_headers_case_insensitively() {
        let headers = vec![
            ResponseHeader {
                name: "Content-Type".into(),
                value: "application/json".into(),
            },
            ResponseHeader {
                name: "Set-Cookie".into(),
                value: "session=secret123".into(),
            },
            ResponseHeader {
                name: "X-API-KEY".into(),
                value: "my-key".into(),
            },
        ];
        let masked = mask_sensitive_headers(&headers);
        assert_eq!(masked[0].value, "application/json");
        assert_eq!(masked[1].value, "[REDACTED]");
        assert_eq!(masked[2].value, "[REDACTED]");
    }

    #[test]
    fn omits_secret_values_from_execution_snapshot() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Orders",
            "curl 'https://api.example.com' -H 'Authorization: Bearer {{tok}}' -d 'id={{id}}'",
        );
        req.define_variable("tok", VariableType::Secret, "super_secret_token")
            .unwrap();
        req.define_variable("id", VariableType::Number, "42")
            .unwrap();
        let snap = ExecutionSnapshot::from_request(&req, 1_700_000_000_000);
        let tok = snap.variables.iter().find(|v| v.name == "tok").unwrap();
        assert!(tok.secret_omitted);
        assert_eq!(tok.value, None);
        let id = snap.variables.iter().find(|v| v.name == "id").unwrap();
        assert!(!id.secret_omitted);
        assert_eq!(id.value.as_deref(), Some("42"));
    }

    #[test]
    fn formats_unix_timestamps_accurately() {
        assert_eq!(format_timestamp_utc(0), "1970-01-01 00:00:00");
        assert_eq!(
            format_timestamp_utc(1_700_000_000_000),
            "2023-11-14 22:13:20"
        );
    }

    #[test]
    fn redacts_direct_and_url_encoded_secrets_in_history_metadata_leaving_body_raw() {
        let raw_secret = "sk_live/abc+123=xyz";
        let encoded_upper = "sk_live%2Fabc%2B123%3Dxyz";
        let encoded_lower = "sk_live%2fabc%2b123%3dxyz";
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Auth",
            "curl 'https://api.example.com?token={{tok}}'",
        );
        req.define_variable("tok", VariableType::Secret, raw_secret)
            .unwrap();
        let snap = ExecutionSnapshot::from_request(&req, 1_700_000_000_000);
        let raw_body = format!(r#"{{"echo":"{raw_secret}"}}"#).into_bytes();
        let resp = HttpResponse {
            status_code: 200,
            status_text: Some(format!("OK {raw_secret}")),
            elapsed: std::time::Duration::from_millis(50),
            body_size: raw_body.len(),
            body: raw_body.clone(),
            content_type: Some("application/json".into()),
            final_url: format!(
                "https://redirect.example.com/done?a={raw_secret}&b={encoded_upper}&c={encoded_lower}"
            ),
            headers: vec![
                ResponseHeader {
                    name: "Location".into(),
                    value: format!("https://redirect.example.com/next?k={encoded_upper}"),
                },
                ResponseHeader {
                    name: "X-Echo".into(),
                    value: format!("got {raw_secret}"),
                },
            ],
            curl_exit_code: 0,
            num_redirects: 1,
            format: super::super::formatters::BodyFormat::Json,
            diagnostics: vec![format!("warn with {encoded_lower}")],
        };

        let run = CompletedHistoryRun::from_response(
            snap,
            &resp,
            1_700_000_000_050,
            &[raw_secret.to_string()],
        );
        assert!(!run.final_url.as_deref().unwrap().contains(raw_secret));
        assert!(!run.final_url.as_deref().unwrap().contains(encoded_upper));
        assert!(!run.final_url.as_deref().unwrap().contains(encoded_lower));
        assert!(!run.status_text.as_deref().unwrap().contains(raw_secret));
        for h in &run.headers {
            assert!(!h.value.contains(raw_secret));
            assert!(!h.value.contains(encoded_upper));
        }
        assert!(!run.diagnostics[0].contains(encoded_lower));
        // Сырое тело ответа остаётся байт-в-байт неизменным.
        assert_eq!(run.body.as_deref(), Some(raw_body.as_slice()));
    }

    #[test]
    fn restores_snapshot_preserving_or_clearing_secrets_without_touching_other_profiles() {
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Stats",
            "curl 'https://api.example.com' -H 'Authorization: Bearer {{tok}}' -d 'd={{date}}'",
        );
        req.define_variable("tok", VariableType::Secret, "LIVE_TOKEN_ACTIVE")
            .unwrap();
        req.define_variable("date", VariableType::Date, "2026-12-30")
            .unwrap();
        let active_pid = req.active_profile_id().clone();
        let tok_vid = req.definition("tok").unwrap().id.clone();
        req.profile_mut(&active_pid)
            .unwrap()
            .secret_refs
            .insert(tok_vid.clone(), "curlforge:secret:keep-me".into());
        req.profile_mut(&active_pid).unwrap().dirty_secrets.clear();

        let other_pid = req.create_profile("Other").unwrap();
        req.select_profile(&other_pid).unwrap();
        req.set_variable_value("tok", "OTHER_PROFILE_SECRET")
            .unwrap();
        req.set_variable_value("date", "2025-01-01").unwrap();
        req.select_profile(&active_pid).unwrap();

        let detail = HistoryRunDetail {
            meta: HistoryRunMeta {
                id: HistoryRunId::new(),
                request_id: req.id.clone(),
                profile_id: active_pid.clone(),
                request_name: req.name.clone(),
                profile_name: "Default".into(),
                started_at_ms: 1,
                finished_at_ms: 2,
                outcome: HistoryOutcome::Success,
                status_code: Some(200),
                status_text: Some("OK".into()),
                duration_ms: 10,
                response_size: 2,
                stored_body_size: 2,
                has_body: true,
                pinned: false,
                error_message: None,
            },
            template: req.template.clone(),
            variables: vec![
                HistoryVariableSnapshot {
                    id: tok_vid.0.clone(),
                    name: "tok".into(),
                    var_type: "secret".into(),
                    value: None,
                    secret_omitted: true,
                },
                HistoryVariableSnapshot {
                    id: req.definition("date").unwrap().id.0.clone(),
                    name: "date".into(),
                    var_type: "date".into(),
                    value: Some("2026-06-15".into()),
                    secret_omitted: false,
                },
            ],
            headers: Vec::new(),
            content_type: None,
            final_url: None,
            num_redirects: 0,
            curl_exit_code: None,
            diagnostics: Vec::new(),
            body: Some(b"{}".to_vec()),
            body_missing: false,
        };

        // Keep current secrets: дата обновляется, токен, secret_ref и dirty_secrets нетронуты.
        apply_snapshot_to_active_profile(&mut req, &detail, false);
        assert_eq!(req.value("date").unwrap().as_str(), "2026-06-15");
        assert_eq!(req.value("tok").unwrap().as_str(), "LIVE_TOKEN_ACTIVE");
        assert_eq!(
            req.active_profile()
                .secret_refs
                .get(&tok_vid)
                .map(String::as_str),
            Some("curlforge:secret:keep-me")
        );
        assert_eq!(req.active_profile().dirty_secret_rev(&tok_vid), None);

        // Другой профиль полностью нетронут.
        assert_eq!(
            req.profile(&other_pid).unwrap().value_str(&tok_vid),
            "OTHER_PROFILE_SECRET"
        );

        // Clear secrets: явно очищает только активный профиль.
        apply_snapshot_to_active_profile(&mut req, &detail, true);
        assert_eq!(req.value("tok").unwrap().as_str(), "");
        assert_eq!(
            req.profile(&other_pid).unwrap().value_str(&tok_vid),
            "OTHER_PROFILE_SECRET"
        );

        // Restore as new request: секреты пусты, не копируются из текущего запроса.
        let restored_new = detail.to_new_request_template(RequestId::new(), "Restored".into());
        assert_eq!(restored_new.value("tok").unwrap().as_str(), "");
        assert_eq!(restored_new.value("date").unwrap().as_str(), "2026-06-15");
    }
}
