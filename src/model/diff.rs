//! Модуль сравнения HTTP-ответов: текстовый diff (`similar`) и структурный JSON diff.
//!
//! Для вычисления разницы и процентного изменения чисел в JSON diff используется
//! точная десятичная арифметика на базе `i128` (без потери точности больших целых и денежных сумм).
//! Все операции защищены ограничениями на размер документа и количество различий.

use std::collections::{HashMap, HashSet};
use std::fmt;

use similar::{ChangeTag, TextDiff};

use super::formatters::{
    BodyFormat, JsonValue, detect_body_format, parse_json_doc, pretty_print_json_with_info,
    pretty_print_xml,
};

/// Максимальный размер одного ответа (в байтах) для безопасного сравнения (2 МиБ).
pub const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
/// Максимальное число строк одного текста для запуска `similar::TextDiff`.
pub const MAX_TEXT_DIFF_LINES: usize = 25_000;
/// Максимальное число записей в результате структурного JSON diff.
pub const MAX_JSON_DIFF_ENTRIES: usize = 20_000;

/// Режим сравнения двух выполнений.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffMode {
    #[default]
    Text,
    Json,
}

/// Тип строки в текстовом diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDiffTag {
    Equal,
    Removed,
    Added,
}

/// Одна строка результата текстового diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDiffLine {
    pub tag: TextDiffTag,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

/// Результат текстового сравнения (построен через `similar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDiffResult {
    pub is_identical: bool,
    pub used_formatted: bool,
    pub warning: Option<String>,
    pub lines: Vec<TextDiffLine>,
    pub added_count: usize,
    pub removed_count: usize,
    pub unified: String,
}

/// Ошибка невозможности безопасного сравнения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffError {
    TooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    TooManyLines {
        max_lines: usize,
    },
    BinaryContent,
    InvalidJson {
        side: &'static str,
        message: String,
    },
    DuplicateJsonKeys {
        side: &'static str,
    },
    TooManyChanges {
        max_entries: usize,
    },
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge {
                max_bytes,
                actual_bytes,
            } => write!(
                f,
                "Response is too large to compare safely ({} bytes, limit {} bytes).",
                actual_bytes, max_bytes
            ),
            Self::TooManyLines { max_lines } => write!(
                f,
                "Response has too many lines to compare safely (limit {max_lines} lines)."
            ),
            Self::BinaryContent => f.write_str("Binary responses cannot be compared as text."),
            Self::InvalidJson { side, message } => {
                write!(
                    f,
                    "{side} response is not valid JSON ({message}). Switch to Text Diff."
                )
            }
            Self::DuplicateJsonKeys { side } => write!(
                f,
                "{side} JSON contains duplicate object keys, so structural JSON Diff could hide data. Use Text Diff instead."
            ),
            Self::TooManyChanges { max_entries } => write!(
                f,
                "Structural diff exceeded {max_entries} entries. Narrow the response or use Text Diff."
            ),
        }
    }
}

