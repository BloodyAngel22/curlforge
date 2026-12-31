//! Типы, определения, значения и валидация переменных шаблона.

use std::fmt;

use super::ids::VariableId;

/// Максимальная длина имени переменной для защиты от случайных опечаток и вставки больших текстов.
pub const MAX_VARIABLE_NAME_LEN: usize = 64;

/// Тип переменной, определяющий способ ввода и проверку значения в панели Variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VariableType {
    Text,
    Number,
    Date,
    Secret,
}

impl VariableType {
    /// Все поддерживаемые типы переменных в порядке отображения в интерфейсе.
    pub const ALL: [Self; 4] = [Self::Text, Self::Number, Self::Date, Self::Secret];

    /// Возвращает короткую подпись типа для UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Number => "Number",
            Self::Date => "Date",
            Self::Secret => "Secret",
        }
    }

    /// Возвращает подсказку для поля ввода значения данного типа.
    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Text => "Enter text value",
            Self::Number => "e.g. 12345",
            Self::Date => "YYYY-MM-DD",
            Self::Secret => "Enter secret value",
        }
    }

    /// Возвращает строковый код типа для хранения в SQLite.
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "number",
            Self::Date => "date",
            Self::Secret => "secret",
        }
    }

    /// Разбирает строковый код типа из SQLite.
    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "text" => Some(Self::Text),
            "number" => Some(Self::Number),
            "date" => Some(Self::Date),
            "secret" => Some(Self::Secret),
            _ => None,
        }
    }

    /// Проверяет корректность строкового значения для данного типа переменной.
    /// Пустое значение считается допустимым как незаполненное состояние, но не-пустое
    /// проверяется для Number и Date.
    pub fn validate_value(self, raw: &str) -> Result<(), &'static str> {
        if raw.is_empty() {
            return Ok(());
        }
        match self {
            Self::Text | Self::Secret => Ok(()),
            Self::Number => {
                if is_valid_number(raw) {
                    Ok(())
                } else {
                    Err("Enter a valid number (for example: 42 or 3.14).")
                }
            }
            Self::Date => {
                if is_valid_iso_date(raw) {
                    Ok(())
                } else {
                    Err("Use YYYY-MM-DD format (for example: 2026-12-25).")
                }
            }
        }
    }
}

impl fmt::Display for VariableType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Описание переменной в шаблоне запроса (независимо от профиля и текущего значения).
/// Стабильный `id` сохраняется при переименовании и Undo/Redo, чтобы значения профилей не терялись.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableDefinition {
    pub id: VariableId,
    pub name: String,
    pub var_type: VariableType,
}

impl VariableDefinition {
    /// Создаёт новое определение переменной со сгенерированным стабильным `id`.
    pub fn new(name: impl Into<String>, var_type: VariableType) -> Self {
        Self {
            id: VariableId::new(),
            name: name.into(),
            var_type,
        }
    }

    /// Восстанавливает определение переменной с существующим стабильным `id`.
    pub fn with_id(id: VariableId, name: impl Into<String>, var_type: VariableType) -> Self {
        Self {
            id,
            name: name.into(),
            var_type,
        }
    }
}

/// Текущее строковое значение переменной, хранимое отдельно от текста шаблона.
/// Реализация `Debug` намеренно скрывает содержимое, потому что сам тип значения
/// здесь неизвестен и строка может содержать секретный токен.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct VariableValue {
    raw: String,
}

impl fmt::Debug for VariableValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.raw.is_empty() {
            f.write_str("VariableValue(<empty>)")
        } else {
            f.write_str("VariableValue(<redacted>)")
        }
    }
}

impl VariableValue {
    /// Создаёт новое значение переменной.
    pub fn new(raw: impl Into<String>) -> Self {
        Self { raw: raw.into() }
    }

    /// Возвращает исходную строку значения без экранирования.
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

/// Причина, по которой имя переменной не прошло валидацию.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameValidationError {
    Empty,
    TooLong,
    InvalidStartChar,
    InvalidChar(char),
}

impl NameValidationError {
    /// Возвращает понятное пользователю описание ошибки имени переменной.
    pub fn message(&self) -> String {
        match self {
            Self::Empty => "Variable name cannot be empty.".to_string(),
            Self::TooLong => {
                format!("Variable name cannot be longer than {MAX_VARIABLE_NAME_LEN} characters.")
            }
            Self::InvalidStartChar => {
                "Variable name must start with a letter (a-z, A-Z) or underscore (_).".to_string()
            }
            Self::InvalidChar(ch) => {
                format!("Character '{ch}' is not allowed. Use letters, digits, or underscore (_).")
            }
        }
    }
}

