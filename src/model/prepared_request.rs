//! Единая модель подготовленного HTTP-запроса (`PreparedRequest`).
//!
//! И выполнение через системный `curl`, и формирование копируемого `Resolved cURL`
//! строятся строго из одного экземпляра `PreparedRequest`, чтобы исключить расхождения
//! между тем, что видит пользователь, и тем, что фактически отправляется на сервер.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::time::Duration;

use super::curl_parser::{CurlArg, ParsedToken, parse_curl_template};
use super::template::{
    escape_inside_single_quotes, find_invalid_placeholders, referenced_variable_names,
    substitute_json_placeholders, substitute_plain_placeholders,
};
use super::variable::{VariableDefinition, VariableType, VariableValue};

/// Таймаут подключения по умолчанию (секунды).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Общий таймаут выполнения запроса по умолчанию (секунды).
pub const DEFAULT_MAX_TIME: Duration = Duration::from_secs(60);
/// Разрешённые протоколы по умолчанию (строго HTTP и HTTPS).
pub const DEFAULT_ALLOWED_PROTOCOLS: &str = "=http,https";
/// Максимальный допустимый размер тела ответа (20 МиБ).
pub const MAX_RESPONSE_BYTES: usize = 20 * 1024 * 1024;
/// Лимит длины одной физической строки в конфигурации `curl --config -` (10 МиБ).
const MAX_CURL_CONFIG_VALUE_BYTES: usize = 9 * 1024 * 1024;

/// Предупреждение диагностики, не блокирующее выполнение.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestDiagnostic {
    pub message: String,
}

/// Ошибка подготовки запроса (синтаксис, переменные, JSON-контекст или безопасность).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareIssue {
    pub message: String,
    pub variable: Option<String>,
}

impl PrepareIssue {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            variable: None,
        }
    }

    pub fn for_variable(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            variable: Some(name.into()),
        }
    }
}

impl fmt::Display for PrepareIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Один проверенный аргумент подготовленного запроса в исходном порядке.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedArg {
    Request(String),
    Header(String),
    Data(String),
    DataRaw(String),
    DataBinary(String),
    DataUrlEncode(String),
    Json(String),
    Get,
    User(String),
    UserAgent(String),
    Cookie(String),
    Location,
    Compressed,
    ConnectTimeout(String),
    MaxTime(String),
    Silent,
    ShowError,
    Url { value: String, explicit_flag: bool },
}

/// Неизменяемый снимок шаблона и переменных, готовый к передаче в фоновый поток выполнения.
#[derive(Clone)]
pub struct RequestSnapshot {
    pub template: String,
    pub definitions: Vec<VariableDefinition>,
    pub values: BTreeMap<String, VariableValue>,
}

/// Готовый и провалидированный HTTP-запрос.
/// Реализация `Debug` не раскрывает значения секретов.
#[derive(Clone)]
pub struct PreparedRequest {
    pub args: Vec<PreparedArg>,
    pub display_method: String,
    pub url: String,
    pub proto: String,
    pub proto_redir: String,
    pub connect_timeout: Duration,
    pub max_time: Duration,
    pub uses_json: bool,
    pub diagnostics: Vec<RequestDiagnostic>,
    /// Список значений, которые необходимо скрывать в логах и диагностических сообщениях.
    secret_values: Vec<String>,
}

impl fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedRequest")
            .field("display_method", &self.display_method)
            .field("url", &redact_text(&self.url, &self.secret_values))
            .field("arg_count", &self.args.len())
            .field("connect_timeout", &self.connect_timeout)
            .field("max_time", &self.max_time)
            .field("uses_json", &self.uses_json)
            .field("secret_count", &self.secret_values.len())
            .finish()
    }
}

