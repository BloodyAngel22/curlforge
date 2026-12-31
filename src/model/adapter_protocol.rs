//! Универсальный протокол версии 1 и валидация манифестов внешних адаптеров CurlForge.
//!
//! Модуль полностью независим от GPUI и от предметной логики сторонних систем.
//! CurlForge не выполняет адаптер при чтении манифеста и не содержит отдельного
//! парсера cURL: результат всегда проверяется существующим `parse_curl_template`.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::curl_parser::parse_curl_template;
use super::prepared_request::{expand_secret_variants, redact_text};
use super::template::referenced_variable_names;
use super::variable::{
    VariableType, VariableValue, is_sensitive_variable_name, validate_variable_name,
};

/// Единственная поддерживаемая версия протокола адаптеров в MVP.
pub const ADAPTER_PROTOCOL_VERSION: u32 = 1;
/// Имя файла манифеста в корне каталога адаптера.
pub const MANIFEST_FILENAME: &str = "adapter.json";
/// Максимальная длина идентификатора адаптера.
pub const MAX_ADAPTER_ID_LEN: usize = 64;
/// Максимальная длина названия импортируемого запроса.
pub const MAX_REQUEST_NAME_LEN: usize = 200;
/// Максимальный размер исходных данных для одного запуска адаптера (2 МиБ).
pub const MAX_ADAPTER_INPUT_BYTES: usize = 2 * 1024 * 1024;
/// Максимальный размер stdout, читаемого из процесса адаптера (4 МиБ).
pub const MAX_ADAPTER_STDOUT_BYTES: usize = 4 * 1024 * 1024;
/// Максимальный размер stderr, читаемого из процесса адаптера (256 КиБ).
pub const MAX_ADAPTER_STDERR_BYTES: usize = 256 * 1024;
/// Тайм-аут выполнения одного запуска адаптера по умолчанию.
pub const DEFAULT_ADAPTER_TIMEOUT: Duration = Duration::from_secs(10);
/// Максимальная длина отображаемого сообщения об ошибке адаптера.
const MAX_ERROR_MESSAGE_LEN: usize = 2048;

/// Проверенный стабильный идентификатор адаптера (например `json-report-adapter`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AdapterId(String);

impl AdapterId {
    /// Проверяет и оборачивает идентификатор адаптера.
    pub fn parse(raw: &str) -> Result<Self, String> {
        validate_adapter_id(raw)?;
        Ok(Self(raw.to_string()))
    }

    /// Возвращает строковое представление идентификатора.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AdapterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Проверяет идентификатор адаптера по правилу `^[a-z0-9][a-z0-9._-]*$` без `..`.
pub fn validate_adapter_id(raw: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Err("Adapter 'id' cannot be empty.".to_string());
    }
    if raw.len() > MAX_ADAPTER_ID_LEN {
        return Err(format!(
            "Adapter 'id' cannot be longer than {MAX_ADAPTER_ID_LEN} characters."
        ));
    }
    if raw.contains("..") || raw == "." {
        return Err("Adapter 'id' cannot contain '..' or be '.'.".to_string());
    }
    let mut chars = raw.chars();
    let first = chars.next().expect("checked non-empty");
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return Err(
            "Adapter 'id' must start with a lowercase ASCII letter (a-z) or digit (0-9)."
                .to_string(),
        );
    }
    for ch in chars {
        if !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_' | '.')) {
            return Err(format!(
                "Adapter 'id' contains unsupported character '{ch}'. Use lowercase letters, digits, '-', '_', or '.'."
            ));
        }
    }
    Ok(())
}

/// Разобранный и проверенный манифест `adapter.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterManifest {
    pub id: AdapterId,
    pub name: String,
    pub version: String,
    pub protocol_version: u32,
    pub description: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub input_formats: Vec<String>,
}

/// Результат статической проверки установленного адаптера (без запуска программы).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterStatus {
    Ready,
    InvalidManifest(String),
    UnsupportedProtocol { found: u32, supported: u32 },
    ExecutableMissing(String),
    NotExecutable(String),
}