/// Вычисляет текстовый diff между двумя байтовыми ответами.
/// Если `prefer_formatted = true`, пытается отформатировать JSON/XML без потери данных.
pub fn compute_text_diff(
    before_bytes: &[u8],
    before_ct: Option<&str>,
    after_bytes: &[u8],
    after_ct: Option<&str>,
    prefer_formatted: bool,
) -> Result<TextDiffResult, DiffError> {
    let max_actual = before_bytes.len().max(after_bytes.len());
    if max_actual > MAX_DIFF_BYTES {
        return Err(DiffError::TooLarge {
            max_bytes: MAX_DIFF_BYTES,
            actual_bytes: max_actual,
        });
    }
    let before_raw = std::str::from_utf8(before_bytes).map_err(|_| DiffError::BinaryContent)?;
    let after_raw = std::str::from_utf8(after_bytes).map_err(|_| DiffError::BinaryContent)?;

    let mut warning = None;
    let mut used_formatted = false;
    let (left_text, right_text) = if prefer_formatted {
        let f_before = format_for_diff(before_bytes, before_raw, before_ct);
        let f_after = format_for_diff(after_bytes, after_raw, after_ct);
        if f_before.formatted && f_after.formatted {
            used_formatted = true;
            warning = f_before.warning.or(f_after.warning);
            (f_before.text, f_after.text)
        } else {
            warning = f_before.warning.or(f_after.warning).or_else(|| {
                Some("Comparing raw text because one or both responses could not be safely formatted.".to_string())
            });
            (before_raw.to_string(), after_raw.to_string())
        }
    } else {
        (before_raw.to_string(), after_raw.to_string())
    };

    if left_text.lines().count() > MAX_TEXT_DIFF_LINES
        || right_text.lines().count() > MAX_TEXT_DIFF_LINES
    {
        return Err(DiffError::TooManyLines {
            max_lines: MAX_TEXT_DIFF_LINES,
        });
    }

    let diff = TextDiff::from_lines(left_text.as_str(), right_text.as_str());
    let mut lines = Vec::new();
    let mut added_count = 0usize;
    let mut removed_count = 0usize;

    for change in diff.iter_all_changes() {
        let (tag, old_line, new_line) = match change.tag() {
            ChangeTag::Equal => (
                TextDiffTag::Equal,
                change.old_index().map(|i| i + 1),
                change.new_index().map(|i| i + 1),
            ),
            ChangeTag::Delete => {
                removed_count += 1;
                (
                    TextDiffTag::Removed,
                    change.old_index().map(|i| i + 1),
                    None,
                )
            }
            ChangeTag::Insert => {
                added_count += 1;
                (TextDiffTag::Added, None, change.new_index().map(|i| i + 1))
            }
        };
        let text = change.value().trim_end_matches(['\r', '\n']).to_string();
        lines.push(TextDiffLine {
            tag,
            old_line,
            new_line,
            text,
        });
    }

    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header("before", "after")
        .to_string();

    Ok(TextDiffResult {
        is_identical: added_count == 0 && removed_count == 0,
        used_formatted,
        warning,
        lines,
        added_count,
        removed_count,
        unified,
    })
}

struct FormatDiffAttempt {
    text: String,
    formatted: bool,
    warning: Option<String>,
}

fn format_for_diff(bytes: &[u8], raw: &str, ct: Option<&str>) -> FormatDiffAttempt {
    match detect_body_format(bytes, ct) {
        BodyFormat::Json => match pretty_print_json_with_info(raw) {
            Ok((text, has_dups)) if !has_dups => FormatDiffAttempt {
                text,
                formatted: true,
                warning: None,
            },
            Ok(_) => FormatDiffAttempt {
                text: raw.to_string(),
                formatted: false,
                warning: Some(
                    "JSON contains duplicate keys; comparing raw text to avoid hiding differences."
                        .to_string(),
                ),
            },
            Err(_) => FormatDiffAttempt {
                text: raw.to_string(),
                formatted: false,
                warning: None,
            },
        },
        BodyFormat::Xml => match pretty_print_xml(raw) {
            Ok(text) => FormatDiffAttempt {
                text,
                formatted: true,
                warning: None,
            },
            Err(_) => FormatDiffAttempt {
                text: raw.to_string(),
                formatted: false,
                warning: None,
            },
        },
        _ => FormatDiffAttempt {
            text: raw.to_string(),
            formatted: false,
            warning: None,
        },
    }
}

/// Категория одного структурного изменения JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonDiffKind {
    Added,
    Removed,
    Changed,
    TypeChanged {
        before_type: &'static str,
        after_type: &'static str,
    },
    NumericChanged {
        /// Точная десятичная разница (со знаком `+` / `-`), если диапазон позволяет вычислить её без потерь.
        delta: Option<String>,
        /// Процентное изменение относительно `Before` (`"N/A"` при нулевом `Before`).
        percent: Option<String>,
        /// Направление изменения (`Some(true)` = рост, `Some(false)` = снижение, `None` = не определено).
        is_increase: Option<bool>,
    },
}

/// Одна строка структурного JSON diff с полным путём поля (например, `data.statistics[0].income`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonDiffEntry {
    pub path: String,
    pub kind: JsonDiffKind,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Результат структурного сравнения двух JSON-документов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonDiffResult {
    pub is_identical: bool,
    pub entries: Vec<JsonDiffEntry>,
    pub added_count: usize,
    pub removed_count: usize,
    pub changed_count: usize,
}