impl fmt::Display for NameValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

/// Проверяет имя переменной по правилу `^[a-zA-Z_][a-zA-Z0-9_]*$`.
/// Пробелы по краям не удаляются молча — если пользователь их ввёл, ошибка укажет на них.
pub fn validate_variable_name(name: &str) -> Result<(), NameValidationError> {
    if name.is_empty() {
        return Err(NameValidationError::Empty);
    }
    if name.len() > MAX_VARIABLE_NAME_LEN {
        return Err(NameValidationError::TooLong);
    }
    let mut chars = name.chars();
    let first = chars.next().expect("non-empty name checked above");
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(NameValidationError::InvalidStartChar);
    }
    for ch in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '_') {
            return Err(NameValidationError::InvalidChar(ch));
        }
    }
    Ok(())
}

/// Проверяет, указывает ли имя переменной на конфиденциальные данные по границам слов.
///
/// Учитывает `camelCase`, `PascalCase`, `snake_case`, `kebab-case` и `UPPER_SNAKE_CASE`.
/// Не использует поиск произвольной подстроки, чтобы исключить ложные срабатывания
/// вроде `monkey`, `keyboard`, `capital`, `authenticationEnabled`, `apiVersion`, `apiUrl`, `tokenCount`.
pub fn is_sensitive_variable_name(name: &str) -> bool {
    let tokens = split_identifier_tokens(name);
    if tokens.is_empty() {
        return false;
    }

    // Несекретные суффиксы метаданных/флагов/адресов/счётчиков.
    const NON_SECRET_SUFFIXES: &[&str] = &[
        "count", "enabled", "disabled", "flag", "url", "uri", "endpoint", "host", "version", "ver",
        "type", "mode", "name", "label", "format", "len", "length", "size", "timeout", "ttl",
        "expiry", "expires", "status",
    ];
    if let Some(last) = tokens.last()
        && NON_SECRET_SUFFIXES.contains(&last.as_str())
    {
        return false;
    }

    // Одиночные токены, явно означающие секреты или учётные данные пользователя.
    const SENSITIVE_TOKENS: &[&str] = &[
        "key",
        "token",
        "email",
        "password",
        "passwd",
        "pwd",
        "secret",
        "authorization",
        "auth",
        "login",
        "username",
        "cookie",
        "credential",
        "credentials",
    ];
    if tokens
        .iter()
        .any(|t| SENSITIVE_TOKENS.contains(&t.as_str()))
    {
        return true;
    }

    // Составные пары (например, `apiKey`, `accessToken`, `refreshToken`, `clientSecret`, `sessionId`).
    for pair in tokens.windows(2) {
        if matches!(
            (pair[0].as_str(), pair[1].as_str()),
            ("api", "key")
                | ("access", "token")
                | ("refresh", "token")
                | ("client", "secret")
                | ("session", "id")
        ) {
            return true;
        }
    }

    // Отдельное имя `api` считаем чувствительным, но не `providerApiUrl` / `apiVersion`.
    tokens.len() == 1 && tokens[0] == "api"
}

/// Подбирает начальный тип переменной на основе имени и (необязательного) примера значения.
pub fn suggest_variable_type(name: &str, sample_value: Option<&str>) -> VariableType {
    if is_sensitive_variable_name(name) {
        return VariableType::Secret;
    }
    if let Some(raw) = sample_value
        && !raw.is_empty()
    {
        if VariableType::Date.validate_value(raw).is_ok() && raw.len() == 10 && raw.contains('-') {
            return VariableType::Date;
        }
        if VariableType::Number.validate_value(raw).is_ok()
            && raw
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        {
            return VariableType::Number;
        }
    }
    VariableType::Text
}

/// Разбивает идентификатор на слова в нижнем регистре по разделителям и границам регистра.
fn split_identifier_tokens(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut tokens = Vec::new();
    let mut cur = String::new();

    let flush = |cur: &mut String, tokens: &mut Vec<String>| {
        if !cur.is_empty() {
            tokens.push(std::mem::take(cur));
        }
    };

    for (i, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            flush(&mut cur, &mut tokens);
            continue;
        }
        if i > 0 && !cur.is_empty() {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            let camel_boundary = prev.is_ascii_lowercase() && ch.is_ascii_uppercase();
            let acronym_boundary =
                prev.is_ascii_uppercase() && ch.is_ascii_uppercase() && next_is_lower;
            let digit_boundary = prev.is_ascii_digit() != ch.is_ascii_digit();
            if camel_boundary || acronym_boundary || digit_boundary {
                flush(&mut cur, &mut tokens);
            }
        }
        cur.push(ch.to_ascii_lowercase());
    }
    flush(&mut cur, &mut tokens);
    tokens
}

