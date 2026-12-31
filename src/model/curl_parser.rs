//! Статический лексер, парсер и форматтер одной cURL-команды без запуска shell.
//!
//! Разбирает только подмножество параметров HTTP API по строгому разрешительному списку.
//! Любые конструкции shell (`|`, `&&`, `;`, `>`, `$(...)`, `` `...` ``, `$VAR` вне одинарных
//! кавычек), несколько команд и опасные флаги curl отклоняются с понятной диагностикой.

use std::fmt;
use std::ops::Range;

use super::template::escape_inside_single_quotes;
use super::variable::validate_variable_name;

/// Ссылка на валидный плейсхолдер `{{name}}` внутри уже декодированного значения токена.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenPlaceholder {
    /// Диапазон байтов `{{name}}` в строке `ParsedToken::value`.
    pub range: Range<usize>,
    pub name: String,
}

/// Один декодированный аргумент cURL-команды вместе с позициями переменных шаблона.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedToken {
    pub value: String,
    pub placeholders: Vec<TokenPlaceholder>,
    /// `true`, если токен был явно заключён в кавычки (нужно для сохранения пустых `''`).
    pub was_quoted: bool,
}

impl ParsedToken {
    /// Проверяет, содержит ли токен хотя бы один валидный плейсхолдер.
    pub fn has_placeholders(&self) -> bool {
        !self.placeholders.is_empty()
    }

    /// Возвращает подтокен, начиная с байтового смещения `offset`, сохраняя смещения плейсхолдеров.
    fn slice_from(&self, offset: usize) -> Self {
        let value = self.value[offset..].to_string();
        let placeholders = self
            .placeholders
            .iter()
            .filter(|ph| ph.range.start >= offset)
            .map(|ph| TokenPlaceholder {
                range: (ph.range.start - offset)..(ph.range.end - offset),
                name: ph.name.clone(),
            })
            .collect();
        Self {
            value,
            placeholders,
            was_quoted: self.was_quoted,
        }
    }
}

/// Поддерживаемые аргументы cURL в порядке появления в команде.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurlArg {
    /// `-X`, `--request`
    Request(ParsedToken),
    /// `-H`, `--header`
    Header(ParsedToken),
    /// `-d`, `--data`
    Data(ParsedToken),
    /// `--data-raw` (не интерпретирует ведущий `@` как чтение файла)
    DataRaw(ParsedToken),
    /// `--data-binary`
    DataBinary(ParsedToken),
    /// `--data-urlencode`
    DataUrlEncode(ParsedToken),
    /// `--json`
    Json(ParsedToken),
    /// `-G`, `--get`
    Get,
    /// `-u`, `--user`
    User(ParsedToken),
    /// `-A`, `--user-agent`
    UserAgent(ParsedToken),
    /// `-b`, `--cookie`
    Cookie(ParsedToken),
    /// `-L`, `--location`
    Location,
    /// `--compressed`
    Compressed,
    /// `--connect-timeout`
    ConnectTimeout(ParsedToken),
    /// `-m`, `--max-time`
    MaxTime(ParsedToken),
    /// `-s`, `--silent`
    Silent,
    /// `-S`, `--show-error`
    ShowError,
    /// `-q`, `--disable` (отключает загрузку `.curlrc`)
    Disable,
    /// `-g`, `--globoff` (отключает URL globbing)
    GlobOff,
    /// `--proto` (допускаются только протоколы `http`/`https`)
    Proto(ParsedToken),
    /// `--proto-redir` (допускаются только протоколы `http`/`https`)
    ProtoRedir(ParsedToken),
    /// `--url`
    Url(ParsedToken),
    /// Позиционный URL (разрешён только один за команду)
    PositionalUrl(ParsedToken),
}

impl CurlArg {
    /// Возвращает строковое представление флага для диагностики и форматирования.
    pub fn flag_name(&self) -> &'static str {
        match self {
            Self::Request(_) => "-X",
            Self::Header(_) => "-H",
            Self::Data(_) => "-d",
            Self::DataRaw(_) => "--data-raw",
            Self::DataBinary(_) => "--data-binary",
            Self::DataUrlEncode(_) => "--data-urlencode",
            Self::Json(_) => "--json",
            Self::Get => "-G",
            Self::User(_) => "-u",
            Self::UserAgent(_) => "-A",
            Self::Cookie(_) => "-b",
            Self::Location => "-L",
            Self::Compressed => "--compressed",
            Self::ConnectTimeout(_) => "--connect-timeout",
            Self::MaxTime(_) => "-m",
            Self::Silent => "-s",
            Self::ShowError => "-S",
            Self::Disable => "-q",
            Self::GlobOff => "--globoff",
            Self::Proto(_) => "--proto",
            Self::ProtoRedir(_) => "--proto-redir",
            Self::Url(_) => "--url",
            Self::PositionalUrl(_) => "",
        }
    }
}