/// Сравнивает два JSON-документа структурно (порядок ключей и пробелы игнорируются,
/// массивы сравниваются строго по индексам).
pub fn compute_json_diff(
    before_bytes: &[u8],
    after_bytes: &[u8],
) -> Result<JsonDiffResult, DiffError> {
    let max_actual = before_bytes.len().max(after_bytes.len());
    if max_actual > MAX_DIFF_BYTES {
        return Err(DiffError::TooLarge {
            max_bytes: MAX_DIFF_BYTES,
            actual_bytes: max_actual,
        });
    }
    let before_str = std::str::from_utf8(before_bytes).map_err(|_| DiffError::BinaryContent)?;
    let after_str = std::str::from_utf8(after_bytes).map_err(|_| DiffError::BinaryContent)?;

    let before_doc = parse_json_doc(before_str).map_err(|e| DiffError::InvalidJson {
        side: "Before",
        message: e.message,
    })?;
    if before_doc.has_duplicate_keys {
        return Err(DiffError::DuplicateJsonKeys { side: "Before" });
    }
    let after_doc = parse_json_doc(after_str).map_err(|e| DiffError::InvalidJson {
        side: "After",
        message: e.message,
    })?;
    if after_doc.has_duplicate_keys {
        return Err(DiffError::DuplicateJsonKeys { side: "After" });
    }

    let mut entries = Vec::new();
    diff_json_values("", &before_doc.value, &after_doc.value, &mut entries)?;

    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut changed_count = 0usize;
    for entry in &entries {
        match entry.kind {
            JsonDiffKind::Added => added_count += 1,
            JsonDiffKind::Removed => removed_count += 1,
            JsonDiffKind::Changed
            | JsonDiffKind::TypeChanged { .. }
            | JsonDiffKind::NumericChanged { .. } => changed_count += 1,
        }
    }

    Ok(JsonDiffResult {
        is_identical: entries.is_empty(),
        entries,
        added_count,
        removed_count,
        changed_count,
    })
}

fn push_entry(entries: &mut Vec<JsonDiffEntry>, entry: JsonDiffEntry) -> Result<(), DiffError> {
    if entries.len() >= MAX_JSON_DIFF_ENTRIES {
        return Err(DiffError::TooManyChanges {
            max_entries: MAX_JSON_DIFF_ENTRIES,
        });
    }
    entries.push(entry);
    Ok(())
}