impl AdapterStatus {
    /// Возвращает короткую подпись состояния для интерфейса.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::InvalidManifest(_) => "Invalid manifest",
            Self::UnsupportedProtocol { .. } => "Unsupported protocol",
            Self::ExecutableMissing(_) => "Executable missing",
            Self::NotExecutable(_) => "Not executable",
        }
    }

    /// Возвращает подробную причину, если состояние отлично от `Ready`.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Ready => None,
            Self::InvalidManifest(msg)
            | Self::ExecutableMissing(msg)
            | Self::NotExecutable(msg) => Some(msg.clone()),
            Self::UnsupportedProtocol { found, supported } => Some(format!(
                "Protocol version {found} is not supported (expected {supported})."
            )),
        }
    }

    /// Возвращает `true`, если адаптер прошёл статическую проверку.
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// Ошибка разбора манифеста с сохранением версии протокола для точного статуса UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    Invalid(String),
    UnsupportedProtocol { found: u32, supported: u32 },
}

impl ManifestError {
    /// Преобразует ошибку манифеста в `AdapterStatus`.
    pub fn into_status(self) -> AdapterStatus {
        match self {
            Self::Invalid(msg) => AdapterStatus::InvalidManifest(msg),
            Self::UnsupportedProtocol { found, supported } => {
                AdapterStatus::UnsupportedProtocol { found, supported }
            }
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg) => f.write_str(msg),
            Self::UnsupportedProtocol { found, supported } => write!(
                f,
                "Adapter protocol version {found} is not supported (expected {supported})."
            ),
        }
    }
}

/// Читает и проверяет `adapter.json` из указанного каталога без запуска адаптера.
pub fn load_manifest_from_dir(adapter_dir: &Path) -> Result<AdapterManifest, ManifestError> {
    let manifest_path = adapter_dir.join(MANIFEST_FILENAME);
    let raw = fs::read_to_string(&manifest_path).map_err(|err| {
        ManifestError::Invalid(format!("Cannot read '{MANIFEST_FILENAME}': {err}"))
    })?;
    parse_manifest_json(&raw)
}

/// Разбирает текст манифеста `adapter.json` и проверяет обязательные поля.
pub fn parse_manifest_json(raw: &str) -> Result<AdapterManifest, ManifestError> {
    let value: Value = serde_json::from_str(raw).map_err(|err| {
        ManifestError::Invalid(format!("Invalid JSON in '{MANIFEST_FILENAME}': {err}"))
    })?;
    let obj = value.as_object().ok_or_else(|| {
        ManifestError::Invalid("Manifest root must be a JSON object.".to_string())
    })?;

    let protocol_version_u64 = obj
        .get("protocol_version")
        .ok_or_else(|| {
            ManifestError::Invalid("Missing required field 'protocol_version'.".to_string())
        })?
        .as_u64()
        .ok_or_else(|| {
            ManifestError::Invalid(
                "Field 'protocol_version' must be a positive integer.".to_string(),
            )
        })?;
    let protocol_version = u32::try_from(protocol_version_u64).map_err(|_| {
        ManifestError::Invalid("Field 'protocol_version' is out of range.".to_string())
    })?;
    if protocol_version != ADAPTER_PROTOCOL_VERSION {
        return Err(ManifestError::UnsupportedProtocol {
            found: protocol_version,
            supported: ADAPTER_PROTOCOL_VERSION,
        });
    }

    let id_raw = require_non_empty_string(obj, "id")?;
    let id = AdapterId::parse(&id_raw).map_err(ManifestError::Invalid)?;
    let name = require_non_empty_string(obj, "name")?;
    let version = require_non_empty_string(obj, "version")?;
    let command = require_non_empty_string(obj, "command")?;

    if command.contains('\0') {
        return Err(ManifestError::Invalid(
            "Field 'command' cannot contain NUL bytes.".to_string(),
        ));
    }
    validate_relative_command_lexical(&command).map_err(ManifestError::Invalid)?;

    let description = match obj.get("description") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => {
            return Err(ManifestError::Invalid(
                "Field 'description' must be a string.".to_string(),
            ));
        }
    };

    let args = parse_string_array_field(obj, "args")?;
    for arg in &args {
        if arg.contains('\0') {
            return Err(ManifestError::Invalid(
                "Field 'args' cannot contain NUL bytes.".to_string(),
            ));
        }
    }

    let input_formats = parse_string_array_field(obj, "input_formats")?
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    Ok(AdapterManifest {
        id,
        name,
        version,
        protocol_version,
        description,
        command,
        args,
        input_formats,
    })
}

