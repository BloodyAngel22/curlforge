//! Поиск, проверка и безопасная подстановка плейсхолдеров `{{name}}` в cURL-шаблоне.
//!
//! Экранирование здесь используется только для отображения и копирования cURL-команды.
//! Shell-экранирование НЕ выполняет JSON-экранирование: например, в теле `-d '{"name":"{{name}}"}'`
//! кавычки внутри значения останутся неэкранированными для JSON. Полноценная обработка
//! вложенного JSON требует структурированного разбора cURL и перенесена на Stage 2.
//! При реальном выполнении HTTP-запросов значения должны передаваться как структурированные
//! аргументы, а не через `sh -c` или `bash -c`.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use super::curl_parser::TokenPlaceholder;
use super::formatters::{escape_json_string_content, validate_json};
use super::variable::{VariableValue, validate_variable_name};

/// Ошибка контекстной подстановки переменных в JSON-тело запроса.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonSubstitutionError {
    UndefinedVariable { name: String },
    AmbiguousContext { name: String, reason: String },
    InvalidStandaloneValue { name: String, reason: String },
    InvalidResultJson { reason: String },
}

impl std::fmt::Display for JsonSubstitutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UndefinedVariable { name } => {
                write!(f, "Undefined variable '{{{{{name}}}}}' in JSON body.")
            }
            Self::AmbiguousContext { name, reason } => {
                write!(f, "Ambiguous JSON context for '{{{{{name}}}}}': {reason}")
            }
            Self::InvalidStandaloneValue { name, reason } => {
                write!(
                    f,
                    "Variable '{{{{{name}}}}}' is used as a standalone JSON value: {reason}"
                )
            }
            Self::InvalidResultJson { reason } => {
                write!(f, "Resolved JSON body is invalid: {reason}")
            }
        }
    }
}

/// Подставляет значения переменных в обычный (не JSON) аргумент за один проход
/// строго по позициям плейсхолдеров из шаблона. Значения, содержащие `{{` или `}}`,
/// вставляются буквально и никогда не пересканируются.
pub fn substitute_plain_placeholders(
    raw: &str,
    placeholders: &[TokenPlaceholder],
    values: &BTreeMap<String, VariableValue>,
) -> Result<String, String> {
    if placeholders.is_empty() {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len() + 16);
    let mut cursor = 0;
    for ph in placeholders {
        out.push_str(&raw[cursor..ph.range.start]);
        let val = values
            .get(&ph.name)
            .ok_or_else(|| format!("Undefined variable '{{{{{}}}}}' in template.", ph.name))?;
        out.push_str(val.as_str());
        cursor = ph.range.end;
    }
    out.push_str(&raw[cursor..]);
    Ok(out)
}

/// Контекстно подставляет переменные в JSON-тело запроса:
/// - внутри JSON-строки (`"key":"{{var}}"`) применяет JSON-экранирование без внешних кавычек;
/// - в позиции самостоятельного JSON-значения (`"id":{{var}}`) проверяет валидность JSON-значения
///   и вставляет его без принудительного преобразования в строку.
///
/// После подстановки проверяет валидность всего итогового JSON.
pub fn substitute_json_placeholders(
    raw: &str,
    placeholders: &[TokenPlaceholder],
    values: &BTreeMap<String, VariableValue>,
) -> Result<String, JsonSubstitutionError> {
    if placeholders.is_empty() {
        validate_json(raw).map_err(|e| JsonSubstitutionError::InvalidResultJson {
            reason: format!("{} (offset {})", e.message, e.offset),
        })?;
        return Ok(raw.to_string());
    }

    let mut out = String::with_capacity(raw.len() + 32);
    let mut cursor = 0;
    let mut in_string = false;
    let mut escaped = false;

    for ph in placeholders {
        let before = &raw[cursor..ph.range.start];
        for ch in before.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
            } else if ch == '"' {
                in_string = true;
            }
        }
        out.push_str(before);

        let value = values
            .get(&ph.name)
            .ok_or_else(|| JsonSubstitutionError::UndefinedVariable {
                name: ph.name.clone(),
            })?
            .as_str();

        if in_string {
            if escaped {
                return Err(JsonSubstitutionError::AmbiguousContext {
                    name: ph.name.clone(),
                    reason: "placeholder immediately follows a backslash inside a JSON string."
                        .to_string(),
                });
            }
            out.push_str(&escape_json_string_content(value));
        } else {
            // Запрещаем склеивать самостоятельный JSON-плейсхолдер с соседними токенами (например `12{{id}}`).
            let prev_char = raw[..ph.range.start].chars().next_back();
            let next_char = raw[ph.range.end..].chars().next();
            let valid_prev =
                prev_char.is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | ':' | ',' | '['));
            let valid_next =
                next_char.is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | ',' | '}' | ']'));
            if !valid_prev || !valid_next {
                return Err(JsonSubstitutionError::AmbiguousContext {
                    name: ph.name.clone(),
                    reason: "placeholder is glued to adjacent characters outside a JSON string. Wrap it in quotes if it should be a string.".to_string(),
                });
            }
            if value.is_empty() {
                return Err(JsonSubstitutionError::InvalidStandaloneValue {
                    name: ph.name.clone(),
                    reason: "empty value is not a valid JSON value (wrap in quotes for an empty string).".to_string(),
                });
            }
            if let Err(err) = validate_json(value) {
                return Err(JsonSubstitutionError::InvalidStandaloneValue {
                    name: ph.name.clone(),
                    reason: format!(
                        "value is not valid JSON ({}). Wrap the placeholder in quotes to send it as a string.",
                        err.message
                    ),
                });
            }
            out.push_str(value);
        }

        cursor = ph.range.end;
    }

    let tail = &raw[cursor..];
    for ch in tail.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        }
    }
    out.push_str(tail);

    if in_string {
        return Err(JsonSubstitutionError::InvalidResultJson {
            reason: "unterminated JSON string literal.".to_string(),
        });
    }

    validate_json(&out).map_err(|e| JsonSubstitutionError::InvalidResultJson {
        reason: format!("{} (offset {})", e.message, e.offset),
    })?;

    Ok(out)
}