fn diff_json_values(
    path: &str,
    before: &JsonValue,
    after: &JsonValue,
    entries: &mut Vec<JsonDiffEntry>,
) -> Result<(), DiffError> {
    match (before, after) {
        (JsonValue::Null, JsonValue::Null) => Ok(()),
        (JsonValue::Bool(a), JsonValue::Bool(b)) if a == b => Ok(()),
        (JsonValue::String(a), JsonValue::String(b)) if a == b => Ok(()),
        (JsonValue::Number(a), JsonValue::Number(b)) => {
            if numeric_values_equal(a, b) {
                return Ok(());
            }
            let (delta, percent, is_increase) = compute_numeric_diff_metrics(a, b);
            push_entry(
                entries,
                JsonDiffEntry {
                    path: display_path(path),
                    kind: JsonDiffKind::NumericChanged {
                        delta,
                        percent,
                        is_increase,
                    },
                    before: Some(a.clone()),
                    after: Some(b.clone()),
                },
            )
        }
        (JsonValue::Bool(_), JsonValue::Bool(_)) | (JsonValue::String(_), JsonValue::String(_)) => {
            push_entry(
                entries,
                JsonDiffEntry {
                    path: display_path(path),
                    kind: JsonDiffKind::Changed,
                    before: Some(format_compact_json(before)),
                    after: Some(format_compact_json(after)),
                },
            )
        }
        (JsonValue::Array(a), JsonValue::Array(b)) => {
            let max_len = a.len().max(b.len());
            for idx in 0..max_len {
                let child_path = format!("{path}[{idx}]");
                match (a.get(idx), b.get(idx)) {
                    (Some(va), Some(vb)) => diff_json_values(&child_path, va, vb, entries)?,
                    (Some(va), None) => push_entry(
                        entries,
                        JsonDiffEntry {
                            path: child_path,
                            kind: JsonDiffKind::Removed,
                            before: Some(format_compact_json(va)),
                            after: None,
                        },
                    )?,
                    (None, Some(vb)) => push_entry(
                        entries,
                        JsonDiffEntry {
                            path: child_path,
                            kind: JsonDiffKind::Added,
                            before: None,
                            after: Some(format_compact_json(vb)),
                        },
                    )?,
                    (None, None) => unreachable!(),
                }
            }
            Ok(())
        }
        (JsonValue::Object(a_entries), JsonValue::Object(b_entries)) => {
            // Сопоставляем по имени ключа независимо от порядка.
            let b_map: HashMap<&str, &JsonValue> =
                b_entries.iter().map(|(k, v)| (k.as_str(), v)).collect();
            let mut seen_a: HashSet<&str> = HashSet::with_capacity(a_entries.len());
            for (key, va) in a_entries {
                seen_a.insert(key.as_str());
                let child_path = join_object_path(path, key);
                if let Some(vb) = b_map.get(key.as_str()) {
                    diff_json_values(&child_path, va, vb, entries)?;
                } else {
                    push_entry(
                        entries,
                        JsonDiffEntry {
                            path: child_path,
                            kind: JsonDiffKind::Removed,
                            before: Some(format_compact_json(va)),
                            after: None,
                        },
                    )?;
                }
            }
            for (key, vb) in b_entries {
                if !seen_a.contains(key.as_str()) {
                    let child_path = join_object_path(path, key);
                    push_entry(
                        entries,
                        JsonDiffEntry {
                            path: child_path,
                            kind: JsonDiffKind::Added,
                            before: None,
                            after: Some(format_compact_json(vb)),
                        },
                    )?;
                }
            }
            Ok(())
        }
        _ => push_entry(
            entries,
            JsonDiffEntry {
                path: display_path(path),
                kind: JsonDiffKind::TypeChanged {
                    before_type: json_type_name(before),
                    after_type: json_type_name(after),
                },
                before: Some(format_compact_json(before)),
                after: Some(format_compact_json(after)),
            },
        ),
    }
}

fn display_path(path: &str) -> String {
    if path.is_empty() {
        "$".to_string()
    } else {
        path.to_string()
    }
}

fn join_object_path(base: &str, key: &str) -> String {
    let is_ident = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if base.is_empty() {
        if is_ident {
            key.to_string()
        } else {
            format!("[\"{key}\"]")
        }
    } else if is_ident {
        format!("{base}.{key}")
    } else {
        format!("{base}[\"{key}\"]")
    }
}

fn json_type_name(v: &JsonValue) -> &'static str {
    match v {
        JsonValue::Null => "null",
        JsonValue::Bool(_) => "boolean",
        JsonValue::Number(_) => "number",
        JsonValue::String(_) => "string",
        JsonValue::Array(_) => "array",
        JsonValue::Object(_) => "object",
    }
}