fn require_non_empty_string(
    obj: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<String, ManifestError> {
    let val = obj
        .get(field)
        .ok_or_else(|| ManifestError::Invalid(format!("Missing required field '{field}'.")))?;
    let s = val
        .as_str()
        .ok_or_else(|| ManifestError::Invalid(format!("Field '{field}' must be a string.")))?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(ManifestError::Invalid(format!(
            "Field '{field}' cannot be empty."
        )));
    }
    Ok(trimmed.to_string())
}

fn parse_string_array_field(
    obj: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Vec<String>, ManifestError> {
    let Some(val) = obj.get(field) else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val.as_array().ok_or_else(|| {
        ManifestError::Invalid(format!("Field '{field}' must be an array of strings."))
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            ManifestError::Invalid(format!("Field '{field}' must contain only strings."))
        })?;
        out.push(s.to_string());
    }
    Ok(out)
}

/// Лексически проверяет, что путь команды относительный и не выходит за пределы каталога адаптера.
pub fn validate_relative_command_lexical(command: &str) -> Result<(), String> {
    let path = Path::new(command);
    if path.is_absolute() {
        return Err(
            "Field 'command' must be a relative path inside the adapter directory (e.g. './adapter')."
                .to_string(),
        );
    }
    let mut depth: usize = 0;
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(_) => {
                depth += 1;
                has_normal = true;
            }
            Component::ParentDir => {
                if depth == 0 {
                    return Err(
                        "Field 'command' cannot escape the adapter directory using '..'."
                            .to_string(),
                    );
                }
                depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(
                    "Field 'command' must be a relative path inside the adapter directory."
                        .to_string(),
                );
            }
        }
    }
    if !has_normal {
        return Err("Field 'command' must point to an executable file.".to_string());
    }
    Ok(())
}

/// Статически разрешает путь к исполняемому файлу внутри `adapter_dir` и проверяет права запуска.
/// Защищает от выхода за пределы каталога через `..` или символические ссылки.
pub fn resolve_adapter_executable(
    adapter_dir: &Path,
    command: &str,
) -> Result<PathBuf, AdapterStatus> {
    if let Err(msg) = validate_relative_command_lexical(command) {
        return Err(AdapterStatus::InvalidManifest(msg));
    }
    let canonical_dir = fs::canonicalize(adapter_dir).map_err(|err| {
        AdapterStatus::ExecutableMissing(format!("Cannot access adapter directory: {err}"))
    })?;
    // Проверяем отсутствие симлинков на каждом сегменте пути до `canonicalize`,
    // чтобы не запускать программу по символической ссылке даже внутри каталога.
    let mut cursor = canonical_dir.clone();
    for comp in Path::new(command).components() {
        if let Component::Normal(seg) = comp {
            cursor.push(seg);
            let sym_meta = match fs::symlink_metadata(&cursor) {
                Ok(m) => m,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Err(AdapterStatus::ExecutableMissing(format!(
                        "Executable '{command}' was not found in the adapter directory."
                    )));
                }
                Err(err) => {
                    return Err(AdapterStatus::ExecutableMissing(format!(
                        "Cannot resolve executable '{command}': {err}"
                    )));
                }
            };
            if sym_meta.file_type().is_symlink() {
                return Err(AdapterStatus::InvalidManifest(format!(
                    "Symbolic links are not allowed for adapter command '{command}'."
                )));
            }
        } else if let Component::ParentDir = comp {
            cursor.pop();
        }
    }
    let joined = canonical_dir.join(command);
    let canonical_cmd = match fs::canonicalize(&joined) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AdapterStatus::ExecutableMissing(format!(
                "Executable '{command}' was not found in the adapter directory."
            )));
        }
        Err(err) => {
            return Err(AdapterStatus::ExecutableMissing(format!(
                "Cannot resolve executable '{command}': {err}"
            )));
        }
    };
    // Проверяем принадлежность каталогу ПОСЛЕ раскрытия симлинков.
    if !canonical_cmd.starts_with(&canonical_dir) {
        return Err(AdapterStatus::InvalidManifest(format!(
            "Executable '{command}' resolves outside the adapter directory."
        )));
    }
    let meta = fs::metadata(&canonical_cmd).map_err(|err| {
        AdapterStatus::ExecutableMissing(format!("Cannot inspect '{command}': {err}"))
    })?;
    if !meta.is_file() {
        return Err(AdapterStatus::ExecutableMissing(format!(
            "Configured command '{command}' is not a regular file."
        )));
    }
    if meta.permissions().mode() & 0o111 == 0 {
        return Err(AdapterStatus::NotExecutable(format!(
            "File '{command}' is not marked executable (missing +x permission)."
        )));
    }
    Ok(canonical_cmd)
}