/// Успешно разобранная одна cURL-команда.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCurl {
    pub args: Vec<CurlArg>,
}

/// Причина ошибки разбора cURL-команды.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    EmptyCommand,
    NotCurlCommand(String),
    UnclosedQuote(char),
    DanglingEscape,
    ForbiddenShellSyntax(String),
    MultipleCommands,
    MissingOptionValue(String),
    UnsupportedOption { flag: String, reason: String },
    MultipleUrls,
    MissingUrl,
    UnexpectedPositional(String),
}

impl ParseError {
    /// Возвращает понятное пользователю сообщение об ошибке.
    pub fn message(&self) -> String {
        match self {
            Self::EmptyCommand => "Command is empty. Paste a cURL command to begin.".to_string(),
            Self::NotCurlCommand(cmd) => {
                format!("Only a single 'curl' command is supported (found '{cmd}').")
            }
            Self::UnclosedQuote(q) => format!("Unclosed quote ({q}) in cURL command."),
            Self::DanglingEscape => {
                "Trailing backslash '\\' at the end of the command.".to_string()
            }
            Self::ForbiddenShellSyntax(desc) => format!(
                "Unsupported shell syntax ({desc}). CurlForge runs a single static curl command without a shell."
            ),
            Self::MultipleCommands => {
                "Only a single cURL command is allowed per request. Use '\\' to continue lines."
                    .to_string()
            }
            Self::MissingOptionValue(flag) => format!("Option '{flag}' requires a value."),
            Self::UnsupportedOption { flag, reason } => {
                format!("Unsupported option '{flag}': {reason}")
            }
            Self::MultipleUrls => "Only one target URL is allowed per request.".to_string(),
            Self::MissingUrl => "No request URL found in cURL command.".to_string(),
            Self::UnexpectedPositional(tok) => {
                format!("Unexpected extra argument '{tok}'. Only one URL is allowed.")
            }
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// Разбирает одну cURL-команду из текста шаблона.
pub fn parse_curl_template(input: &str) -> Result<ParsedCurl, ParseError> {
    let tokens = lex_static_command(input)?;
    if tokens.is_empty() {
        return Err(ParseError::EmptyCommand);
    }

    let first = &tokens[0];
    if first.value != "curl" {
        return Err(ParseError::NotCurlCommand(first.value.clone()));
    }

    let mut args = Vec::new();
    let mut url_count = 0usize;
    let mut after_double_dash = false;
    let mut i = 1;

    while i < tokens.len() {
        let tok = &tokens[i];
        i += 1;

        // Кавычки являются синтаксисом shell и не попадают в argv: после декодирования
        // `'-X'` должен разбираться как флаг, если не указан разделитель `--`.
        if after_double_dash || !tok.value.starts_with('-') || tok.value == "-" {
            if tok.value.starts_with('-') && !after_double_dash {
                return Err(unsupported_option_error(&tok.value));
            }
            url_count += 1;
            if url_count > 1 {
                return Err(if looks_like_url(&tok.value) || tok.has_placeholders() {
                    ParseError::MultipleUrls
                } else {
                    ParseError::UnexpectedPositional(tok.value.clone())
                });
            }
            args.push(CurlArg::PositionalUrl(tok.clone()));
            continue;
        }

        if tok.value == "--" {
            after_double_dash = true;
            continue;
        }

        if tok.value.starts_with("--") {
            let (flag, inline_value) = match tok.value.find('=') {
                Some(eq_idx) => (&tok.value[..eq_idx], Some(tok.slice_from(eq_idx + 1))),
                None => (tok.value.as_str(), None),
            };

            let mut take_value = || -> Result<ParsedToken, ParseError> {
                if let Some(val) = inline_value.clone() {
                    return Ok(val);
                }
                if i >= tokens.len() {
                    return Err(ParseError::MissingOptionValue(flag.to_string()));
                }
                let next = tokens[i].clone();
                i += 1;
                Ok(next)
            };

            let ensure_no_value = |flag: &str| -> Result<(), ParseError> {
                if inline_value.is_some() {
                    return Err(ParseError::UnsupportedOption {
                        flag: flag.to_string(),
                        reason: "this flag does not accept a value.".to_string(),
                    });
                }
                Ok(())
            };

            match flag {
                "--request" => args.push(CurlArg::Request(take_value()?)),
                "--header" => args.push(CurlArg::Header(take_value()?)),
                "--data" | "--data-ascii" => {
                    if flag == "--data-ascii" {
                        return Err(unsupported_option_error(flag));
                    }
                    args.push(CurlArg::Data(take_value()?));
                }
                "--data-raw" => args.push(CurlArg::DataRaw(take_value()?)),
                "--data-binary" => args.push(CurlArg::DataBinary(take_value()?)),
                "--data-urlencode" => args.push(CurlArg::DataUrlEncode(take_value()?)),
                "--json" => args.push(CurlArg::Json(take_value()?)),
                "--get" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::Get);
                }
                "--user" => args.push(CurlArg::User(take_value()?)),
                "--user-agent" => args.push(CurlArg::UserAgent(take_value()?)),
                "--cookie" => args.push(CurlArg::Cookie(take_value()?)),
                "--location" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::Location);
                }
                "--compressed" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::Compressed);
                }
                "--connect-timeout" => args.push(CurlArg::ConnectTimeout(take_value()?)),
                "--max-time" => args.push(CurlArg::MaxTime(take_value()?)),
                "--silent" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::Silent);
                }
                "--show-error" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::ShowError);
                }
                "--disable" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::Disable);
                }
                "--globoff" => {
                    ensure_no_value(flag)?;
                    args.push(CurlArg::GlobOff);
                }
                "--proto" => args.push(CurlArg::Proto(take_value()?)),
                "--proto-redir" => args.push(CurlArg::ProtoRedir(take_value()?)),
                "--url" => {
                    url_count += 1;
                    if url_count > 1 {
                        return Err(ParseError::MultipleUrls);
                    }
                    args.push(CurlArg::Url(take_value()?));
                }
                _ => return Err(unsupported_option_error(flag)),
            }
            continue;
        }

        // Короткие флаги: поддерживаем склейки вроде `-sSL` и значения без пробела `-XPOST`.
        let chars: Vec<(usize, char)> = tok.value[1..].char_indices().collect();
        let mut idx = 0;
        while idx < chars.len() {
            let (rel_byte, ch) = chars[idx];
            let abs_after_flag = 1 + rel_byte + ch.len_utf8();

            let take_short_value =
                |flag_label: &str, i: &mut usize| -> Result<ParsedToken, ParseError> {
                    if abs_after_flag < tok.value.len() {
                        return Ok(tok.slice_from(abs_after_flag));
                    }
                    if *i >= tokens.len() {
                        return Err(ParseError::MissingOptionValue(flag_label.to_string()));
                    }
                    let next = tokens[*i].clone();
                    *i += 1;
                    Ok(next)
                };

            match ch {
                'G' => args.push(CurlArg::Get),
                'L' => args.push(CurlArg::Location),
                's' => args.push(CurlArg::Silent),
                'S' => args.push(CurlArg::ShowError),
                'q' => args.push(CurlArg::Disable),
                'g' => args.push(CurlArg::GlobOff),
                'X' => {
                    args.push(CurlArg::Request(take_short_value("-X", &mut i)?));
                    break;
                }
                'H' => {
                    args.push(CurlArg::Header(take_short_value("-H", &mut i)?));
                    break;
                }
                'd' => {
                    args.push(CurlArg::Data(take_short_value("-d", &mut i)?));
                    break;
                }
                'u' => {
                    args.push(CurlArg::User(take_short_value("-u", &mut i)?));
                    break;
                }
                'A' => {
                    args.push(CurlArg::UserAgent(take_short_value("-A", &mut i)?));
                    break;
                }
                'b' => {
                    args.push(CurlArg::Cookie(take_short_value("-b", &mut i)?));
                    break;
                }
                'm' => {
                    args.push(CurlArg::MaxTime(take_short_value("-m", &mut i)?));
                    break;
                }
                other => {
                    let flag = format!("-{other}");
                    return Err(unsupported_option_error(&flag));
                }
            }
            idx += 1;
        }
    }

    if url_count == 0 {
        return Err(ParseError::MissingUrl);
    }

    Ok(ParsedCurl { args })
}