fn format_compact_json(value: &JsonValue) -> String {
    match value {
        JsonValue::Null => "null".to_string(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.clone(),
        JsonValue::String(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")),
        JsonValue::Array(items) => format!("[{} items]", items.len()),
        JsonValue::Object(entries) => format!("{{{} keys}}", entries.len()),
    }
}

/// Точное представление десятичного числа для расчёта дельты без `f64`-ошибок.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExactDecimal {
    /// Значение = `value * 10^(-scale)`.
    value: i128,
    scale: u32,
}

impl ExactDecimal {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let (negative, rest) = if let Some(r) = s.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (false, r)
        } else {
            (false, s)
        };

        let (coeff, exp): (&str, i32) = match rest.find(['e', 'E']) {
            Some(idx) => {
                let exp_val = rest[idx + 1..].parse::<i32>().ok()?;
                (&rest[..idx], exp_val)
            }
            None => (rest, 0),
        };

        // Диапазонная проверка безопасна даже для i32::MIN (в отличие от exp.abs()).
        if !(-30..=30).contains(&exp) {
            return None;
        }

        let (int_part, frac_part) = match coeff.split_once('.') {
            Some((i, f)) => (i, f),
            None => (coeff, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }

        let mut digits = String::with_capacity(int_part.len() + frac_part.len());
        digits.push_str(int_part);
        digits.push_str(frac_part);
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }

        let mut val: i128 = digits.parse().ok()?;
        let frac_len = i32::try_from(frac_part.len()).ok()?;
        let mut scale: i32 = frac_len.checked_sub(exp)?;
        if scale < 0 {
            let mul_pow = u32::try_from(scale.checked_neg()?).ok()?;
            let factor = 10i128.checked_pow(mul_pow)?;
            val = val.checked_mul(factor)?;
            scale = 0;
        }
        if scale > 28 {
            return None;
        }
        if negative {
            val = val.checked_neg()?;
        }
        Some(Self {
            value: val,
            scale: u32::try_from(scale).ok()?,
        })
    }

    fn align_pair(a: Self, b: Self) -> Option<(i128, i128, u32)> {
        let target_scale = a.scale.max(b.scale);
        let mul_a = 10i128.checked_pow(target_scale.checked_sub(a.scale)?)?;
        let mul_b = 10i128.checked_pow(target_scale.checked_sub(b.scale)?)?;
        let va = a.value.checked_mul(mul_a)?;
        let vb = b.value.checked_mul(mul_b)?;
        Some((va, vb, target_scale))
    }

    fn format_signed(value: i128, scale: u32) -> Option<String> {
        if value == 0 {
            return Some(if scale == 0 {
                "0".to_string()
            } else {
                format!("0.{}", "0".repeat(scale as usize))
            });
        }
        let sign = if value > 0 { "+" } else { "-" };
        let abs = value.unsigned_abs();
        if scale == 0 {
            return Some(format!("{sign}{abs}"));
        }
        let divisor = 10u128.checked_pow(scale)?;
        let whole = abs / divisor;
        let frac = abs % divisor;
        Some(format!(
            "{sign}{whole}.{frac:0width$}",
            width = scale as usize
        ))
    }
}

fn numeric_values_equal(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    if let (Some(da), Some(db)) = (ExactDecimal::parse(a), ExactDecimal::parse(b))
        && let Some((va, vb, _)) = ExactDecimal::align_pair(da, db)
    {
        return va == vb;
    }
    false
}

/// Вычисляет точную разницу и процентное изменение.
/// При нулевом `Before` возвращает `percent = Some("N/A")`.
/// При переполнении `i128` возвращает `(None, None, None)` без потери исходных значений.
fn compute_numeric_diff_metrics(
    before_raw: &str,
    after_raw: &str,
) -> (Option<String>, Option<String>, Option<bool>) {
    let (Some(da), Some(db)) = (
        ExactDecimal::parse(before_raw),
        ExactDecimal::parse(after_raw),
    ) else {
        return (None, None, None);
    };
    let Some((va, vb, scale)) = ExactDecimal::align_pair(da, db) else {
        return (None, None, None);
    };
    let Some(delta_val) = vb.checked_sub(va) else {
        return (None, None, None);
    };
    let Some(delta_str) = ExactDecimal::format_signed(delta_val, scale) else {
        return (None, None, None);
    };
    let is_increase = if delta_val > 0 {
        Some(true)
    } else if delta_val < 0 {
        Some(false)
    } else {
        None
    };

    let percent_str = if va == 0 {
        Some("N/A".to_string())
    } else {
        format_percentage_change(delta_val, va)
    };

    (Some(delta_str), percent_str, is_increase)
}