/// Входное сообщение протокола версии 1, передаваемое в stdin адаптера.
#[derive(Debug, Clone)]
pub struct AdapterInput {
    pub format: String,
    pub content: String,
}

impl AdapterInput {
    /// Создаёт входное сообщение (при пустом формате подставляет `"text"`).
    pub fn new(format: impl Into<String>, content: impl Into<String>) -> Self {
        let fmt = format.into();
        let trimmed = fmt.trim();
        Self {
            format: if trimmed.is_empty() {
                "text".to_string()
            } else {
                trimmed.to_string()
            },
            content: content.into(),
        }
    }

    /// Сериализует сообщение в JSON UTF-8 и проверяет ограничение размера входа.
    pub fn to_json_bytes(&self, max_bytes: usize) -> Result<Vec<u8>, usize> {
        let payload = json!({
            "protocol_version": ADAPTER_PROTOCOL_VERSION,
            "input": {
                "format": self.format,
                "content": self.content,
            }
        });
        let bytes = serde_json::to_vec(&payload).expect("serializing simple JSON cannot fail");
        if bytes.len() > max_bytes {
            return Err(bytes.len());
        }
        Ok(bytes)
    }
}

/// Описание одной переменной, возвращённой адаптером.
/// Значение хранится в `VariableValue`, чей `Debug` скрывает содержимое.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterVariableSpec {
    pub name: String,
    pub var_type: VariableType,
    pub value: Option<VariableValue>,
}

/// Проверенный успешный результат преобразования (готовый к предпросмотру и импорту).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterConversion {
    pub name: String,
    pub curl: String,
    pub variables: Vec<AdapterVariableSpec>,
    pub warnings: Vec<String>,
}

/// Предметная ошибка преобразования, возвращённая самим адаптером.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterDomainError {
    pub code: String,
    pub message: String,
}

/// Структурированный результат разбора stdout адаптера по протоколу версии 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterOutput {
    Success(AdapterConversion),
    Error {
        error: AdapterDomainError,
        warnings: Vec<String>,
    },
}