/// Разбирает шаблон, подставляет переменные с учётом контекста и проверяет инварианты безопасности.
pub fn prepare_request(
    template: &str,
    definitions: &[VariableDefinition],
    values: &BTreeMap<String, VariableValue>,
) -> Result<PreparedRequest, Vec<PrepareIssue>> {
    let mut issues = Vec::new();
    let mut secret_values = Vec::new();

    for invalid in find_invalid_placeholders(template) {
        issues.push(PrepareIssue::new(format!(
            "Invalid placeholder '{}': {}",
            invalid.raw, invalid.reason
        )));
    }

    let def_map: BTreeMap<&str, VariableType> = definitions
        .iter()
        .map(|d| (d.name.as_str(), d.var_type))
        .collect();

    for name in referenced_variable_names(template) {
        let Some(&var_type) = def_map.get(name.as_str()) else {
            issues.push(PrepareIssue::for_variable(
                name.clone(),
                format!("Undefined variable '{{{{{name}}}}}' in template."),
            ));
            continue;
        };
        let raw = values.get(&name).map_or("", VariableValue::as_str);
        if var_type == VariableType::Secret {
            push_secret(&mut secret_values, raw);
        }
        if let Err(reason) = var_type.validate_value(raw) {
            issues.push(PrepareIssue::for_variable(
                name.clone(),
                format!("Variable '{name}' ({var_type}): {reason}"),
            ));
        }
    }

    let parsed = match parse_curl_template(template) {
        Ok(p) => p,
        Err(err) => {
            issues.push(PrepareIssue::new(err.message()));
            return Err(issues);
        }
    };

    if !issues.is_empty() {
        return Err(issues);
    }

    // Первый проход: подставляем заголовки и определяем, использует ли запрос JSON.
    let mut resolved_headers: BTreeMap<usize, String> = BTreeMap::new();
    let mut uses_json_flag = false;
    let mut has_json_content_type = false;
    let mut use_get = false;

    for (idx, arg) in parsed.args.iter().enumerate() {
        match arg {
            CurlArg::Json(_) => uses_json_flag = true,
            CurlArg::Get => use_get = true,
            CurlArg::Header(tok) => match resolve_plain_and_validate(tok, values, "header") {
                Ok(h) => {
                    if let Err(msg) = validate_header_value(&h) {
                        issues.push(PrepareIssue::new(msg));
                    } else {
                        if is_json_content_type_header(&h) {
                            has_json_content_type = true;
                        }
                        collect_sensitive_header_secrets(&h, &mut secret_values);
                    }
                    resolved_headers.insert(idx, h);
                }
                Err(msg) => issues.push(PrepareIssue::new(msg)),
            },
            _ => {}
        }
    }

    let uses_json = uses_json_flag || has_json_content_type;
    let mut prepared_args = Vec::with_capacity(parsed.args.len());
    let mut explicit_method: Option<String> = None;
    let mut has_data = false;
    let mut url: Option<String> = None;
    let mut connect_timeout = DEFAULT_CONNECT_TIMEOUT;
    let mut max_time = DEFAULT_MAX_TIME;
    let mut proto = DEFAULT_ALLOWED_PROTOCOLS.to_string();
    let mut proto_redir = DEFAULT_ALLOWED_PROTOCOLS.to_string();
    let mut diagnostics = Vec::new();

    for (idx, arg) in parsed.args.iter().enumerate() {
        match arg {
            CurlArg::Request(tok) => {
                if let Ok(method) = resolve_plain_and_validate(tok, values, "request method") {
                    if let Err(msg) = validate_http_method(&method) {
                        issues.push(PrepareIssue::new(msg));
                    } else {
                        explicit_method = Some(method.clone());
                        prepared_args.push(PreparedArg::Request(method));
                    }
                } else if let Err(msg) = resolve_plain_and_validate(tok, values, "request method") {
                    issues.push(PrepareIssue::new(msg));
                }
            }
            CurlArg::Header(_) => {
                if let Some(h) = resolved_headers.remove(&idx) {
                    prepared_args.push(PreparedArg::Header(h));
                }
            }
            CurlArg::Data(tok) => {
                has_data = true;
                let resolved = if uses_json && !use_get {
                    resolve_json_checked(tok, values, &secret_values)
                } else {
                    resolve_plain_and_validate(tok, values, "data")
                };
                match resolved {
                    Ok(body) => {
                        if let Err(msg) = reject_leading_at(&body, "-d/--data") {
                            issues.push(PrepareIssue::new(msg));
                        } else if body.len() > MAX_CURL_CONFIG_VALUE_BYTES {
                            issues.push(PrepareIssue::new(
                                "Request body exceeds the 9 MiB limit for safe curl config execution.",
                            ));
                        } else {
                            prepared_args.push(PreparedArg::Data(body));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::DataRaw(tok) => {
                has_data = true;
                let resolved = if uses_json && !use_get {
                    resolve_json_checked(tok, values, &secret_values)
                } else {
                    resolve_plain_and_validate(tok, values, "--data-raw")
                };
                match resolved {
                    Ok(body) => {
                        if body.len() > MAX_CURL_CONFIG_VALUE_BYTES {
                            issues.push(PrepareIssue::new(
                                "Request body exceeds the 9 MiB limit for safe curl config execution.",
                            ));
                        } else {
                            prepared_args.push(PreparedArg::DataRaw(body));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::DataBinary(tok) => {
                has_data = true;
                let resolved = if uses_json && !use_get {
                    resolve_json_checked(tok, values, &secret_values)
                } else {
                    resolve_plain_and_validate(tok, values, "--data-binary")
                };
                match resolved {
                    Ok(body) => {
                        if let Err(msg) = reject_leading_at(&body, "--data-binary") {
                            issues.push(PrepareIssue::new(msg));
                        } else if body.len() > MAX_CURL_CONFIG_VALUE_BYTES {
                            issues.push(PrepareIssue::new(
                                "Request body exceeds the 9 MiB limit for safe curl config execution.",
                            ));
                        } else {
                            prepared_args.push(PreparedArg::DataBinary(body));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::DataUrlEncode(tok) => {
                has_data = true;
                match resolve_plain_and_validate(tok, values, "--data-urlencode") {
                    Ok(val) => {
                        if let Err(msg) = validate_data_urlencode(&val) {
                            issues.push(PrepareIssue::new(msg));
                        } else {
                            prepared_args.push(PreparedArg::DataUrlEncode(val));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::Json(tok) => {
                has_data = true;
                match resolve_json_checked(tok, values, &secret_values) {
                    Ok(body) => {
                        if let Err(msg) = reject_leading_at(&body, "--json") {
                            issues.push(PrepareIssue::new(msg));
                        } else if body.len() > MAX_CURL_CONFIG_VALUE_BYTES {
                            issues.push(PrepareIssue::new(
                                "JSON body exceeds the 9 MiB limit for safe curl config execution.",
                            ));
                        } else {
                            prepared_args.push(PreparedArg::Json(body));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::Get => prepared_args.push(PreparedArg::Get),
            CurlArg::User(tok) => match resolve_plain_and_validate(tok, values, "--user") {
                Ok(cred) => {
                    if let Err(msg) = reject_header_control_chars(&cred, "--user") {
                        issues.push(PrepareIssue::new(msg));
                    } else {
                        push_secret(&mut secret_values, &cred);
                        if let Some((_, pass)) = cred.split_once(':') {
                            push_secret(&mut secret_values, pass);
                        }
                        prepared_args.push(PreparedArg::User(cred));
                    }
                }
                Err(msg) => issues.push(PrepareIssue::new(msg)),
            },
            CurlArg::UserAgent(tok) => {
                match resolve_plain_and_validate(tok, values, "--user-agent") {
                    Ok(ua) => {
                        if let Err(msg) = reject_header_control_chars(&ua, "--user-agent") {
                            issues.push(PrepareIssue::new(msg));
                        } else {
                            prepared_args.push(PreparedArg::UserAgent(ua));
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::Cookie(tok) => match resolve_plain_and_validate(tok, values, "--cookie") {
                Ok(cookie) => {
                    if let Err(msg) = validate_cookie_string(&cookie) {
                        issues.push(PrepareIssue::new(msg));
                    } else {
                        push_secret(&mut secret_values, &cookie);
                        prepared_args.push(PreparedArg::Cookie(cookie));
                    }
                }
                Err(msg) => issues.push(PrepareIssue::new(msg)),
            },
            CurlArg::Location => prepared_args.push(PreparedArg::Location),
            CurlArg::Compressed => prepared_args.push(PreparedArg::Compressed),
            CurlArg::ConnectTimeout(tok) => {
                match resolve_plain_and_validate(tok, values, "--connect-timeout") {
                    Ok(raw) => match parse_timeout_seconds(&raw, "--connect-timeout") {
                        Ok(dur) => {
                            connect_timeout = dur;
                            prepared_args.push(PreparedArg::ConnectTimeout(raw));
                        }
                        Err(msg) => issues.push(PrepareIssue::new(msg)),
                    },
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::MaxTime(tok) => match resolve_plain_and_validate(tok, values, "--max-time") {
                Ok(raw) => match parse_timeout_seconds(&raw, "--max-time") {
                    Ok(dur) => {
                        max_time = dur;
                        prepared_args.push(PreparedArg::MaxTime(raw));
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                },
                Err(msg) => issues.push(PrepareIssue::new(msg)),
            },
            CurlArg::Silent => prepared_args.push(PreparedArg::Silent),
            CurlArg::ShowError => prepared_args.push(PreparedArg::ShowError),
            // Безопасные служебные флаги принимаются для повторного импорта Resolved,
            // но выводятся единообразно в начале эффективных параметров без дублирования.
            CurlArg::Disable | CurlArg::GlobOff => {}
            CurlArg::Proto(tok) => match resolve_plain_and_validate(tok, values, "--proto") {
                Ok(raw) => match validate_proto_spec(&raw, "--proto") {
                    Ok(norm) => proto = norm,
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                },
                Err(msg) => issues.push(PrepareIssue::new(msg)),
            },
            CurlArg::ProtoRedir(tok) => {
                match resolve_plain_and_validate(tok, values, "--proto-redir") {
                    Ok(raw) => match validate_proto_spec(&raw, "--proto-redir") {
                        Ok(norm) => proto_redir = norm,
                        Err(msg) => issues.push(PrepareIssue::new(msg)),
                    },
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
            CurlArg::Url(tok) | CurlArg::PositionalUrl(tok) => {
                let explicit_flag = matches!(arg, CurlArg::Url(_));
                match resolve_plain_and_validate(tok, values, "URL") {
                    Ok(u) => {
                        if let Err(msg) = validate_url(&u) {
                            issues.push(PrepareIssue::new(msg));
                        } else {
                            if u.contains('[')
                                || u.contains(']')
                                || u.contains('{')
                                || u.contains('}')
                            {
                                diagnostics.push(RequestDiagnostic {
                                    message: "URL contains '['/']' or '{'/'}' — globbing is disabled (--globoff) so CurlForge sends a single literal URL.".to_string(),
                                });
                            }
                            url = Some(u.clone());
                            prepared_args.push(PreparedArg::Url {
                                value: u,
                                explicit_flag,
                            });
                        }
                    }
                    Err(msg) => issues.push(PrepareIssue::new(msg)),
                }
            }
        }
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let final_url = url.ok_or_else(|| vec![PrepareIssue::new("No request URL found.")])?;
    let display_method = if let Some(m) = explicit_method {
        m.to_ascii_uppercase()
    } else if has_data && !use_get {
        "POST".to_string()
    } else {
        "GET".to_string()
    };

    Ok(PreparedRequest {
        args: prepared_args,
        display_method,
        url: final_url,
        proto,
        proto_redir,
        connect_timeout,
        max_time,
        uses_json,
        diagnostics,
        secret_values,
    })
}

impl PreparedRequest {
    /// Возвращает список секретных значений для маскирования ошибок и диагностики.
    pub fn secret_values(&self) -> &[String] {
        &self.secret_values
    }

    /// Проверяет, указаны ли пользователем таймауты подключения и общий таймаут.
    fn timeout_presence(&self) -> (bool, bool) {
        let mut has_connect = false;
        let mut has_max = false;
        for arg in &self.args {
            match arg {
                PreparedArg::ConnectTimeout(_) => has_connect = true,
                PreparedArg::MaxTime(_) => has_max = true,
                _ => {}
            }
        }
        (has_connect, has_max)
    }

    /// Формирует безопасную конфигурацию для передачи в `curl -q --config -` через stdin.
    /// Все значения экранируются в двойных кавычках; переводы строк и спецсимволы не могут
    /// создать новую директиву конфигурации. Секреты не попадают в argv процесса.
    pub fn to_curl_config(&self, headers_path: &str, metrics_path: &str) -> String {
        let mut cfg = String::with_capacity(512);
        // Эффективные ограничения безопасности совпадают с командой Resolved.
        cfg.push_str("globoff\n");
        push_config_kv(&mut cfg, "proto", &self.proto);
        push_config_kv(&mut cfg, "proto-redir", &self.proto_redir);
        // Внутренние параметры вывода curl (не попадают в Resolved).
        cfg.push_str("silent\n");
        cfg.push_str("show-error\n");
        cfg.push_str(&format!("max-filesize = \"{}\"\n", MAX_RESPONSE_BYTES));

        for arg in &self.args {
            match arg {
                PreparedArg::Request(v) => push_config_kv(&mut cfg, "request", v),
                PreparedArg::Header(v) => push_config_kv(&mut cfg, "header", v),
                PreparedArg::Data(v) => push_config_kv(&mut cfg, "data", v),
                PreparedArg::DataRaw(v) => push_config_kv(&mut cfg, "data-raw", v),
                PreparedArg::DataBinary(v) => push_config_kv(&mut cfg, "data-binary", v),
                PreparedArg::DataUrlEncode(v) => push_config_kv(&mut cfg, "data-urlencode", v),
                PreparedArg::Json(v) => push_config_kv(&mut cfg, "json", v),
                PreparedArg::Get => cfg.push_str("get\n"),
                PreparedArg::User(v) => push_config_kv(&mut cfg, "user", v),
                PreparedArg::UserAgent(v) => push_config_kv(&mut cfg, "user-agent", v),
                PreparedArg::Cookie(v) => push_config_kv(&mut cfg, "cookie", v),
                PreparedArg::Location => cfg.push_str("location\n"),
                PreparedArg::Compressed => cfg.push_str("compressed\n"),
                PreparedArg::ConnectTimeout(v) => push_config_kv(&mut cfg, "connect-timeout", v),
                PreparedArg::MaxTime(v) => push_config_kv(&mut cfg, "max-time", v),
                PreparedArg::Silent | PreparedArg::ShowError => {}
                PreparedArg::Url { value, .. } => push_config_kv(&mut cfg, "url", value),
            }
        }

        let (has_connect_timeout, has_max_time) = self.timeout_presence();
        if !has_connect_timeout {
            push_config_kv(
                &mut cfg,
                "connect-timeout",
                &format_duration_secs(self.connect_timeout),
            );
        }
        if !has_max_time {
            push_config_kv(&mut cfg, "max-time", &format_duration_secs(self.max_time));
        }

        push_config_kv(&mut cfg, "dump-header", headers_path);
        // Пишем метрики JSON строго в отдельный файл, не смешивая с телом и stderr.
        let write_out = format!("%output{{{metrics_path}}}%{{json}}");
        push_config_kv(&mut cfg, "write-out", &write_out);

        cfg
    }

    /// Формирует самостоятельную POSIX-совместимую cURL-команду для просмотра и копирования,
    /// включающую все эффективные параметры выполнения (кроме внутренних метрик и лимита ответа).
    /// Аргумент `-q` всегда стоит первым, чтобы отключить пользовательский `.curlrc`.
    pub fn to_resolved_curl(&self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.args.len() + 6);
        lines.push("--globoff".to_string());
        // Одинарные кавычки защищают ведущий `=` от раскрытия командных путей в zsh.
        lines.push(format!("--proto {}", quote_posix(&self.proto)));
        lines.push(format!("--proto-redir {}", quote_posix(&self.proto_redir)));

        for arg in &self.args {
            match arg {
                PreparedArg::Get => lines.push("-G".to_string()),
                PreparedArg::Location => lines.push("-L".to_string()),
                PreparedArg::Compressed => lines.push("--compressed".to_string()),
                PreparedArg::Silent => lines.push("-s".to_string()),
                PreparedArg::ShowError => lines.push("-S".to_string()),
                PreparedArg::Url {
                    value,
                    explicit_flag: _,
                } => {
                    // Всегда используем явный `--url`, чтобы URL не мог быть истолкован как флаг curl.
                    lines.push(format!("--url {}", quote_posix(value)));
                }
                PreparedArg::Request(v) => lines.push(format!("-X {}", quote_posix(v))),
                PreparedArg::Header(v) => lines.push(format!("-H {}", quote_posix(v))),
                PreparedArg::Data(v) => lines.push(format!("-d {}", quote_posix(v))),
                PreparedArg::DataRaw(v) => lines.push(format!("--data-raw {}", quote_posix(v))),
                PreparedArg::DataBinary(v) => {
                    lines.push(format!("--data-binary {}", quote_posix(v)))
                }
                PreparedArg::DataUrlEncode(v) => {
                    lines.push(format!("--data-urlencode {}", quote_posix(v)))
                }
                PreparedArg::Json(v) => lines.push(format!("--json {}", quote_posix(v))),
                PreparedArg::User(v) => lines.push(format!("-u {}", quote_posix(v))),
                PreparedArg::UserAgent(v) => lines.push(format!("-A {}", quote_posix(v))),
                PreparedArg::Cookie(v) => lines.push(format!("-b {}", quote_posix(v))),
                PreparedArg::ConnectTimeout(v) => {
                    lines.push(format!("--connect-timeout {}", quote_posix(v)))
                }
                PreparedArg::MaxTime(v) => lines.push(format!("-m {}", quote_posix(v))),
            }
        }

        let (has_connect_timeout, has_max_time) = self.timeout_presence();
        if !has_connect_timeout {
            lines.push(format!(
                "--connect-timeout {}",
                quote_posix(&format_duration_secs(self.connect_timeout))
            ));
        }
        if !has_max_time {
            lines.push(format!(
                "-m {}",
                quote_posix(&format_duration_secs(self.max_time))
            ));
        }

        let first_line = String::from("curl -q");
        let mut out = Vec::with_capacity(lines.len() + 1);
        out.push(first_line);
        for line in lines {
            out.push(format!("  {line}"));
        }
        out.join(" \\\n")
    }
}

/// Записывает пару `key = "escaped"` для формата `curl --config -`.
/// Согласно `man curl`, внутри двойных кавычек поддерживаются `\\`, `\"`, `\t`, `\n`, `\r`, `\v`.
pub fn push_config_kv(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = \"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{0b}' => out.push_str("\\v"),
            c => out.push(c),
        }
    }
    out.push_str("\"\n");
}

fn quote_posix(value: &str) -> String {
    format!("'{}'", escape_inside_single_quotes(value))
}

fn format_duration_secs(dur: Duration) -> String {
    let secs = dur.as_secs_f64();
    if secs.fract() == 0.0 {
        format!("{}", dur.as_secs())
    } else {
        format!("{secs:.3}")
    }
}

fn resolve_plain_and_validate(
    tok: &ParsedToken,
    values: &BTreeMap<String, VariableValue>,
    context: &str,
) -> Result<String, String> {
    let resolved = substitute_plain_placeholders(&tok.value, &tok.placeholders, values)?;
    if resolved.contains('\0') {
        return Err(format!("Null byte is not allowed in {context}."));
    }
    Ok(resolved)
}

fn resolve_json_checked(
    tok: &ParsedToken,
    values: &BTreeMap<String, VariableValue>,
    secret_values: &[String],
) -> Result<String, String> {
    let resolved = substitute_json_placeholders(&tok.value, &tok.placeholders, values)
        .map_err(|e| redact_text(&e.to_string(), secret_values))?;
    if resolved.contains('\0') {
        return Err("Null byte is not allowed in JSON body.".to_string());
    }
    Ok(resolved)
}

fn is_json_content_type_header(header: &str) -> bool {
    let Some((name, val)) = header.split_once(':') else {
        return false;
    };
    if !name.trim().eq_ignore_ascii_case("content-type") {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    lower.contains("application/json") || lower.contains("+json")
}

fn collect_sensitive_header_secrets(header: &str, secrets: &mut Vec<String>) {
    let Some((name, raw_val)) = header.split_once(':') else {
        return;
    };
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
    ) {
        let val = raw_val.trim();
        push_secret(secrets, val);
        if let Some((_, token)) = val.split_once(' ') {
            push_secret(secrets, token.trim());
        }
    }
}

fn push_secret(secrets: &mut Vec<String>, candidate: &str) {
    if candidate.is_empty() {
        return;
    }
    if !secrets.iter().any(|s| s == candidate) {
        secrets.push(candidate.to_string());
    }
}

/// Расширяет список секретов прямым и URL-кодированным представлениями (`%XX`, `%xx` и `+`).
pub fn expand_secret_variants(secrets: &[String]) -> Vec<String> {
    let mut variants = Vec::with_capacity(secrets.len());
    let mut seen = HashSet::new();
    for raw in secrets {
        if raw.is_empty() {
            continue;
        }
        let upper = percent_encode_secret(raw, true, false);
        let lower = percent_encode_secret(raw, false, false);
        let form_upper = percent_encode_secret(raw, true, true);
        let form_lower = percent_encode_secret(raw, false, true);
        for candidate in [raw.clone(), upper, lower, form_upper, form_lower] {
            if !candidate.is_empty() && seen.insert(candidate.clone()) {
                variants.push(candidate);
            }
        }
    }
    variants.sort_by_key(|s| std::cmp::Reverse(s.len()));
    variants
}

fn percent_encode_secret(raw: &str, upper_hex: bool, space_as_plus: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if space_as_plus && b == b' ' {
            out.push('+');
        } else if upper_hex {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

/// Скрывает известные значения секретов (прямые и URL-кодированные) в строках ошибок и диагностики.
pub fn redact_text(input: &str, secrets: &[String]) -> String {
    if secrets.is_empty() || input.is_empty() {
        return input.to_string();
    }
    // Сначала заменяем более длинные варианты, чтобы не оставлять частичные фрагменты.
    let ordered = expand_secret_variants(secrets);
    let mut out = input.to_string();
    for secret in ordered {
        if out.contains(&secret) {
            out = out.replace(&secret, "[REDACTED]");
        }
    }
    out
}

fn reject_leading_at(value: &str, flag: &str) -> Result<(), String> {
    if value.starts_with('@') {
        return Err(format!(
            "Reading local files via '@file' in '{flag}' is disabled for security. Use --data-raw to send a literal '@'."
        ));
    }
    Ok(())
}

fn validate_data_urlencode(value: &str) -> Result<(), String> {
    if value.starts_with('@') {
        return Err(
            "Reading local files via '@file' in '--data-urlencode' is disabled for security."
                .to_string(),
        );
    }
    let prefix = match value.find('=') {
        Some(idx) => &value[..idx],
        None => value,
    };
    if prefix.contains('@') {
        return Err(
            "Reading local files via 'name@file' in '--data-urlencode' is disabled for security."
                .to_string(),
        );
    }
    Ok(())
}

fn validate_header_value(header: &str) -> Result<(), String> {
    reject_leading_at(header, "-H/--header")?;
    reject_header_control_chars(header, "HTTP header")?;
    if !header.contains(':') && !header.contains(';') {
        return Err("HTTP header must use 'Name: value' format.".to_string());
    }
    Ok(())
}

fn reject_header_control_chars(value: &str, label: &str) -> Result<(), String> {
    for ch in value.chars() {
        let code = ch as u32;
        if code == 0x7f || (code < 0x20 && ch != '\t') {
            return Err(format!(
                "Control character (0x{code:02x}) is not allowed in {label}."
            ));
        }
    }
    Ok(())
}

fn validate_cookie_string(value: &str) -> Result<(), String> {
    reject_header_control_chars(value, "Cookie")?;
    if value.is_empty() || !value.contains('=') {
        return Err(
            "Cookie option '-b/--cookie' must be an inline 'name=value' string (cookie files are disabled for security)."
                .to_string(),
        );
    }
    Ok(())
}

fn validate_http_method(method: &str) -> Result<(), String> {
    if method.is_empty() {
        return Err("HTTP method cannot be empty.".to_string());
    }
    let valid = method
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
    if !valid {
        return Err("HTTP method contains invalid characters.".to_string());
    }
    Ok(())
}

fn validate_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("Request URL cannot be empty.".to_string());
    }
    if url.starts_with('-') {
        return Err("Request URL cannot start with '-' (use an HTTP or HTTPS URL).".to_string());
    }
    for ch in url.chars() {
        let code = ch as u32;
        if code < 0x20 || code == 0x7f {
            return Err(format!(
                "Control character (0x{code:02x}) is not allowed in URL."
            ));
        }
    }
    if url.chars().any(char::is_whitespace) {
        return Err("URL cannot contain unencoded whitespace characters.".to_string());
    }
    if let Some((scheme, _)) = url.split_once("://") {
        let lower = scheme.to_ascii_lowercase();
        if lower != "http" && lower != "https" {
            return Err(format!(
                "Protocol '{scheme}://' is not allowed. Only HTTP and HTTPS are supported."
            ));
        }
    }
    Ok(())
}

fn validate_proto_spec(raw: &str, flag: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let Some(list) = trimmed.strip_prefix('=') else {
        return Err(format!(
            "Option '{flag}' must start with '=' and allow only http/https (for example: '=http,https')."
        ));
    };
    if list.is_empty() {
        return Err(format!(
            "Option '{flag}' must specify at least one allowed protocol ('http' or 'https')."
        ));
    }
    let mut allow_http = false;
    let mut allow_https = false;
    for part in list.split(',') {
        match part.trim().to_ascii_lowercase().as_str() {
            "http" => allow_http = true,
            "https" => allow_https = true,
            other => {
                return Err(format!(
                    "Protocol '{other}' in '{flag}' is not allowed. Only HTTP and HTTPS are supported."
                ));
            }
        }
    }
    let normalized = match (allow_http, allow_https) {
        (true, true) => "=http,https",
        (true, false) => "=http",
        (false, true) => "=https",
        (false, false) => {
            return Err(format!("Option '{flag}' must allow 'http' or 'https'."));
        }
    };
    Ok(normalized.to_string())
}

fn parse_timeout_seconds(raw: &str, flag: &str) -> Result<Duration, String> {
    let val: f64 = raw
        .parse()
        .map_err(|_| format!("Invalid timeout value for '{flag}'. Expected positive seconds."))?;
    if !val.is_finite() || val <= 0.0 || val > 86_400.0 || raw.contains(' ') {
        return Err(format!(
            "Invalid timeout value for '{flag}'. Expected a number between 0 and 86400 seconds."
        ));
    }
    Ok(Duration::from_secs_f64(val))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs(items: &[(&str, VariableType)]) -> Vec<VariableDefinition> {
        items
            .iter()
            .map(|(n, t)| VariableDefinition::new(*n, *t))
            .collect()
    }

    fn vals(items: &[(&str, &str)]) -> BTreeMap<String, VariableValue> {
        items
            .iter()
            .map(|(k, v)| ((*k).to_string(), VariableValue::new(*v)))
            .collect()
    }

    #[test]
    fn resolves_nested_json_strings_and_standalone_values_properly() {
        let tpl = r#"curl 'https://api.example.com/stats' -H 'Content-Type: application/json' -d '{"name":"{{name}}","item_id":{{item_id}},"ok":{{ok}}}'"#;
        let prepared = prepare_request(
            tpl,
            &defs(&[
                ("name", VariableType::Text),
                ("item_id", VariableType::Number),
                ("ok", VariableType::Text),
            ]),
            &vals(&[
                ("name", r#"John "Smith""#),
                ("item_id", "12345"),
                ("ok", "true"),
            ]),
        )
        .expect("should prepare");

        let body = prepared.args.iter().find_map(|a| match a {
            PreparedArg::Data(b) => Some(b.as_str()),
            _ => None,
        });
        assert_eq!(
            body,
            Some(r#"{"name":"John \"Smith\"","item_id":12345,"ok":true}"#)
        );
        assert!(
            prepared
                .to_resolved_curl()
                .contains(r#"-d '{"name":"John \"Smith\"","item_id":12345,"ok":true}'"#)
        );
    }

    #[test]
    fn rejects_ambiguous_and_invalid_json_variable_contexts() {
        let tpl = r#"curl 'https://api.example.com' -H 'Content-Type: application/json' -d '{"n":{{n}}}'"#;
        let err = prepare_request(
            tpl,
            &defs(&[("n", VariableType::Text)]),
            &vals(&[("n", "not_json")]),
        )
        .expect_err("should reject bare non-json");
        assert!(err[0].message.contains("standalone JSON value"));

        let glued = r#"curl 'https://api.example.com' -H 'Content-Type: application/json' -d '{"n":12{{n}}}'"#;
        assert!(
            prepare_request(
                glued,
                &defs(&[("n", VariableType::Number)]),
                &vals(&[("n", "34")])
            )
            .is_err()
        );
    }

    #[test]
    fn handles_literal_braces_in_variable_values_without_rescanning() {
        let tpl = r#"curl 'https://api.example.com' -H 'Content-Type: application/json' -d '{"a":"{{a}}","b":"{{b}}"}'"#;
        let prepared = prepare_request(
            tpl,
            &defs(&[("a", VariableType::Text), ("b", VariableType::Text)]),
            &vals(&[("a", "{{b}}"), ("b", "REAL")]),
        )
        .unwrap();
        let body = prepared.args.iter().find_map(|a| match a {
            PreparedArg::Data(b) => Some(b.as_str()),
            _ => None,
        });
        assert_eq!(body, Some(r#"{"a":"{{b}}","b":"REAL"}"#));
    }

    #[test]
    fn blocks_file_reads_and_option_injection_after_substitution() {
        let cases = [
            (
                r#"curl 'https://example.com' -d '{{payload}}'"#,
                vec![("payload", VariableType::Text)],
                vec![("payload", "@/etc/passwd")],
            ),
            (
                r#"curl 'https://example.com' --data-binary '{{payload}}'"#,
                vec![("payload", VariableType::Text)],
                vec![("payload", "@/etc/passwd")],
            ),
            (
                r#"curl 'https://example.com' --data-urlencode '{{payload}}'"#,
                vec![("payload", VariableType::Text)],
                vec![("payload", "f@/etc/passwd")],
            ),
            (
                r#"curl 'https://example.com' -H '{{hdr}}'"#,
                vec![("hdr", VariableType::Text)],
                vec![("hdr", "@/etc/passwd")],
            ),
            (
                r#"curl 'https://example.com' -H 'X-A: {{v}}'"#,
                vec![("v", VariableType::Text)],
                vec![("v", "ok\r\nX-Evil: 1")],
            ),
            (
                r#"curl 'https://example.com' -b '{{ck}}'"#,
                vec![("ck", VariableType::Text)],
                vec![("ck", "/tmp/cookies.txt")],
            ),
            (
                r#"curl '{{url}}'"#,
                vec![("url", VariableType::Text)],
                vec![("url", "file:///etc/passwd")],
            ),
        ];

        for (tpl, d, v) in cases {
            assert!(
                prepare_request(tpl, &defs(&d), &vals(&v)).is_err(),
                "expected rejection for {tpl} with {v:?}"
            );
        }
    }

    #[test]
    fn variable_value_cannot_become_a_new_curl_flag() {
        let tpl = "curl 'https://example.com' -H 'X-Test: {{v}}'";
        let prepared = prepare_request(
            tpl,
            &defs(&[("v", VariableType::Text)]),
            &vals(&[("v", "--output /tmp/pwned")]),
        )
        .expect("literal flag text inside header value is safe");
        let cfg = prepared.to_curl_config("/tmp/h", "/tmp/m");
        assert!(cfg.contains(r#"header = "X-Test: --output /tmp/pwned""#));
        assert!(!cfg.contains("\noutput"));
    }

    #[test]
    fn config_escaping_prevents_directive_injection() {
        let mut cfg = String::new();
        push_config_kv(
            &mut cfg,
            "header",
            "X-Test: ok\noutput = \"/tmp/evil\"\r\t\"\\",
        );
        assert_eq!(cfg.lines().count(), 1);
        assert!(cfg.contains("\\noutput = \\\"/tmp/evil\\\"\\r\\t\\\"\\\\"));
    }

    #[test]
    fn redacts_secrets_in_text_and_debug_output() {
        let tpl = "curl 'https://example.com' -H 'Authorization: Bearer {{tok}}'";
        let prepared = prepare_request(
            tpl,
            &defs(&[("tok", VariableType::Secret)]),
            &vals(&[("tok", "super_secret_abc123")]),
        )
        .unwrap();
        let dbg = format!("{prepared:?}");
        assert!(!dbg.contains("super_secret_abc123"));
        let msg = redact_text("failed with super_secret_abc123!", prepared.secret_values());
        assert_eq!(msg, "failed with [REDACTED]!");
    }

    #[test]
    fn emits_globoff_diagnostic_for_brackets_in_url() {
        let prepared = prepare_request(
            "curl 'https://example.com/items[1-3]'",
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(!prepared.diagnostics.is_empty());
        assert!(prepared.diagnostics[0].message.contains("globbing"));
    }

    #[test]
    fn resolved_includes_effective_flags_without_internal_options_and_round_trips() {
        let tpl = "curl -L 'https://api.example.com/items' -H 'X-A: 1' --connect-timeout 5";
        let prepared = prepare_request(tpl, &[], &BTreeMap::new()).unwrap();
        let resolved = prepared.to_resolved_curl();

        assert!(resolved.starts_with(
            "curl -q \\\n  --globoff \\\n  --proto '=http,https' \\\n  --proto-redir '=http,https'"
        ));
        assert!(resolved.contains("--connect-timeout '5'"));
        assert_eq!(resolved.matches("--connect-timeout").count(), 1);
        assert!(resolved.contains("-m '60'"));
        assert!(!resolved.contains("max-filesize"));
        assert!(!resolved.contains("dump-header"));
        assert!(!resolved.contains("write-out"));
        assert!(!resolved.contains("%output"));

        // Повторный импорт Resolved должен быть полностью идемпотентным.
        let re_prepared = prepare_request(&resolved, &[], &BTreeMap::new()).unwrap();
        assert_eq!(re_prepared.to_resolved_curl(), resolved);
    }

    #[test]
    fn rejects_unsafe_proto_and_proto_redir_overrides() {
        for bad in [
            "curl --proto 'all' 'https://example.com'",
            "curl --proto 'http,https' 'https://example.com'",
            "curl --proto '=http,file' 'https://example.com'",
            "curl --proto-redir '=ftp' 'https://example.com'",
            "curl --proto '=https,{{p}}' 'https://example.com'",
        ] {
            assert!(
                prepare_request(
                    bad,
                    &defs(&[("p", VariableType::Text)]),
                    &vals(&[("p", "gopher")]),
                )
                .is_err(),
                "expected rejection for: {bad}"
            );
        }
    }

    #[test]
    fn rejects_leading_dash_url_and_always_emits_explicit_url_flag() {
        // URL, начинающийся с дефиса, должен отклоняться как для позиционного аргумента, так и для `--url`.
        for (tpl, v) in [
            ("curl '{{url}}'", vec![("url", "-o/tmp/pwned")]),
            ("curl '{{url}}'", vec![("url", "--output=/tmp/pwned")]),
            ("curl '{{url}}'", vec![("url", "-")]),
            ("curl --url '{{url}}'", vec![("url", "-o/tmp/pwned")]),
            ("curl -- '-o/tmp/pwned'", vec![]),
        ] {
            let err = prepare_request(tpl, &defs(&[("url", VariableType::Text)]), &vals(&v))
                .expect_err(&format!("expected rejection for {tpl} with {v:?}"));
            assert!(
                err.iter().any(|i| i.message.contains("start with '-'")),
                "unexpected error for {tpl} with {v:?}: {err:?}"
            );
        }

        // Обычный позиционный URL в Resolved всегда выводится через явный `--url` и проходит повторный импорт.
        let prepared = prepare_request("curl 'https://api.example.com/v1'", &[], &BTreeMap::new())
            .expect("valid positional URL should succeed");
        let resolved = prepared.to_resolved_curl();
        assert!(resolved.contains("  --url 'https://api.example.com/v1'"));
        let reparsed = prepare_request(&resolved, &[], &BTreeMap::new()).unwrap();
        assert_eq!(reparsed.to_resolved_curl(), resolved);
        assert_eq!(reparsed.url, prepared.url);
    }
}