/// Вычисляет `(delta / base) * 100` в сотых долях процента (`basis points`) с округлением half-up.
fn format_percentage_change(delta: i128, base: i128) -> Option<String> {
    if base == 0 {
        return Some("N/A".to_string());
    }
    let negative = (delta < 0) ^ (base < 0);
    let abs_delta = delta.unsigned_abs();
    let abs_base = base.unsigned_abs();
    // Строго точный расчёт в u128 для basis points (delta * 10_000 / base) без fallback на f64.
    let num = abs_delta.checked_mul(10_000)?;
    let q = num / abs_base;
    let rem = num % abs_base;
    let scaled_bp = if rem >= abs_base - rem {
        q.checked_add(1)?
    } else {
        q
    };
    let sign = if scaled_bp == 0 {
        ""
    } else if negative {
        "-"
    } else {
        "+"
    };
    let whole = scaled_bp / 100;
    let frac = scaled_bp % 100;
    Some(format!("{sign}{whole}.{frac:02}%"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_text_diff_and_ignores_identical_content() {
        let same = compute_text_diff(b"a\nb\n", None, b"a\nb\n", None, false).unwrap();
        assert!(same.is_identical);
        assert_eq!(same.added_count, 0);
        assert_eq!(same.removed_count, 0);

        let diff =
            compute_text_diff(b"line1\nold\n", None, b"line1\nnew\nextra\n", None, false).unwrap();
        assert!(!diff.is_identical);
        assert_eq!(diff.removed_count, 1);
        assert_eq!(diff.added_count, 2);
        assert!(diff.unified.contains("-old"));
        assert!(diff.unified.contains("+new"));
    }

    #[test]
    fn computes_formatted_text_diff_and_falls_back_on_invalid_json() {
        let a = br#"{"b":1,"a":2}"#;
        let b = br#"{"b": 1, "a": 2}"#;
        let d = compute_text_diff(
            a,
            Some("application/json"),
            b,
            Some("application/json"),
            true,
        )
        .unwrap();
        assert!(d.is_identical);
        assert!(d.used_formatted);

        let bad =
            compute_text_diff(b"{bad", Some("application/json"), b"{bad2", None, true).unwrap();
        assert!(!bad.used_formatted);
        assert!(!bad.is_identical);
    }

    #[test]
    fn ignores_json_key_order_and_computes_exact_numeric_deltas() {
        let before = br#"{
            "data": {
                "statistics": [
                    { "requests": 118200, "impressions": 7850, "income": 22.10, "zero_base": 0 }
                ]
            },
            "keep": true
        }"#;
        let after = br#"{
            "keep": true,
            "data": {
                "statistics": [
                    { "income": 24.85, "impressions": 8210, "requests": 125400, "zero_base": 5, "added": "hi" }
                ]
            }
        }"#;

        let res = compute_json_diff(before, after).unwrap();
        assert!(!res.is_identical);
        assert_eq!(res.added_count, 1);
        assert_eq!(res.removed_count, 0);
        assert_eq!(res.changed_count, 4);

        let req_entry = res
            .entries
            .iter()
            .find(|e| e.path == "data.statistics[0].requests")
            .unwrap();
        assert_eq!(
            req_entry.kind,
            JsonDiffKind::NumericChanged {
                delta: Some("+7200".into()),
                percent: Some("+6.09%".into()),
                is_increase: Some(true),
            }
        );

        let imp_entry = res
            .entries
            .iter()
            .find(|e| e.path == "data.statistics[0].impressions")
            .unwrap();
        assert_eq!(
            imp_entry.kind,
            JsonDiffKind::NumericChanged {
                delta: Some("+360".into()),
                percent: Some("+4.59%".into()),
                is_increase: Some(true),
            }
        );

        let inc_entry = res
            .entries
            .iter()
            .find(|e| e.path == "data.statistics[0].income")
            .unwrap();
        assert_eq!(
            inc_entry.kind,
            JsonDiffKind::NumericChanged {
                delta: Some("+2.75".into()),
                percent: Some("+12.44%".into()),
                is_increase: Some(true),
            }
        );

        let zero_entry = res
            .entries
            .iter()
            .find(|e| e.path == "data.statistics[0].zero_base")
            .unwrap();
        assert_eq!(
            zero_entry.kind,
            JsonDiffKind::NumericChanged {
                delta: Some("+5".into()),
                percent: Some("N/A".into()),
                is_increase: Some(true),
            }
        );
    }

    #[test]
    fn detects_added_removed_type_changes_and_array_order() {
        let a = br#"{"removed":1,"type":10,"arr":[1,2]}"#;
        let b = br#"{"added":2,"type":"10","arr":[2,1]}"#;
        let res = compute_json_diff(a, b).unwrap();
        assert!(
            res.entries
                .iter()
                .any(|e| e.path == "removed" && e.kind == JsonDiffKind::Removed)
        );
        assert!(
            res.entries
                .iter()
                .any(|e| e.path == "added" && e.kind == JsonDiffKind::Added)
        );
        assert!(res.entries.iter().any(|e| matches!(
            (&e.path[..], &e.kind),
            (
                "type",
                JsonDiffKind::TypeChanged {
                    before_type: "number",
                    after_type: "string"
                }
            )
        )));
        assert!(res.entries.iter().any(|e| e.path == "arr[0]"));
        assert!(res.entries.iter().any(|e| e.path == "arr[1]"));
    }

    #[test]
    fn handles_huge_integers_and_overflow_without_losing_original_values() {
        let a = br#"{"big":9007199254740993,"huge":999999999999999999999999999999999999999999}"#;
        let b = br#"{"big":9007199254740995,"huge":999999999999999999999999999999999999999998}"#;
        let res = compute_json_diff(a, b).unwrap();
        let big = res.entries.iter().find(|e| e.path == "big").unwrap();
        assert_eq!(
            big.kind,
            JsonDiffKind::NumericChanged {
                delta: Some("+2".into()),
                percent: Some("0.00%".into()),
                is_increase: Some(true),
            }
        );
        let huge = res.entries.iter().find(|e| e.path == "huge").unwrap();
        assert_eq!(
            huge.kind,
            JsonDiffKind::NumericChanged {
                delta: None,
                percent: None,
                is_increase: None,
            }
        );
        assert_eq!(
            huge.before.as_deref(),
            Some("999999999999999999999999999999999999999999")
        );
    }

    #[test]
    fn rejects_invalid_duplicate_and_oversized_responses() {
        assert!(matches!(
            compute_json_diff(b"{bad", b"{}"),
            Err(DiffError::InvalidJson { side: "Before", .. })
        ));
        assert!(matches!(
            compute_json_diff(br#"{"k":1,"k":2}"#, br#"{"k":2}"#),
            Err(DiffError::DuplicateJsonKeys { side: "Before" })
        ));
        let huge = vec![b'a'; MAX_DIFF_BYTES + 1];
        assert!(matches!(
            compute_text_diff(&huge, None, b"a", None, false),
            Err(DiffError::TooLarge { .. })
        ));
    }

    #[test]
    fn handles_extreme_exponents_and_i128_boundaries_without_panicking() {
        // Экспонента i32::MIN раньше вызывала панику в exp.abs().
        assert!(ExactDecimal::parse("1e-2147483648").is_none());
        assert!(ExactDecimal::parse("1e2147483647").is_none());
        assert!(ExactDecimal::parse("1e999999999999999999999").is_none());
        assert!(ExactDecimal::parse("1e-999999999999999999999").is_none());

        // В JSON diff такие числа не должны паниковать; исходные значения сохраняются.
        let a = br#"{"x":1e-2147483648,"y":-170141183460469231731687303715884105728}"#;
        let b = br#"{"x":1e2147483647,"y":170141183460469231731687303715884105727}"#;
        let res = compute_json_diff(a, b).unwrap();
        let x = res.entries.iter().find(|e| e.path == "x").unwrap();
        assert_eq!(
            x.kind,
            JsonDiffKind::NumericChanged {
                delta: None,
                percent: None,
                is_increase: None,
            }
        );
        let y = res.entries.iter().find(|e| e.path == "y").unwrap();
        assert_eq!(
            y.kind,
            JsonDiffKind::NumericChanged {
                delta: None,
                percent: None,
                is_increase: None,
            }
        );

        // Переполнение при вычислении процентов не должно возвращать неточное значение из f64.
        let (delta, pct, dir) =
            compute_numeric_diff_metrics("1", "10000000000000000000000000000000000000");
        assert!(delta.is_some());
        assert_eq!(pct, None);
        assert_eq!(dir, Some(true));

        // JSON diff не путает обычный объект со служебным ключом serde_json с числом.
        let obj_a = br#"{"$serde_json::private::Number":"123"}"#;
        let obj_b = br#"{"$serde_json::private::Number":"456"}"#;
        let obj_res = compute_json_diff(obj_a, obj_b).unwrap();
        assert_eq!(obj_res.entries.len(), 1);
        assert_eq!(
            obj_res.entries[0].path,
            "[\"$serde_json::private::Number\"]"
        );
        assert_eq!(obj_res.entries[0].kind, JsonDiffKind::Changed);
    }
}