/// Форматирует валидную cURL-команду в читаемый многострочный вид,
/// сохраняя порядок аргументов, их значения и все плейсхолдеры `{{name}}`.
pub fn format_curl_command(input: &str) -> Result<String, ParseError> {
    let parsed = parse_curl_template(input)?;
    let mut lines: Vec<String> = Vec::with_capacity(parsed.args.len() + 1);
    let mut first_line = String::from("curl");

    // Короткие булевы флаги без значений можно компактно группировать рядом с `curl`.
    let mut pending_bools: Vec<&'static str> = Vec::new();
    let mut arg_lines: Vec<String> = Vec::new();

    for arg in &parsed.args {
        match arg {
            CurlArg::Get
            | CurlArg::Location
            | CurlArg::Silent
            | CurlArg::ShowError
            | CurlArg::Disable
            | CurlArg::GlobOff => {
                if arg_lines.is_empty() {
                    pending_bools.push(arg.flag_name());
                } else {
                    arg_lines.push(arg.flag_name().to_string());
                }
            }
            CurlArg::Proto(tok) => {
                arg_lines.push(format!("--proto {}", format_template_token(tok)));
            }
            CurlArg::ProtoRedir(tok) => {
                arg_lines.push(format!("--proto-redir {}", format_template_token(tok)));
            }
            CurlArg::Compressed => {
                if arg_lines.is_empty() {
                    pending_bools.push("--compressed");
                } else {
                    arg_lines.push("--compressed".to_string());
                }
            }
            CurlArg::PositionalUrl(tok) => {
                let formatted = format_template_token(tok);
                if arg_lines.is_empty() {
                    if !pending_bools.is_empty() {
                        first_line.push(' ');
                        first_line.push_str(&pending_bools.join(" "));
                        pending_bools.clear();
                    }
                    first_line.push(' ');
                    first_line.push_str(&formatted);
                } else {
                    arg_lines.push(formatted);
                }
            }
            CurlArg::Url(tok) => {
                arg_lines.push(format!("--url {}", format_template_token(tok)));
            }
            CurlArg::Request(tok) => {
                arg_lines.push(format!("-X {}", format_template_token(tok)));
            }
            CurlArg::Header(tok) => {
                arg_lines.push(format!("-H {}", format_template_token(tok)));
            }
            CurlArg::Data(tok) => {
                arg_lines.push(format!("-d {}", format_template_token(tok)));
            }
            CurlArg::DataRaw(tok) => {
                arg_lines.push(format!("--data-raw {}", format_template_token(tok)));
            }
            CurlArg::DataBinary(tok) => {
                arg_lines.push(format!("--data-binary {}", format_template_token(tok)));
            }
            CurlArg::DataUrlEncode(tok) => {
                arg_lines.push(format!("--data-urlencode {}", format_template_token(tok)));
            }
            CurlArg::Json(tok) => {
                arg_lines.push(format!("--json {}", format_template_token(tok)));
            }
            CurlArg::User(tok) => {
                arg_lines.push(format!("-u {}", format_template_token(tok)));
            }
            CurlArg::UserAgent(tok) => {
                arg_lines.push(format!("-A {}", format_template_token(tok)));
            }
            CurlArg::Cookie(tok) => {
                arg_lines.push(format!("-b {}", format_template_token(tok)));
            }
            CurlArg::ConnectTimeout(tok) => {
                arg_lines.push(format!("--connect-timeout {}", format_template_token(tok)));
            }
            CurlArg::MaxTime(tok) => {
                arg_lines.push(format!("-m {}", format_template_token(tok)));
            }
        }
    }

    if !pending_bools.is_empty() {
        first_line.push(' ');
        first_line.push_str(&pending_bools.join(" "));
    }

    lines.push(first_line);
    for line in arg_lines {
        lines.push(format!("  {line}"));
    }

    Ok(lines.join(" \\\n"))
}

