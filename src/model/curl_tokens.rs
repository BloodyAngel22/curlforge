//! Лёгкий лексер cURL-команд и плейсхолдеров `{{name}}` для подсветки в редакторе.

use std::ops::Range;

use super::variable::validate_variable_name;

/// Категория токена для синтаксической подсветки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Command,
    Flag,
    Url,
    String,
    Number,
    Variable,
    VariableInvalid,
    Escape,
    Comment,
}

/// Разбивает текст cURL-команды на упорядоченные непересекающиеся диапазоны токенов,
/// полностью покрывающие исходную строку.
pub fn tokenize_curl(text: &str) -> Vec<(Range<usize>, TokenKind)> {
    if text.is_empty() {
        return Vec::new();
    }

    let mut raw_tokens = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut at_command_start = true;

    while i < len {
        let b = bytes[i];

        // Комментарии в начале строки или после пробелов.
        if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r')) {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            raw_tokens.push((start..i, TokenKind::Comment));
            continue;
        }

        // Перенос строки и обратный слэш продолжения команды.
        if b == b'\\' {
            let next_len = if i + 1 < len {
                text[i + 1..].chars().next().map_or(1, char::len_utf8)
            } else {
                0
            };
            raw_tokens.push((i..(i + 1 + next_len), TokenKind::Escape));
            i += 1 + next_len;
            continue;
        }

        // Пробельные символы.
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\n' {
                    // После обычного перевода строки, если не было `\`, ждём новую команду.
                    if start == 0 || bytes[i.saturating_sub(1)] != b'\\' {
                        at_command_start = false;
                    }
                }
                i += 1;
            }
            raw_tokens.push((start..i, TokenKind::Plain));
            continue;
        }

        // Плейсхолдер переменной вне строк.
        if let Some((end, kind)) = scan_placeholder(text, i) {
            raw_tokens.push((i..end, kind));
            i = end;
            at_command_start = false;
            continue;
        }

        // Строковые литералы `'...'` и `"..."` с выделением переменных `{{name}}` внутри.
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            let mut seg_start = start;
            while i < len {
                if quote == b'"' && bytes[i] == b'\\' && i + 1 < len {
                    i += 1 + text[i + 1..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if let Some((ph_end, ph_kind)) = scan_placeholder(text, i) {
                    if seg_start < i {
                        push_string_segment(&mut raw_tokens, text, seg_start..i);
                    }
                    raw_tokens.push((i..ph_end, ph_kind));
                    i = ph_end;
                    seg_start = i;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
            if seg_start < i {
                push_string_segment(&mut raw_tokens, text, seg_start..i);
            }
            at_command_start = false;
            continue;
        }

        // Некавыченный токен (команда, флаг, URL, число или обычный текст).
        let start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'\'' | b'"' | b'\\')
        {
            if i > start && bytes[i] == b'{' && i + 1 < len && bytes[i + 1] == b'{' {
                break;
            }
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }

        let word = &text[start..i];
        let kind = if at_command_start && word == "curl" {
            at_command_start = false;
            TokenKind::Command
        } else if word.starts_with('-') && word.len() > 1 {
            TokenKind::Flag
        } else if word.starts_with("http://") || word.starts_with("https://") {
            TokenKind::Url
        } else if word.chars().all(|c| c.is_ascii_digit() || c == '.')
            && word.chars().any(|c| c.is_ascii_digit())
        {
            TokenKind::Number
        } else {
            at_command_start = false;
            TokenKind::Plain
        };
        raw_tokens.push((start..i, kind));
    }

    coalesce_tokens(raw_tokens)
}

/// Подсвечивает URL даже если он стоит внутри кавычек без других токенов.
fn push_string_segment(out: &mut Vec<(Range<usize>, TokenKind)>, text: &str, range: Range<usize>) {
    let slice = &text[range.clone()];
    let inner_offset = usize::from(slice.starts_with('\'') || slice.starts_with('"'));
    let inner = &slice[inner_offset..];
    if inner.starts_with("http://") || inner.starts_with("https://") {
        if inner_offset > 0 {
            out.push((range.start..(range.start + inner_offset), TokenKind::String));
        }
        let close_offset = usize::from(inner.ends_with('\'') || inner.ends_with('"'));
        let url_end = range.end.saturating_sub(close_offset);
        if range.start + inner_offset < url_end {
            out.push(((range.start + inner_offset)..url_end, TokenKind::Url));
        }
        if url_end < range.end {
            out.push((url_end..range.end, TokenKind::String));
        }
    } else {
        out.push((range, TokenKind::String));
    }
}

/// Проверяет, начинается ли с позиции `start` плейсхолдер `{{...}}`.
fn scan_placeholder(text: &str, start: usize) -> Option<(usize, TokenKind)> {
    let rest = &text[start..];
    if !rest.starts_with("{{") {
        return None;
    }
    let after_open = start + 2;
    let rel_close = text[after_open..].find("}}")?;
    let end = after_open + rel_close + 2;
    let name = &text[after_open..(after_open + rel_close)];
    // Не захватываем многострочные конструкции как переменную.
    if name.contains('\n') {
        return None;
    }
    let kind = if validate_variable_name(name).is_ok() {
        TokenKind::Variable
    } else {
        TokenKind::VariableInvalid
    };
    Some((end, kind))
}

/// Объединяет соседние токены одного типа для уменьшения количества TextRun при рендере.
fn coalesce_tokens(tokens: Vec<(Range<usize>, TokenKind)>) -> Vec<(Range<usize>, TokenKind)> {
    let mut merged: Vec<(Range<usize>, TokenKind)> = Vec::with_capacity(tokens.len());
    for (range, kind) in tokens {
        if range.is_empty() {
            continue;
        }
        if let Some((last_range, last_kind)) = merged.last_mut()
            && *last_kind == kind
            && last_range.end == range.start
        {
            last_range.end = range.end;
            continue;
        }
        merged.push((range, kind));
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_every_byte_without_gaps_or_overlaps() {
        let src = "curl -G 'https://api.example.com/stats' \\\n  -H 'Authorization: Bearer {{token}}' \\\n  --data-urlencode 'item={{item_id}}'";
        let tokens = tokenize_curl(src);

        let mut expected_start = 0;
        for (range, _) in &tokens {
            assert_eq!(range.start, expected_start);
            assert!(range.end > range.start);
            expected_start = range.end;
        }
        assert_eq!(expected_start, src.len());
    }

    #[test]
    fn identifies_curl_elements_and_variables() {
        let src =
            "curl -G 'https://api.example.com/stats' -H 'Bearer {{token}}' --data 'n={{bad-name}}'";
        let tokens = tokenize_curl(src);

        let texts: Vec<_> = tokens.iter().map(|(r, k)| (&src[r.clone()], *k)).collect();
        assert!(texts.contains(&("curl", TokenKind::Command)));
        assert!(texts.contains(&("-G", TokenKind::Flag)));
        assert!(texts.contains(&("https://api.example.com/stats", TokenKind::Url)));
        assert!(texts.contains(&("{{token}}", TokenKind::Variable)));
        assert!(texts.contains(&("{{bad-name}}", TokenKind::VariableInvalid)));
    }
}