/// Позиция одного найденного валидного плейсхолдера `{{name}}` в байтах UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceholderSpan {
    pub range: Range<usize>,
    pub name: String,
}

/// Найденная некорректная конструкция переменной в шаблоне.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidPlaceholder {
    pub range: Range<usize>,
    pub raw: String,
    pub reason: String,
}

/// Результат формирования итоговой (Resolved) cURL-команды.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveResult {
    pub text: String,
    pub unresolved: Vec<String>,
}

/// Текущий контекст POSIX-кавычек в строке cURL при последовательном сканировании.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteContext {
    None,
    Single,
    Double,
}

/// Находит все валидные плейсхолдеры `{{name}}` в тексте шаблона.
/// Диапазоны упорядочены, не пересекаются и лежат строго на границах UTF-8 символов.
pub fn find_placeholders(template: &str) -> Vec<PlaceholderSpan> {
    let mut spans = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0;

    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let content_start = i + 2;
            if let Some(rel_end) = template[content_start..].find("}}") {
                let content_end = content_start + rel_end;
                let name = &template[content_start..content_end];
                if !name.contains('\n') && validate_variable_name(name).is_ok() {
                    spans.push(PlaceholderSpan {
                        range: i..(content_end + 2),
                        name: name.to_string(),
                    });
                    i = content_end + 2;
                    continue;
                }
            }
        }
        i += template[i..].chars().next().map_or(1, char::len_utf8);
    }

    spans
}

/// Находит некорректные конструкции переменных (`{{}}`, `{{bad-name}}`, незакрытый `{{name`).
pub fn find_invalid_placeholders(template: &str) -> Vec<InvalidPlaceholder> {
    let mut invalid = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0;

    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let content_start = i + 2;
            let line_end = template[content_start..]
                .find('\n')
                .map_or(template.len(), |rel| content_start + rel);
            if let Some(rel_close) = template[content_start..line_end].find("}}") {
                let content_end = content_start + rel_close;
                let name = &template[content_start..content_end];
                if let Err(err) = validate_variable_name(name) {
                    invalid.push(InvalidPlaceholder {
                        range: i..(content_end + 2),
                        raw: template[i..(content_end + 2)].to_string(),
                        reason: err.message(),
                    });
                }
                i = content_end + 2;
                continue;
            }
            invalid.push(InvalidPlaceholder {
                range: i..line_end,
                raw: template[i..line_end].to_string(),
                reason: "Unclosed variable placeholder '{{' — missing closing '}}'.".to_string(),
            });
            i = line_end;
            continue;
        }
        i += template[i..].chars().next().map_or(1, char::len_utf8);
    }

    invalid
}

/// Проверяет, есть ли в шаблоне незакрытая одинарная или двойная кавычка.
pub fn find_unclosed_quote(template: &str) -> Option<char> {
    match advance_quote_context(QuoteContext::None, template) {
        QuoteContext::None => None,
        QuoteContext::Single => Some('\''),
        QuoteContext::Double => Some('"'),
    }
}

/// Возвращает уникальные имена переменных из шаблона в порядке их первого появления.
pub fn referenced_variable_names(template: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for span in find_placeholders(template) {
        if seen.insert(span.name.clone()) {
            ordered.push(span.name);
        }
    }
    ordered
}