/// Форматирует один аргумент для POSIX shell с сохранением плейсхолдеров `{{name}}`.
fn format_template_token(tok: &ParsedToken) -> String {
    let val = &tok.value;
    if val.is_empty() {
        return "''".to_string();
    }
    // Если токен был без кавычек и состоит из простых безопасных символов, оставляем его как есть.
    let is_simple_word = !tok.was_quoted
        && val
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:@%+=,-{}".contains(&b))
        && !val.starts_with('-');
    if is_simple_word && !tok.has_placeholders() {
        return val.clone();
    }
    format!("'{}'", escape_inside_single_quotes(val))
}

/// Возвращает подробную диагностику для неподдерживаемого или запрещённого флага curl.
fn unsupported_option_error(flag: &str) -> ParseError {
    let reason = match flag {
        "-o"
        | "--output"
        | "-O"
        | "--remote-name"
        | "--remote-header-name"
        | "-J"
        | "--output-dir" => "writing response files to disk is disabled for security.",
        "-D" | "--dump-header" => "writing headers to local files is disabled for security.",
        "-c" | "--cookie-jar" => "writing cookie files to disk is disabled for security.",
        "-T" | "--upload-file" => "uploading local files is disabled for security.",
        "-F" | "--form" | "--form-string" => {
            "multipart/form-data file uploads are not supported in Stage 2."
        }
        "-K" | "--config" => "loading external curl config files is disabled for security.",
        "--next" | "-:" => "chaining multiple requests with --next is disabled.",
        "-k" | "--insecure" => "disabling TLS certificate verification is not allowed.",
        "--proxy" | "-x" | "--proxy-user" | "-U" | "--socks5" | "--socks5-hostname" => {
            "custom proxies are not supported in Stage 2."
        }
        "--unix-socket"
        | "--abstract-unix-socket"
        | "--interface"
        | "--resolve"
        | "--connect-to" => "low-level socket and routing overrides are disabled for security.",
        "--cacert" | "--capath" | "--cert" | "--key" | "--netrc" | "--netrc-file"
        | "--netrc-optional" | "--etag-compare" | "--etag-save" | "--trace" | "--trace-ascii"
        | "--stderr" => "reading or writing local files via curl options is disabled for security.",
        "-w" | "--write-out" => "custom --write-out formats are managed internally by CurlForge.",
        "-i" | "--include" | "-I" | "--head" | "-v" | "--verbose" => {
            "headers and diagnostics are shown automatically in the Response panel."
        }
        _ => "this option is not in the supported Stage 2 allowlist.",
    };
    ParseError::UnsupportedOption {
        flag: flag.to_string(),
        reason: reason.to_string(),
    }
}