/// Разбирает и строго проверяет JSON-ответ адаптера из stdout.
///
/// Проверки включают версию протокола, синтаксис cURL через `parse_curl_template`,
/// корректность имён/типов/значений переменных, отсутствие дубликатов, наличие всех
/// используемых плейсхолдеров и отсутствие известных секретов прямо в шаблоне cURL.
pub fn parse_and_validate_output(raw_stdout: &[u8]) -> Result<AdapterOutput, String> {
    let text = std::str::from_utf8(raw_stdout)
        .map_err(|_| "Adapter output is not valid UTF-8.".to_string())?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Adapter returned empty stdout instead of a JSON response.".to_string());
    }
    // Не включаем необработанные детали разбора JSON в диагностику: stdout может содержать секреты.
    let value: Value = serde_json::from_str(trimmed).map_err(|_| {
        "Adapter returned invalid JSON instead of a valid protocol v1 response.".to_string()
    })?;
    let obj = value
        .as_object()
        .ok_or_else(|| "Adapter response root must be a JSON object.".to_string())?;

    let version_u64 = obj
        .get("protocol_version")
        .ok_or_else(|| "Adapter response is missing 'protocol_version'.".to_string())?
        .as_u64()
        .ok_or_else(|| {
            "Adapter response 'protocol_version' must be a positive integer.".to_string()
        })?;
    if version_u64 != u64::from(ADAPTER_PROTOCOL_VERSION) {
        return Err(format!(
            "Unsupported adapter response protocol_version {version_u64} (expected {ADAPTER_PROTOCOL_VERSION})."
        ));
    }

    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| "Adapter response is missing string field 'status'.".to_string())?;

    let mut warnings = parse_warnings(obj)?;

    match status {
        "error" => {
            let err_obj = obj
                .get("error")
                .and_then(Value::as_object)
                .ok_or_else(|| "Error response must contain an 'error' object.".to_string())?;
            let code_raw = err_obj
                .get("code")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Error response is missing non-empty 'error.code'.".to_string())?;
            let message_raw = err_obj
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "Error response is missing non-empty 'error.message'.".to_string()
                })?;
            Ok(AdapterOutput::Error {
                error: AdapterDomainError {
                    code: sanitize_diagnostic(code_raw, 64),
                    message: sanitize_diagnostic(message_raw, MAX_ERROR_MESSAGE_LEN),
                },
                warnings: warnings
                    .into_iter()
                    .map(|w| sanitize_diagnostic(&w, MAX_ERROR_MESSAGE_LEN))
                    .collect(),
            })
        }
        "success" => {
            let req_obj = obj
                .get("request")
                .and_then(Value::as_object)
                .ok_or_else(|| "Success response must contain a 'request' object.".to_string())?;

            // Извлекаем объявленные переменные и секреты ДО любых проверок и сообщений об ошибках,
            // чтобы диагностика парсера cURL или названия никогда не раскрыла известный секрет.
            let variables = parse_variables(req_obj)?;
            let secret_values: Vec<String> = variables
                .iter()
                .filter(|v| v.var_type == VariableType::Secret)
                .filter_map(|v| v.value.as_ref())
                .map(|val| val.as_str().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let expanded_secrets = if secret_values.is_empty() {
                Vec::new()
            } else {
                expand_secret_variants(&secret_values)
            };

            let name = req_obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Success response is missing non-empty 'request.name'.".to_string())?
                .to_string();
            if name.len() > MAX_REQUEST_NAME_LEN {
                return Err(format!(
                    "Request name exceeds {MAX_REQUEST_NAME_LEN} bytes."
                ));
            }
            if name.chars().any(char::is_control) {
                return Err("Request name cannot contain control characters.".to_string());
            }
            if contains_known_secret(&name, &secret_values, &expanded_secrets, false) {
                return Err(
                    "Adapter placed a declared secret value inside 'request.name'.".to_string(),
                );
            }

            // Проверяем, что известные секреты не попали в значения обычных (не-Secret) переменных.
            for var in &variables {
                if var.var_type == VariableType::Secret {
                    continue;
                }
                if let Some(val) = &var.value
                    && contains_known_secret(val.as_str(), &secret_values, &expanded_secrets, true)
                {
                    return Err(format!(
                        "Adapter placed a declared secret value inside non-secret variable '{}'.",
                        var.name
                    ));
                }
            }

            let curl = req_obj
                .get("curl")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Success response is missing non-empty 'request.curl'.".to_string())?
                .to_string();

            // Разбираем cURL строго существующим парсером CurlForge и редактируем секреты в ошибке.
            let parsed_curl = parse_curl_template(&curl).map_err(|err| {
                let raw_msg = format!(
                    "Generated cURL is invalid or unsupported: {}",
                    err.message()
                );
                if expanded_secrets.is_empty() {
                    raw_msg
                } else {
                    redact_text(&raw_msg, &expanded_secrets)
                }
            })?;

            // Проверяем, что адаптер не продублировал известное значение секрета прямо в шаблоне cURL.
            check_no_secrets_in_template(&curl, &parsed_curl.args, &variables)?;

            // Проверяем соответствие переменных шаблону.
            let declared_names: HashSet<&str> = variables.iter().map(|v| v.name.as_str()).collect();
            let used_names = referenced_variable_names(&curl);
            let used_set: HashSet<&str> = used_names.iter().map(String::as_str).collect();

            for used in &used_names {
                if !declared_names.contains(used.as_str()) {
                    return Err(format!(
                        "Template references variable '{{{{{used}}}}}', which is missing from 'request.variables'."
                    ));
                }
            }
            for var in &variables {
                if !used_set.contains(var.name.as_str()) {
                    warnings.push(format!(
                        "Variable '{}' is declared by the adapter but not referenced in the cURL template.",
                        var.name
                    ));
                }
            }

            // Маскируем известные секреты и управляющие символы в предупреждениях адаптера.
            let safe_warnings = warnings
                .into_iter()
                .map(|w| {
                    let clean = sanitize_diagnostic(&w, MAX_ERROR_MESSAGE_LEN);
                    if expanded_secrets.is_empty() {
                        clean
                    } else {
                        redact_text(&clean, &expanded_secrets)
                    }
                })
                .collect();

            Ok(AdapterOutput::Success(AdapterConversion {
                name,
                curl,
                variables,
                warnings: safe_warnings,
            }))
        }
        other => Err(format!(
            "Unsupported adapter response status '{other}' (expected 'success' or 'error')."
        )),
    }
}