/// Формирует список непересекающихся замен байтовых диапазонов для переименования
/// всех вхождений `{{old_name}}` в `{{new_name}}`.
pub fn rename_placeholder_edits(
    template: &str,
    old_name: &str,
    new_name: &str,
) -> Vec<(Range<usize>, String)> {
    let replacement = format!("{{{{{new_name}}}}}");
    find_placeholders(template)
        .into_iter()
        .filter(|span| span.name == old_name)
        .map(|span| (span.range, replacement.clone()))
        .collect()
}

/// Подставляет значения переменных в шаблон с учётом текущего контекста кавычек POSIX shell,
/// чтобы значения не могли выполнить инъекцию shell-команд при копировании в терминал.
pub fn resolve_template(template: &str, values: &BTreeMap<String, VariableValue>) -> ResolveResult {
    let spans = find_placeholders(template);
    if spans.is_empty() {
        return ResolveResult {
            text: template.to_string(),
            unresolved: Vec::new(),
        };
    }

    let mut out = String::with_capacity(template.len() + 32);
    let mut unresolved = Vec::new();
    let mut unresolved_seen = HashSet::new();
    let mut cursor = 0;
    let mut quote = QuoteContext::None;

    for span in spans {
        let between = &template[cursor..span.range.start];
        quote = advance_quote_context(quote, between);
        out.push_str(between);

        if let Some(value) = values.get(&span.name) {
            let escaped = escape_for_context(value.as_str(), quote);
            out.push_str(&escaped);
        } else {
            out.push_str(&template[span.range.clone()]);
            if unresolved_seen.insert(span.name.clone()) {
                unresolved.push(span.name);
            }
        }

        cursor = span.range.end;
    }

    out.push_str(&template[cursor..]);
    ResolveResult {
        text: out,
        unresolved,
    }
}

/// Прослеживает состояние открытых одинарных и двойных кавычек между плейсхолдерами.
fn advance_quote_context(mut quote: QuoteContext, segment: &str) -> QuoteContext {
    let mut escaped = false;
    for ch in segment.chars() {
        match quote {
            QuoteContext::None => {
                if escaped {
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '\'' => quote = QuoteContext::Single,
                    '"' => quote = QuoteContext::Double,
                    _ => {}
                }
            }
            QuoteContext::Single => {
                // Внутри одинарных кавычек обратный слэш не экранирует следующий символ.
                if ch == '\'' {
                    quote = QuoteContext::None;
                }
            }
            QuoteContext::Double => {
                if escaped {
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '"' => quote = QuoteContext::None,
                    _ => {}
                }
            }
        }
    }
    quote
}

/// Экранирует значение переменной согласно контексту кавычек, в котором стоит плейсхолдер.
fn escape_for_context(value: &str, context: QuoteContext) -> String {
    match context {
        QuoteContext::Single => escape_inside_single_quotes(value),
        QuoteContext::Double => escape_inside_double_quotes(value),
        QuoteContext::None => escape_unquoted(value),
    }
}

/// Внутри `'...'` единственным спецсимволом POSIX shell является сама одинарная кавычка.
/// Она закрывает литерал, добавляет экранированную кавычку и снова открывает литерал.
pub fn escape_inside_single_quotes(value: &str) -> String {
    value.replace('\'', "'\\''")
}

/// Внутри `"..."` экранируются `$`, `` ` ``, `"` и `\`.
/// Символ `!` нельзя экранировать как `\!`: в POSIX `sh` и неинтерактивном `bash`
/// обратный слэш сохраняется в аргументе буквально. Вместо этого `!` выносится
/// в одинарные кавычки (`"'!'"`), что безопасно и в интерактивном `bash` с history expansion.
pub fn escape_inside_double_quotes(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '"' | '$' | '`' => {
                out.push('\\');
                out.push(ch);
            }
            '!' => out.push_str("\"'!'\""),
            _ => out.push(ch),
        }
    }
    out
}