/// Проверяет, является ли строка конечным десятичным числом без пробелов и лишних символов.
fn is_valid_number(raw: &str) -> bool {
    raw.parse::<f64>().is_ok_and(|n| n.is_finite())
        && !raw.contains(' ')
        && !raw.starts_with('+')
        && raw != "NaN"
        && raw != "inf"
        && raw != "-inf"
}

/// Проверяет календарную дату в формате `YYYY-MM-DD`, включая високосные годы.
fn is_valid_iso_date(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let Ok(year) = raw[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = raw[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = raw[8..10].parse::<u32>() else {
        return false;
    };
    if year == 0 || !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let is_leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_good_variable_names() {
        for name in ["token", "item_id", "_private", "API_KEY_2", "dateFrom"] {
            assert_eq!(
                validate_variable_name(name),
                Ok(()),
                "expected valid: {name}"
            );
        }
    }

    #[test]
    fn rejects_invalid_variable_names() {
        assert_eq!(validate_variable_name(""), Err(NameValidationError::Empty));
        assert_eq!(
            validate_variable_name("123feed"),
            Err(NameValidationError::InvalidStartChar)
        );
        assert_eq!(
            validate_variable_name("my-token"),
            Err(NameValidationError::InvalidChar('-'))
        );
        assert_eq!(
            validate_variable_name("feed id"),
            Err(NameValidationError::InvalidChar(' '))
        );
        assert_eq!(
            validate_variable_name("токен"),
            Err(NameValidationError::InvalidStartChar)
        );
        let too_long = "a".repeat(MAX_VARIABLE_NAME_LEN + 1);
        assert_eq!(
            validate_variable_name(&too_long),
            Err(NameValidationError::TooLong)
        );
    }

    #[test]
    fn validates_typed_variable_values() {
        assert!(VariableType::Number.validate_value("12345").is_ok());
        assert!(VariableType::Number.validate_value("-42.5").is_ok());
        assert!(VariableType::Number.validate_value("").is_ok());
        assert!(VariableType::Number.validate_value("abc").is_err());
        assert!(VariableType::Number.validate_value("NaN").is_err());

        assert!(VariableType::Date.validate_value("2026-12-25").is_ok());
        assert!(VariableType::Date.validate_value("2024-02-29").is_ok());
        assert!(VariableType::Date.validate_value("2026-02-29").is_err());
        assert!(VariableType::Date.validate_value("25-12-2026").is_err());

        assert!(VariableType::Text.validate_value("hello мир 🚀").is_ok());
        assert!(VariableType::Secret.validate_value("s3cr3t'$(id)").is_ok());
    }

    #[test]
    fn debug_format_redacts_variable_value_content() {
        let secret = VariableValue::new("super_secret_token_value");
        let debug_text = format!("{secret:?}");
        assert!(!debug_text.contains("super_secret_token_value"));
        assert!(debug_text.contains("redacted"));

        let empty = VariableValue::new("");
        assert_eq!(format!("{empty:?}"), "VariableValue(<empty>)");
    }

    #[test]
    fn classifies_sensitive_variable_names_without_false_positives() {
        for secret_name in [
            "api",
            "apiKey",
            "api_key",
            "API_KEY",
            "api-key",
            "key",
            "token",
            "accessToken",
            "refreshToken",
            "provider_access_token",
            "email",
            "exampleProviderEmail",
            "exampleProviderToken",
            "reportServiceApiKey",
            "statisticsApiPassword",
            "password",
            "passwd",
            "pwd",
            "secret",
            "clientSecret",
            "CLIENT_SECRET",
            "authorization",
            "auth",
            "login",
            "username",
            "cookie",
            "sessionId",
            "session_id",
            "credential",
            "credentials",
            "HTTPAuth2",
        ] {
            assert!(
                is_sensitive_variable_name(secret_name),
                "expected sensitive: {secret_name}"
            );
        }

        for non_secret_name in [
            "monkey",
            "capital",
            "keyboard",
            "authenticationEnabled",
            "apiVersion",
            "apiUrl",
            "api_endpoint",
            "tokenCount",
            "itemId",
            "dateFrom",
            "dateTo",
            "groupBy",
            "limit",
            "keyword",
            "keyName",
        ] {
            assert!(
                !is_sensitive_variable_name(non_secret_name),
                "expected non-sensitive: {non_secret_name}"
            );
        }
    }
}