fn parse_warnings(obj: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    let Some(val) = obj.get("warnings") else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val
        .as_array()
        .ok_or_else(|| "Field 'warnings' must be an array of strings.".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| "Field 'warnings' must contain only strings.".to_string())?;
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            out.push(truncate_chars(trimmed, MAX_ERROR_MESSAGE_LEN));
        }
    }
    Ok(out)
}

fn parse_variables(
    req_obj: &serde_json::Map<String, Value>,
) -> Result<Vec<AdapterVariableSpec>, String> {
    let Some(val) = req_obj.get("variables") else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val
        .as_array()
        .ok_or_else(|| "Field 'request.variables' must be an array.".to_string())?;

    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let var_obj = item
            .as_object()
            .ok_or_else(|| format!("Variable at index {idx} must be a JSON object."))?;
        let name = var_obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Variable at index {idx} is missing string field 'name'."))?;
        validate_variable_name(name)
            .map_err(|err| format!("Invalid variable name '{name}': {}", err.message()))?;
        if !seen.insert(name.to_string()) {
            return Err(format!(
                "Duplicate variable '{name}' in 'request.variables'."
            ));
        }
        let type_raw = var_obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Variable '{name}' is missing string field 'type'."))?;
        let declared_type = VariableType::from_db_str(type_raw).ok_or_else(|| {
            format!(
                "Variable '{name}' has unsupported type '{type_raw}' (expected 'text', 'number', 'date', or 'secret')."
            )
        })?;
        // Явно объявленный `Secret` никогда не понижается; `Text` с чувствительным именем
        // повышается до `Secret` тем же общим классификатором CurlForge.
        let var_type = if declared_type == VariableType::Text && is_sensitive_variable_name(name) {
            VariableType::Secret
        } else {
            declared_type
        };
        let value = match var_obj.get("value") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if s.is_empty() {
                    None
                } else {
                    if let Err(reason) = var_type.validate_value(s) {
                        return Err(format!(
                            "Variable '{name}' ({var_type}) has invalid value: {reason}"
                        ));
                    }
                    Some(VariableValue::new(s.clone()))
                }
            }
            Some(_) => {
                return Err(format!(
                    "Variable '{name}' field 'value' must be a string or null."
                ));
            }
        };
        out.push(AdapterVariableSpec {
            name: name.to_string(),
            var_type,
            value,
        });
    }
    Ok(out)
}

/// Проверяет, что известные секретные значения не продублированы открытым текстом в cURL-шаблоне.
fn check_no_secrets_in_template(
    curl: &str,
    args: &[super::curl_parser::CurlArg],
    variables: &[AdapterVariableSpec],
) -> Result<(), String> {
    use super::curl_parser::CurlArg;

    for var in variables {
        if var.var_type != VariableType::Secret {
            continue;
        }
        let Some(secret_val) = var.value.as_ref() else {
            continue;
        };
        let raw = secret_val.as_str();
        if raw.is_empty() {
            continue;
        }
        // Для значений длиной >= 4 проверяем и сырое, и URL-кодированное вхождение во всём шаблоне.
        if raw.len() >= 4 {
            let variants = expand_secret_variants(&[raw.to_string()]);
            for variant in variants {
                if !variant.is_empty() && curl.contains(&variant) {
                    return Err(format!(
                        "Adapter placed the value of secret variable '{}' directly inside the cURL template. Replace it with '{{{{{}}}}}'.",
                        var.name, var.name
                    ));
                }
            }
            continue;
        }
        // Для коротких секретов проверяем совпадение с целым значением заголовка/параметра,
        // чтобы не давать ложных срабатываний на обычные слова вроде "a" в "header".
        let leaked = args.iter().any(|arg| match arg {
            CurlArg::Header(tok) => tok.value.split_once(':').is_some_and(|(_, v)| {
                let v = v.trim();
                v == raw || v.strip_prefix("Bearer ").is_some_and(|b| b == raw)
            }),
            CurlArg::User(tok)
            | CurlArg::Cookie(tok)
            | CurlArg::Data(tok)
            | CurlArg::DataRaw(tok)
            | CurlArg::DataBinary(tok)
            | CurlArg::DataUrlEncode(tok)
            | CurlArg::Json(tok)
            | CurlArg::Url(tok)
            | CurlArg::PositionalUrl(tok) => tok.value == raw,
            _ => false,
        });
        if leaked {
            return Err(format!(
                "Adapter placed the value of secret variable '{}' directly inside the cURL template. Replace it with '{{{{{}}}}}'.",
                var.name, var.name
            ));
        }
    }
    Ok(())
}