/// Вне кавычек безопасные ASCII-токены оставляются как есть, а всё остальное берётся в `'...'`.
pub fn escape_unquoted(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    let is_safe_bare = value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_./:@%+=,-".contains(&b));
    if is_safe_bare {
        value.to_string()
    } else {
        format!("'{}'", escape_inside_single_quotes(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Запускает `/bin/sh` в тестовом окружении, чтобы проверить фактический `argv[1]`,
    /// который получит вызываемая программа после разбора shell-кавычек.
    fn eval_shell_single_arg(shell_fragment: &str) -> String {
        let script = format!("printf '%s' {shell_fragment}");
        let output = Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .output()
            .expect("POSIX /bin/sh should be available in tests");
        assert!(
            output.status.success(),
            "shell failed for {shell_fragment}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("output should be valid UTF-8")
    }

    fn tricky_values() -> Vec<&'static str> {
        vec![
            "",
            "simple",
            "with spaces and\ttabs",
            "single'quote'here",
            "double\"quote\"here",
            r"back\slash\end\",
            "dollar$HOME and $(whoami)",
            "bang!event!123",
            "backtick`id`tick",
            "line1\nline2\nline3",
            "привет мир 🚀",
            "a'b\"c\\d$e!f`g\nh",
            "!",
            "'",
            "\"",
        ]
    }

    #[test]
    fn finds_valid_and_invalid_placeholders() {
        let src = "curl '{{url}}' -H '{{bad-name}}' -d '{{id}}' -d '{}' -d '{{}}'";
        let valid: Vec<_> = find_placeholders(src).into_iter().map(|s| s.name).collect();
        assert_eq!(valid, vec!["url", "id"]);

        let invalid: Vec<_> = find_invalid_placeholders(src)
            .into_iter()
            .map(|s| s.raw)
            .collect();
        assert_eq!(invalid, vec!["{{bad-name}}", "{{}}"]);
    }

    #[test]
    fn detects_unclosed_placeholder_and_unclosed_quote() {
        assert_eq!(find_invalid_placeholders("curl '{{token").len(), 1);
        assert_eq!(find_unclosed_quote("curl 'https://example.com"), Some('\''));
        assert_eq!(find_unclosed_quote("curl \"https://example.com"), Some('"'));
        assert_eq!(find_unclosed_quote("curl 'https://example.com'"), None);
    }

    #[test]
    fn preserves_exact_argument_inside_single_quotes() {
        for raw in tricky_values() {
            let mut values = BTreeMap::new();
            values.insert("v".into(), VariableValue::new(raw));
            let resolved = resolve_template("'{{v}}'", &values).text;
            let actual = eval_shell_single_arg(&resolved);
            assert_eq!(
                actual, raw,
                "single-quote mismatch for {raw:?} -> {resolved}"
            );
        }
    }

    #[test]
    fn preserves_exact_argument_inside_double_quotes_including_bang() {
        for raw in tricky_values() {
            let mut values = BTreeMap::new();
            values.insert("v".into(), VariableValue::new(raw));
            let resolved = resolve_template("\"{{v}}\"", &values).text;
            let actual = eval_shell_single_arg(&resolved);
            assert_eq!(
                actual, raw,
                "double-quote mismatch for {raw:?} -> {resolved}"
            );
        }

        // Проверяем также интерактивный режим bash -H, где обычный "a!b" вызывает history expansion.
        let mut values = BTreeMap::new();
        values.insert("v".into(), VariableValue::new("a!b"));
        let resolved = resolve_template("\"{{v}}\"", &values).text;
        let output = Command::new("/bin/bash")
            .arg("-H")
            .arg("-c")
            .arg(format!("printf '%s' {resolved}"))
            .output()
            .expect("bash should be available in tests");
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "a!b");
    }

    #[test]
    fn preserves_exact_argument_when_unquoted() {
        for raw in tricky_values() {
            let mut values = BTreeMap::new();
            values.insert("v".into(), VariableValue::new(raw));
            let resolved = resolve_template("{{v}}", &values).text;
            let actual = eval_shell_single_arg(&resolved);
            assert_eq!(actual, raw, "unquoted mismatch for {raw:?} -> {resolved}");
        }
    }

    #[test]
    fn documents_nested_json_escaping_limitation() {
        let template = r#"'{"name":"{{name}}"}'"#;
        let mut values = BTreeMap::new();
        values.insert("name".into(), VariableValue::new(r#"John "Smith""#));

        let resolved = resolve_template(template, &values).text;
        // Shell передаёт строку без искажений, но сам JSON не экранирован — это известное
        // ограничение Stage 1/1.1, потому что глобальное JSON-экранирование сломало бы не-JSON поля.
        let shell_arg = eval_shell_single_arg(&resolved);
        assert_eq!(shell_arg, r#"{"name":"John "Smith""}"#);
    }

    #[test]
    fn keeps_unknown_placeholders_and_reports_them() {
        let template = "curl '{{host}}/{{path}}' '{{host}}'";
        let mut values = BTreeMap::new();
        values.insert("path".into(), VariableValue::new("stats"));

        let resolved = resolve_template(template, &values);
        assert_eq!(resolved.text, "curl '{{host}}/stats' '{{host}}'");
        assert_eq!(resolved.unresolved, vec!["host".to_string()]);
    }
}