/// Проверяет, похож ли токен на HTTP/HTTPS URL для более точных сообщений об ошибках.
fn looks_like_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.contains("://")
}

/// Разбивает текст одной команды на токены с поддержкой кавычек, экранирования,
/// переносов строк `\` и плейсхолдеров `{{name}}`.
fn lex_static_command(input: &str) -> Result<Vec<ParsedToken>, ParseError> {
    let mut tokens: Vec<ParsedToken> = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut command_ended_on_line = false;

    while i < len {
        // Пропускаем пробелы и табы.
        if matches!(bytes[i], b' ' | b'\t') {
            i += 1;
            continue;
        }

        // Комментарии в начале строки или после разделителей вне кавычек.
        if bytes[i] == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r')) {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Перевод строки без предшествующего `\`.
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            if bytes[i] == b'\r' && i + 1 < len && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            if !tokens.is_empty() {
                command_ended_on_line = true;
            }
            continue;
        }

        // Продолжение строки `\<newline>`.
        if bytes[i] == b'\\' && is_line_continuation(bytes, i) {
            i = advance_line_continuation(bytes, i);
            // Явное продолжение строки разрешает продолжать текущую команду.
            command_ended_on_line = false;
            continue;
        }

        // Если предыдущая строка закончилась без `\`, новые токены означают вторую команду.
        if command_ended_on_line {
            return Err(ParseError::MultipleCommands);
        }

        // Проверяем запрещённые операторы shell вне кавычек.
        match bytes[i] {
            b';' => {
                return Err(ParseError::ForbiddenShellSyntax(
                    "command separator ';'".into(),
                ));
            }
            b'|' => {
                let op = if i + 1 < len && bytes[i + 1] == b'|' {
                    "logical OR '||'"
                } else {
                    "pipe '|'"
                };
                return Err(ParseError::ForbiddenShellSyntax(op.into()));
            }
            b'&' => {
                let op = if i + 1 < len && bytes[i + 1] == b'&' {
                    "logical AND '&&'"
                } else {
                    "background operator '&'"
                };
                return Err(ParseError::ForbiddenShellSyntax(op.into()));
            }
            b'>' | b'<' => {
                return Err(ParseError::ForbiddenShellSyntax("I/O redirection".into()));
            }
            b'(' | b')' => {
                return Err(ParseError::ForbiddenShellSyntax("subshell grouping".into()));
            }
            b'`' => {
                return Err(ParseError::ForbiddenShellSyntax(
                    "backtick command substitution".into(),
                ));
            }
            _ => {}
        }

        // Разбираем одно слово (может склеивать некавыченные части, '...' и "...").
        let mut value = String::new();
        let mut placeholders = Vec::new();
        let mut was_quoted = false;

        while i < len {
            let b = bytes[i];
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                break;
            }
            if matches!(b, b';' | b'|' | b'&' | b'>' | b'<' | b'(' | b')' | b'`') {
                break;
            }

            if b == b'\\' {
                if is_line_continuation(bytes, i) {
                    i = advance_line_continuation(bytes, i);
                    // Продолжение строки внутри некавыченного слова не должно разрывать аргумент.
                    continue;
                }
                if i + 1 >= len {
                    return Err(ParseError::DanglingEscape);
                }
                let ch = input[i + 1..]
                    .chars()
                    .next()
                    .ok_or(ParseError::DanglingEscape)?;
                value.push(ch);
                i += 1 + ch.len_utf8();
                continue;
            }

            if b == b'\'' {
                was_quoted = true;
                i += 1;
                let mut closed = false;
                while i < len {
                    if let Some((ph_end, name)) = scan_valid_placeholder(input, i) {
                        let start = value.len();
                        let raw = &input[i..ph_end];
                        value.push_str(raw);
                        placeholders.push(TokenPlaceholder {
                            range: start..value.len(),
                            name,
                        });
                        i = ph_end;
                        continue;
                    }
                    if bytes[i] == b'\'' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    let ch = input[i..].chars().next().expect("valid utf8");
                    value.push(ch);
                    i += ch.len_utf8();
                }
                if !closed {
                    return Err(ParseError::UnclosedQuote('\''));
                }
                continue;
            }

            if b == b'"' {
                was_quoted = true;
                i += 1;
                let mut closed = false;
                while i < len {
                    if bytes[i] == b'\\' {
                        if is_line_continuation(bytes, i) {
                            i = advance_line_continuation(bytes, i);
                            continue;
                        }
                        if i + 1 >= len {
                            return Err(ParseError::DanglingEscape);
                        }
                        let next_ch = input[i + 1..]
                            .chars()
                            .next()
                            .ok_or(ParseError::DanglingEscape)?;
                        // В двойных кавычках POSIX `\` экранирует только `$`, `` ` ``, `"` и `\`.
                        match next_ch {
                            '$' | '`' | '"' | '\\' => value.push(next_ch),
                            _ => {
                                value.push('\\');
                                value.push(next_ch);
                            }
                        }
                        i += 1 + next_ch.len_utf8();
                        continue;
                    }
                    if bytes[i] == b'`' {
                        return Err(ParseError::ForbiddenShellSyntax(
                            "backtick command substitution".into(),
                        ));
                    }
                    if bytes[i] == b'$' && is_shell_expansion(bytes, i) {
                        return Err(ParseError::ForbiddenShellSyntax(
                            "shell variable or command expansion".into(),
                        ));
                    }
                    if let Some((ph_end, name)) = scan_valid_placeholder(input, i) {
                        let start = value.len();
                        let raw = &input[i..ph_end];
                        value.push_str(raw);
                        placeholders.push(TokenPlaceholder {
                            range: start..value.len(),
                            name,
                        });
                        i = ph_end;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    let ch = input[i..].chars().next().expect("valid utf8");
                    value.push(ch);
                    i += ch.len_utf8();
                }
                if !closed {
                    return Err(ParseError::UnclosedQuote('"'));
                }
                continue;
            }

            if b == b'$' && is_shell_expansion(bytes, i) {
                return Err(ParseError::ForbiddenShellSyntax(
                    "shell variable or command expansion".into(),
                ));
            }

            if let Some((ph_end, name)) = scan_valid_placeholder(input, i) {
                let start = value.len();
                let raw = &input[i..ph_end];
                value.push_str(raw);
                placeholders.push(TokenPlaceholder {
                    range: start..value.len(),
                    name,
                });
                i = ph_end;
                continue;
            }

            let ch = input[i..].chars().next().expect("valid utf8");
            value.push(ch);
            i += ch.len_utf8();
        }

        tokens.push(ParsedToken {
            value,
            placeholders,
            was_quoted,
        });
    }

    Ok(tokens)
}