/// Безопасно проверяет, содержит ли поле известное секретное значение (сырое или URL-кодированное).
fn contains_known_secret(
    text: &str,
    raw_secrets: &[String],
    expanded_secrets: &[String],
    allow_short_exact: bool,
) -> bool {
    if raw_secrets.is_empty() {
        return false;
    }
    if allow_short_exact && raw_secrets.iter().any(|s| !s.is_empty() && text == s) {
        return true;
    }
    expanded_secrets
        .iter()
        .any(|s| s.len() >= 4 && text.contains(s))
}

/// Убирает управляющие символы из диагностической строки и ограничивает длину.
fn sanitize_diagnostic(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    truncate_chars(cleaned.trim(), max_chars)
}

/// Безопасно обрезает строку по границе символов UTF-8.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_adapter_ids() {
        for ok in ["json-report-adapter", "example", "a1_b.2-c", "0"] {
            assert!(validate_adapter_id(ok).is_ok(), "expected ok: {ok}");
        }
        for bad in [
            "",
            "Upper",
            "a/b",
            "..",
            "a..b",
            "-start",
            "has space",
            ".dot",
        ] {
            assert!(validate_adapter_id(bad).is_err(), "expected err: {bad}");
        }
    }

    #[test]
    fn parses_valid_manifest_and_rejects_bad_manifests() {
        let valid = r#"{
            "id": "demo-adapter",
            "name": "Demo Adapter",
            "version": "1.0.0",
            "protocol_version": 1,
            "description": "Converts demo input",
            "command": "./demo",
            "args": ["--mode", "v1"],
            "input_formats": ["json", "text"]
        }"#;
        let m = parse_manifest_json(valid).expect("valid manifest");
        assert_eq!(m.id.as_str(), "demo-adapter");
        assert_eq!(m.args, vec!["--mode", "v1"]);
        assert_eq!(m.input_formats, vec!["json", "text"]);

        let bad_proto =
            r#"{"id":"x","name":"X","version":"1","protocol_version":2,"command":"./x"}"#;
        assert!(matches!(
            parse_manifest_json(bad_proto),
            Err(ManifestError::UnsupportedProtocol {
                found: 2,
                supported: 1
            })
        ));

        let escape_cmd =
            r#"{"id":"x","name":"X","version":"1","protocol_version":1,"command":"../evil"}"#;
        assert!(parse_manifest_json(escape_cmd).is_err());

        let abs_cmd =
            r#"{"id":"x","name":"X","version":"1","protocol_version":1,"command":"/bin/sh"}"#;
        assert!(parse_manifest_json(abs_cmd).is_err());

        let missing_name = r#"{"id":"x","version":"1","protocol_version":1,"command":"./x"}"#;
        assert!(parse_manifest_json(missing_name).is_err());
    }

    #[test]
    fn validates_success_output_and_rejects_invalid_outputs() {
        let ok = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Example request",
                "curl": "curl -G 'https://example.com/api' --data-urlencode 'id={{item_id}}'",
                "variables": [
                    { "name": "item_id", "type": "number", "value": "12345" }
                ]
            },
            "warnings": ["Heads up"]
        }"#;
        let AdapterOutput::Success(conv) =
            parse_and_validate_output(ok.as_bytes()).expect("valid output")
        else {
            panic!("expected success");
        };
        assert_eq!(conv.name, "Example request");
        assert_eq!(conv.variables.len(), 1);
        assert_eq!(conv.warnings, vec!["Heads up"]);

        let dup_vars = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Dup",
                "curl": "curl 'https://example.com/{{a}}'",
                "variables": [
                    { "name": "a", "type": "text" },
                    { "name": "a", "type": "text" }
                ]
            }
        }"#;
        assert!(parse_and_validate_output(dup_vars.as_bytes()).is_err());

        let bad_type = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "BadType",
                "curl": "curl 'https://example.com/{{a}}'",
                "variables": [{ "name": "a", "type": "boolean" }]
            }
        }"#;
        assert!(parse_and_validate_output(bad_type.as_bytes()).is_err());

        let missing_var = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Missing",
                "curl": "curl 'https://example.com/{{a}}'",
                "variables": []
            }
        }"#;
        assert!(parse_and_validate_output(missing_var.as_bytes()).is_err());

        let bad_curl = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "BadCurl",
                "curl": "curl 'https://example.com' | cat",
                "variables": []
            }
        }"#;
        assert!(parse_and_validate_output(bad_curl.as_bytes()).is_err());

        let leaked_secret = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Leak",
                "curl": "curl -H 'Authorization: Bearer super_secret_tok' 'https://example.com/{{tok}}'",
                "variables": [
                    { "name": "tok", "type": "secret", "value": "super_secret_tok" }
                ]
            }
        }"#;
        let err = parse_and_validate_output(leaked_secret.as_bytes()).unwrap_err();
        assert!(!err.contains("super_secret_tok"));
        assert!(err.contains("secret variable 'tok'"));

        // Секрет в ошибке невалидного cURL должен редактироваться (секреты извлекаются раньше парсинга cURL).
        let invalid_curl_with_secret = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "BadCurlLeak",
                "curl": "curl --bad-flag-super_secret_tok 'https://example.com/{{tok}}'",
                "variables": [
                    { "name": "tok", "type": "secret", "value": "super_secret_tok" }
                ]
            }
        }"#;
        let err = parse_and_validate_output(invalid_curl_with_secret.as_bytes()).unwrap_err();
        assert!(!err.contains("super_secret_tok"));

        // Секрет в названии запроса или обычной переменной отклоняется без раскрытия значения.
        let secret_in_name = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Token super_secret_tok",
                "curl": "curl 'https://example.com/{{tok}}'",
                "variables": [{ "name": "tok", "type": "secret", "value": "super_secret_tok" }]
            }
        }"#;
        let err = parse_and_validate_output(secret_in_name.as_bytes()).unwrap_err();
        assert!(!err.contains("super_secret_tok"));
        assert!(err.contains("request.name"));

        let secret_in_plain = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Ok",
                "curl": "curl 'https://example.com/{{tok}}?x={{plain}}'",
                "variables": [
                    { "name": "tok", "type": "secret", "value": "super_secret_tok" },
                    { "name": "plain", "type": "text", "value": "prefix-super_secret_tok" }
                ]
            }
        }"#;
        let err = parse_and_validate_output(secret_in_plain.as_bytes()).unwrap_err();
        assert!(!err.contains("super_secret_tok"));
        assert!(err.contains("non-secret variable 'plain'"));

        // Невалидный JSON не возвращает сырой текст stdout в диагностике.
        let bad_json_err = parse_and_validate_output(b"not-json secret-raw-dump-987").unwrap_err();
        assert!(!bad_json_err.contains("secret-raw-dump-987"));

        // `Debug`-вывод успешного результата скрывает значение секретной переменной.
        let safe_ok = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Safe",
                "curl": "curl -H 'Authorization: Bearer {{tok}}' 'https://example.com/'",
                "variables": [{ "name": "tok", "type": "secret", "value": "super_secret_tok" }]
            },
            "warnings": ["echo super_secret_tok"]
        }"#;
        let parsed_ok = parse_and_validate_output(safe_ok.as_bytes()).unwrap();
        let dbg = format!("{parsed_ok:?}");
        assert!(!dbg.contains("super_secret_tok"));

        // Адаптер объявил `exampleProviderEmail` как `text`, но общий классификатор повышает до `secret`.
        // А явно объявленный `secret` (`customField`) никогда не понижается до `text`.
        let promote_and_keep = r#"{
            "protocol_version": 1,
            "status": "success",
            "request": {
                "name": "Classify",
                "curl": "curl -H 'X-Email: {{exampleProviderEmail}}' -H 'X-C: {{customField}}' 'https://example.com/'",
                "variables": [
                    { "name": "exampleProviderEmail", "type": "text" },
                    { "name": "customField", "type": "secret" }
                ]
            }
        }"#;
        let AdapterOutput::Success(conv) =
            parse_and_validate_output(promote_and_keep.as_bytes()).unwrap()
        else {
            panic!("expected success");
        };
        assert_eq!(conv.variables[0].var_type, VariableType::Secret);
        assert_eq!(conv.variables[1].var_type, VariableType::Secret);
    }
}