/// Проверяет, начинается ли с позиции `i` продолжение строки `\<LF>` или `\<CRLF>`.
fn is_line_continuation(bytes: &[u8], i: usize) -> bool {
    if i + 1 >= bytes.len() {
        return false;
    }
    bytes[i + 1] == b'\n' || (bytes[i + 1] == b'\r' && i + 2 < bytes.len() && bytes[i + 2] == b'\n')
}

/// Передвигает индекс сразу за `\<LF>` или `\<CRLF>`.
fn advance_line_continuation(bytes: &[u8], i: usize) -> usize {
    if bytes[i + 1] == b'\r' { i + 3 } else { i + 2 }
}

/// Определяет, является ли `$` началом shell-подстановки (`$VAR`, `${VAR}`, `$(cmd)`, `$?` и т.д.).
fn is_shell_expansion(bytes: &[u8], i: usize) -> bool {
    let Some(&next) = bytes.get(i + 1) else {
        return false;
    };
    next == b'('
        || next == b'{'
        || next.is_ascii_alphabetic()
        || next == b'_'
        || next.is_ascii_digit()
        || matches!(next, b'?' | b'!' | b'$' | b'@' | b'*' | b'#')
}

/// Распознаёт валидный плейсхолдер `{{name}}`, начинающийся строго на смещении `start`.
fn scan_valid_placeholder(text: &str, start: usize) -> Option<(usize, String)> {
    let rest = &text[start..];
    if !rest.starts_with("{{") {
        return None;
    }
    let after_open = start + 2;
    let rel_close = text[after_open..].find("}}")?;
    let content_end = after_open + rel_close;
    let name = &text[after_open..content_end];
    if name.contains('\n') || validate_variable_name(name).is_err() {
        return None;
    }
    Some((content_end + 2, name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiline_curl_with_all_common_flags() {
        let cmd = r#"
curl -sSL -G 'https://api.example.com/search' \
  -X POST \
  -H 'Authorization: Bearer {{token}}' \
  -H 'X-Multi: one' \
  -H 'X-Multi: two' \
  -A 'CurlForge/2.0' \
  -b 'session=abc; lang=ru' \
  -u 'user:{{pass}}' \
  --connect-timeout=5 \
  -m 15 \
  --compressed \
  --data-urlencode 'q=привет мир'
"#;
        let parsed = parse_curl_template(cmd).expect("command should parse");
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::Get)));
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::Location)));
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::Compressed)));
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::Silent)));
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::ShowError)));
        let headers: Vec<_> = parsed
            .args
            .iter()
            .filter_map(|a| match a {
                CurlArg::Header(t) => Some(t.value.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headers,
            vec![
                "Authorization: Bearer {{token}}",
                "X-Multi: one",
                "X-Multi: two"
            ]
        );
    }

    #[test]
    fn rejects_dangerous_and_unsupported_options() {
        for cmd in [
            "curl -o out.txt https://example.com",
            "curl -O https://example.com/file",
            "curl -D headers.txt https://example.com",
            "curl -c cookies.txt https://example.com",
            "curl -F file=@/etc/passwd https://example.com",
            "curl -T /etc/passwd https://example.com",
            "curl -K ~/.curlrc https://example.com",
            "curl https://a.example.com --next https://b.example.com",
            "curl -k https://example.com",
            "curl --unknown-flag https://example.com",
            "curl -x http://proxy:8080 https://example.com",
        ] {
            let err = parse_curl_template(cmd).expect_err(&format!("should reject: {cmd}"));
            assert!(
                matches!(err, ParseError::UnsupportedOption { .. }),
                "unexpected error for {cmd}: {err}"
            );
        }
    }

    #[test]
    fn rejects_shell_metacharacters_and_multiple_commands() {
        for cmd in [
            "curl https://example.com; id",
            "curl https://example.com && whoami",
            "curl https://example.com | jq .",
            "curl https://example.com > out.json",
            "curl $(cat url.txt)",
            "curl `echo https://example.com`",
            "curl \"$API_URL\"",
            "curl https://a.example.com\ncurl https://b.example.com",
            "wget https://example.com",
        ] {
            assert!(parse_curl_template(cmd).is_err(), "should reject: {cmd}");
        }
    }

    #[test]
    fn allows_shell_chars_inside_single_quotes() {
        let cmd = r#"curl -H 'X-Test: a|b;c&d>e' -d '{"q":"$(not_cmd) `nope` $HOME"}' 'https://example.com'"#;
        let parsed = parse_curl_template(cmd).expect("single-quoted literals are safe");
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Data(t) if t.value.contains("$(not_cmd)")))
        );
    }

    #[test]
    fn formats_command_preserving_order_variables_and_semantics() {
        let one_line = "curl -sS -G 'https://api.example.com/stats' -H 'Authorization: Bearer {{token}}' -H 'X-Dup: 1' -H 'X-Dup: 2' --data-urlencode 'item={{item_id}}'";
        let formatted = format_curl_command(one_line).expect("format should succeed");
        assert!(formatted.contains("\\\n  -H 'Authorization: Bearer {{token}}'"));
        assert!(formatted.contains("\\\n  --data-urlencode 'item={{item_id}}'"));

        let before = parse_curl_template(one_line).unwrap();
        let after = parse_curl_template(&formatted).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn format_leaves_invalid_command_untouched_via_error() {
        let broken = "curl 'https://api.example.com";
        assert!(matches!(
            format_curl_command(broken),
            Err(ParseError::UnclosedQuote('\''))
        ));
    }

    #[test]
    fn supports_empty_values_unicode_and_equals_syntax() {
        let cmd =
            "curl --url=https://api.example.com/поиск -H 'X-Empty:' --data-raw='' -A 'Агент 🚀'";
        let parsed = parse_curl_template(cmd).expect("should parse");
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::DataRaw(t) if t.value.is_empty()))
        );
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::UserAgent(t) if t.value == "Агент 🚀"))
        );
    }

    #[test]
    fn tracks_placeholder_spans_after_short_flag_slice() {
        let cmd = r#"curl -H"Authorization: Bearer {{token}}" 'https://api.example.com'"#;
        let parsed = parse_curl_template(cmd).expect("should parse");
        let header = parsed
            .args
            .iter()
            .find_map(|a| match a {
                CurlArg::Header(t) => Some(t),
                _ => None,
            })
            .unwrap();
        assert_eq!(header.value, "Authorization: Bearer {{token}}");
        assert_eq!(header.placeholders.len(), 1);
        let ph = &header.placeholders[0];
        assert_eq!(&header.value[ph.range.clone()], "{{token}}");
        assert_eq!(ph.name, "token");
    }

    #[test]
    fn joins_line_continuation_inside_unquoted_and_double_quoted_arguments() {
        let unquoted = "curl 'https://api.example.com' \\\n  -H X-Api-Key:abc\\\n123";
        let parsed = parse_curl_template(unquoted).expect("should parse");
        let header = parsed
            .args
            .iter()
            .find_map(|a| match a {
                CurlArg::Header(t) => Some(t.value.as_str()),
                _ => None,
            })
            .unwrap();
        assert_eq!(header, "X-Api-Key:abc123");

        let mixed = "curl 'https://api.example.com' -H 'X-A:'\\\n'val'";
        let parsed_mixed = parse_curl_template(mixed).expect("should parse");
        assert!(
            parsed_mixed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Header(t) if t.value == "X-A:val"))
        );

        let double_q = "curl 'https://api.example.com' -H \"X-D:foo\\\nbar\"";
        let parsed_dq = parse_curl_template(double_q).expect("should parse");
        assert!(
            parsed_dq
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Header(t) if t.value == "X-D:foobar"))
        );

        // Внутри одинарных кавычек обратный слэш и перевод строки сохраняются буквально.
        let single_q = "curl 'https://api.example.com' -d 'a\\\nb'";
        let parsed_sq = parse_curl_template(single_q).expect("should parse");
        assert!(
            parsed_sq
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Data(t) if t.value == "a\\\nb"))
        );

        // CRLF продолжение строки.
        let crlf = "curl 'https://api.example.com' \\\r\n  -H X-Key:ab\\\r\ncd";
        let parsed_crlf = parse_curl_template(crlf).expect("should parse");
        assert!(
            parsed_crlf
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Header(t) if t.value == "X-Key:abcd"))
        );
    }

    #[test]
    fn parses_quoted_flags_and_respects_double_dash() {
        let cmd = "curl '-X' GET \"--header=X-Test: ok\" 'https://api.example.com'";
        let parsed = parse_curl_template(cmd).expect("quoted flags must parse as flags");
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Request(t) if t.value == "GET"))
        );
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Header(t) if t.value == "X-Test: ok"))
        );

        // После `--` даже `-X` считается позиционным URL (семантика POSIX/curl).
        let after_dd = parse_curl_template("curl -- '-X'").expect("after -- is positional");
        assert!(
            after_dd
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::PositionalUrl(t) if t.value == "-X"))
        );
    }

    #[test]
    fn accepts_safe_resolved_flags_and_bundled_short_flags() {
        let cmd =
            "curl -qgsSL --proto '=http,https' --proto-redir '=https' 'https://api.example.com'";
        let parsed = parse_curl_template(cmd).expect("safe flags should parse");
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::Disable)));
        assert!(parsed.args.iter().any(|a| matches!(a, CurlArg::GlobOff)));
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::Proto(t) if t.value == "=http,https"))
        );
        assert!(
            parsed
                .args
                .iter()
                .any(|a| matches!(a, CurlArg::ProtoRedir(t) if t.value == "=https"))
        );
    }
}
