//! Разбор, форматирование, подсветка и ленивая модель дерева для JSON, XML и обычного текста.
//!
//! Синтаксический разбор опирается на проверенные библиотеки `serde_json` (`arbitrary_precision`)
//! и `quick-xml` (без загрузки внешних сущностей и без раскрытия DTD/пользовательских сущностей).
//! Модуль не зависит от GPUI. Все операции защищены лимитами глубины вложенности и числа узлов.

use std::collections::HashSet;
use std::fmt;
use std::ops::Range;

use quick_xml::Reader;
use quick_xml::escape::escape as xml_escape;
use quick_xml::events::Event;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

/// Максимальная допустимая глубина вложенности при разборе JSON и XML.
/// Для JSON значение совпадает со стандартным лимитом рекурсии `serde_json` (128).
pub const MAX_PARSE_DEPTH: usize = 128;

/// Максимальное число XML-узлов, которое безопасно загружать в дерево/форматтер.
pub const MAX_XML_NODES: usize = 1_000_000;

/// Внутренний служебный ключ `serde_json` при включённом `arbitrary_precision`.
const SERDE_JSON_NUMBER_TOKEN: &str = "$serde_json::private::Number";

/// Порог числа ключей объекта JSON, после которого проверка дубликатов переходит на `HashSet`.
const DUP_KEY_HASHSET_THRESHOLD: usize = 16;

/// Определённый тип содержимого ответа.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFormat {
    Json,
    Xml,
    Text,
    Binary,
    Empty,
}

/// Категория токена для подсветки JSON / XML в панели Pretty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseTokenKind {
    Plain,
    Key,
    String,
    Number,
    Boolean,
    Null,
    Punctuation,
    Tag,
    Attribute,
    Comment,
}

/// Узел JSON-документа с сохранением исходного порядка ключей, дубликатов и точного текста чисел.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

/// Результат разбора JSON вместе с флагом наличия повторяющихся ключей в объектах.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonDocument {
    pub value: JsonValue,
    pub has_duplicate_keys: bool,
}

/// Узел XML-документа (элемент с атрибутами и дочерними узлами, текст, комментарий, CDATA, PI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlNode {
    Element {
        name: String,
        attributes: Vec<(String, String)>,
        children: Vec<XmlNode>,
    },
    Text(String),
    CData(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        content: String,
    },
}

/// Ошибка разбора JSON или XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatParseError {
    pub message: String,
    pub offset: usize,
}

/// Разбирает строку как строгий JSON (RFC 8259) через `serde_json` с сохранением порядка ключей,
/// обнаружением повторяющихся ключей и точным представлением больших/дробных чисел.
pub fn parse_json_doc(input: &str) -> Result<JsonDocument, FormatParseError> {
    let mut deserializer = serde_json::Deserializer::from_str(input);
    let mut has_duplicate_keys = false;
    let seed = JsonSeed {
        depth: 0,
        has_duplicate_keys: &mut has_duplicate_keys,
    };
    let value = seed.deserialize(&mut deserializer).map_err(|err| {
        let offset = line_col_to_byte_offset(input, err.line(), err.column());
        FormatParseError {
            message: err.to_string(),
            offset,
        }
    })?;
    deserializer.end().map_err(|err| {
        let offset = line_col_to_byte_offset(input, err.line(), err.column());
        FormatParseError {
            message: err.to_string(),
            offset,
        }
    })?;
    Ok(JsonDocument {
        value,
        has_duplicate_keys,
    })
}

/// Разбирает JSON и возвращает корневое значение (удобный фасад над [`parse_json_doc`]).
pub fn parse_json(input: &str) -> Result<JsonValue, FormatParseError> {
    parse_json_doc(input).map(|doc| doc.value)
}

/// Проверяет, является ли строка валидным JSON-значением.
pub fn validate_json(input: &str) -> Result<(), FormatParseError> {
    parse_json_doc(input).map(|_| ())
}

/// Форматирует JSON с отступами в 2 пробела и возвращает `(текст, есть_повторяющиеся_ключи)`.
/// Все повторяющиеся ключи сохраняются без потери данных.
pub fn pretty_print_json_with_info(input: &str) -> Result<(String, bool), FormatParseError> {
    let doc = parse_json_doc(input)?;
    let mut out = String::with_capacity(input.len() + input.len() / 3);
    write_json_pretty(&doc.value, 0, &mut out);
    Ok((out, doc.has_duplicate_keys))
}

/// Форматирует JSON с отступами в 2 пробела, сохраняя порядок ключей и точность чисел.
#[cfg(test)]
pub fn pretty_print_json(input: &str) -> Result<String, FormatParseError> {
    pretty_print_json_with_info(input).map(|(text, _)| text)
}

/// Экранирует строку для безопасной вставки ВНУТРЬ JSON-строкового литерала (без внешних кавычек),
/// используя сериализатор `serde_json`.
pub fn escape_json_string_content(value: &str) -> String {
    let serialized = serde_json::to_string(value).expect("serializing &str to JSON never fails");
    serialized[1..serialized.len() - 1].to_string()
}

/// Записывает экранированную JSON-строку в буфер без лишних промежуточных аллокаций.
fn write_json_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Записывает значение JSON с отступами в 2 пробела.
fn write_json_pretty(value: &JsonValue, indent: usize, out: &mut String) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(true) => out.push_str("true"),
        JsonValue::Bool(false) => out.push_str("false"),
        JsonValue::Number(n) => out.push_str(n),
        JsonValue::String(s) => write_json_string(s, out),
        JsonValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (idx, item) in items.iter().enumerate() {
                push_indent(out, indent + 1);
                write_json_pretty(item, indent + 1, out);
                if idx + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(out, indent);
            out.push(']');
        }
        JsonValue::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (idx, (key, val)) in entries.iter().enumerate() {
                push_indent(out, indent + 1);
                write_json_string(key, out);
                out.push_str(": ");
                write_json_pretty(val, indent + 1, out);
                if idx + 1 < entries.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(out, indent);
            out.push('}');
        }
    }
}

fn push_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// Преобразует позицию `(line, column)` от `serde_json` (нумерация с 1) в байтовое смещение.
fn line_col_to_byte_offset(input: &str, line: usize, col: usize) -> usize {
    if line == 0 {
        return 0;
    }
    let mut offset = 0usize;
    for (cur_line, chunk) in (1usize..).zip(input.split_inclusive('\n')) {
        if cur_line == line {
            let col_idx = col.saturating_sub(1);
            let mut byte_in_line = 0usize;
            for (i, ch) in chunk.char_indices() {
                if byte_in_line == col_idx {
                    return offset + i;
                }
                byte_in_line += ch.len_utf8();
            }
            return offset + chunk.len();
        }
        offset += chunk.len();
    }
    input.len()
}

struct JsonSeed<'a> {
    depth: usize,
    has_duplicate_keys: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for JsonSeed<'_> {
    type Value = JsonValue;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        if self.depth > MAX_PARSE_DEPTH {
            return Err(de::Error::custom(format!(
                "JSON nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."
            )));
        }
        deserializer.deserialize_any(JsonVisitor {
            depth: self.depth,
            has_duplicate_keys: self.has_duplicate_keys,
        })
    }
}

struct JsonVisitor<'a> {
    depth: usize,
    has_duplicate_keys: &'a mut bool,
}

impl<'de> Visitor<'de> for JsonVisitor<'_> {
    type Value = JsonValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(JsonValue::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(JsonValue::Number(v.to_string()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(JsonValue::Number(v.to_string()))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(JsonValue::Number(v.to_string()))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(JsonValue::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(JsonValue::String(v))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(JsonValue::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(JsonValue::Null)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let next_depth = self.depth + 1;
        if next_depth > MAX_PARSE_DEPTH {
            return Err(de::Error::custom(format!(
                "JSON nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."
            )));
        }
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(item) = seq.next_element_seed(JsonSeed {
            depth: next_depth,
            has_duplicate_keys: self.has_duplicate_keys,
        })? {
            items.push(item);
        }
        Ok(JsonValue::Array(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let Some(first_key) = map.next_key::<String>()? else {
            return Ok(JsonValue::Object(Vec::new()));
        };

        // С feature `arbitrary_precision` serde_json 1.0.157 передаёт числа через
        // `NumberDeserializer`, который вызывает `visit_string(String)` (владеющий String).
        // Обычный JSON из `Deserializer::from_str` всегда вызывает `visit_borrowed_str` или
        // `visit_str` (даже для экранированных строк), поэтому пользовательский объект
        // `{"$serde_json::private::Number": "123"}` никогда не путается с числом.
        if first_key == SERDE_JSON_NUMBER_TOKEN {
            let first_val = map.next_value_seed(NumberOrValueSeed {
                depth: self.depth,
                has_duplicate_keys: self.has_duplicate_keys,
            })?;
            match first_val {
                NumberOrValue::OwnedNumber(raw_num) => match map.next_key::<String>()? {
                    None => return Ok(JsonValue::Number(raw_num)),
                    Some(second_key) => {
                        let next_depth = self.depth + 1;
                        if next_depth > MAX_PARSE_DEPTH {
                            return Err(de::Error::custom(format!(
                                "JSON nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."
                            )));
                        }
                        let second_val = map.next_value_seed(JsonSeed {
                            depth: next_depth,
                            has_duplicate_keys: self.has_duplicate_keys,
                        })?;
                        let mut entries = vec![(first_key, JsonValue::String(raw_num))];
                        let mut dup_set: Option<HashSet<String>> = None;
                        push_object_entry(
                            &mut entries,
                            &mut dup_set,
                            second_key,
                            second_val,
                            self.has_duplicate_keys,
                        );
                        return finish_object_map(
                            map,
                            next_depth,
                            entries,
                            dup_set,
                            self.has_duplicate_keys,
                        );
                    }
                },
                NumberOrValue::Value(val) => {
                    let next_depth = self.depth + 1;
                    if next_depth > MAX_PARSE_DEPTH {
                        return Err(de::Error::custom(format!(
                            "JSON nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."
                        )));
                    }
                    let entries = vec![(first_key, val)];
                    return finish_object_map(
                        map,
                        next_depth,
                        entries,
                        None,
                        self.has_duplicate_keys,
                    );
                }
            }
        }

        let next_depth = self.depth + 1;
        if next_depth > MAX_PARSE_DEPTH {
            return Err(de::Error::custom(format!(
                "JSON nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."
            )));
        }
        let first_val = map.next_value_seed(JsonSeed {
            depth: next_depth,
            has_duplicate_keys: self.has_duplicate_keys,
        })?;
        let mut entries = Vec::with_capacity(map.size_hint().unwrap_or(0).saturating_add(1));
        entries.push((first_key, first_val));
        finish_object_map(map, next_depth, entries, None, self.has_duplicate_keys)
    }
}

enum NumberOrValue {
    OwnedNumber(String),
    Value(JsonValue),
}

struct NumberOrValueSeed<'a> {
    depth: usize,
    has_duplicate_keys: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for NumberOrValueSeed<'_> {
    type Value = NumberOrValue;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(NumberOrValueVisitor {
            depth: self.depth,
            has_duplicate_keys: self.has_duplicate_keys,
        })
    }
}

struct NumberOrValueVisitor<'a> {
    depth: usize,
    has_duplicate_keys: &'a mut bool,
}

impl<'de> Visitor<'de> for NumberOrValueVisitor<'_> {
    type Value = NumberOrValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON number token or regular JSON value")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(NumberOrValue::OwnedNumber(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::String(v.to_string())))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::String(v.to_string())))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Bool(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Number(v.to_string())))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Number(v.to_string())))
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Number(v.to_string())))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(NumberOrValue::Value(JsonValue::Null))
    }

    fn visit_seq<A>(self, seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let inner = JsonVisitor {
            depth: self.depth + 1,
            has_duplicate_keys: self.has_duplicate_keys,
        };
        inner.visit_seq(seq).map(NumberOrValue::Value)
    }

    fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let inner = JsonVisitor {
            depth: self.depth + 1,
            has_duplicate_keys: self.has_duplicate_keys,
        };
        inner.visit_map(map).map(NumberOrValue::Value)
    }
}

fn finish_object_map<'de, A>(
    mut map: A,
    next_depth: usize,
    mut entries: Vec<(String, JsonValue)>,
    mut dup_set: Option<HashSet<String>>,
    has_duplicate_keys: &mut bool,
) -> Result<JsonValue, A::Error>
where
    A: MapAccess<'de>,
{
    while let Some(key) = map.next_key::<String>()? {
        let value = map.next_value_seed(JsonSeed {
            depth: next_depth,
            has_duplicate_keys,
        })?;
        push_object_entry(&mut entries, &mut dup_set, key, value, has_duplicate_keys);
    }
    Ok(JsonValue::Object(entries))
}

fn push_object_entry(
    entries: &mut Vec<(String, JsonValue)>,
    dup_set: &mut Option<HashSet<String>>,
    key: String,
    value: JsonValue,
    has_duplicate_keys: &mut bool,
) {
    // Для небольших объектов проверяем дубликаты без аллокации HashSet,
    // а при росте переключаемся на HashSet для O(n) сложности.
    if let Some(set) = dup_set {
        if !set.insert(key.clone()) {
            *has_duplicate_keys = true;
        }
    } else if entries.len() >= DUP_KEY_HASHSET_THRESHOLD {
        let mut set: HashSet<String> = entries.iter().map(|(k, _)| k.clone()).collect();
        if !set.insert(key.clone()) {
            *has_duplicate_keys = true;
        }
        *dup_set = Some(set);
    } else if entries.iter().any(|(k, _)| k == &key) {
        *has_duplicate_keys = true;
    }
    entries.push((key, value));
}

struct XmlFrame {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

/// Разбирает XML-документ через `quick-xml` с безопасными ограничениями:
/// - удаляет ведущий UTF-8 BOM;
/// - запрещает `<!DOCTYPE>` и пользовательские/внешние сущности;
/// - требует ровно один корневой элемент;
/// - ограничивает глубину вложенности (`MAX_PARSE_DEPTH`) и общее число узлов (`MAX_XML_NODES`);
/// - сохраняет значимые пробелы и mixed content.
pub fn parse_xml(input: &str) -> Result<Vec<XmlNode>, FormatParseError> {
    let bom_len = if input.starts_with('\u{FEFF}') {
        '\u{FEFF}'.len_utf8()
    } else {
        0
    };
    let src = &input[bom_len..];

    let mut reader = Reader::from_str(src);
    {
        let cfg = reader.config_mut();
        cfg.check_end_names = true;
        cfg.check_comments = true;
        cfg.allow_unmatched_ends = false;
        cfg.allow_dangling_amp = false;
        cfg.trim_text_start = false;
        cfg.trim_text_end = false;
    }

    let mut roots: Vec<XmlNode> = Vec::new();
    let mut stack: Vec<XmlFrame> = Vec::new();
    let mut pending_text = String::new();
    let mut root_element_count = 0usize;
    let mut total_nodes = 0usize;

    let make_err = |msg: String, pos: u64| FormatParseError {
        message: msg,
        offset: bom_len + (pos as usize).min(src.len()),
    };

    let bump_nodes = |count: &mut usize, pos: u64| -> Result<(), FormatParseError> {
        *count += 1;
        if *count > MAX_XML_NODES {
            return Err(make_err(
                format!("XML document exceeds maximum supported node limit ({MAX_XML_NODES})."),
                pos,
            ));
        }
        Ok(())
    };

    let flush_text =
        |pending: &mut String, stack: &mut [XmlFrame], pos: u64| -> Result<(), FormatParseError> {
            if pending.is_empty() {
                return Ok(());
            }
            let text = std::mem::take(pending);
            if let Some(frame) = stack.last_mut() {
                frame.children.push(XmlNode::Text(text));
            } else if !text.trim().is_empty() {
                return Err(make_err(
                    "Unexpected text outside the XML root element.".to_string(),
                    pos,
                ));
            }
            Ok(())
        };

    loop {
        let pos_before = reader.buffer_position();
        let event = reader
            .read_event()
            .map_err(|err| make_err(err.to_string(), reader.buffer_position()))?;

        match event {
            Event::Eof => break,
            Event::Decl(decl) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                let content = String::from_utf8_lossy(decl.as_ref()).trim().to_string();
                let content = content
                    .strip_prefix("xml")
                    .map(str::trim_start)
                    .unwrap_or(&content)
                    .to_string();
                bump_nodes(&mut total_nodes, pos_before)?;
                push_node(
                    &mut roots,
                    &mut stack,
                    XmlNode::ProcessingInstruction {
                        target: "xml".to_string(),
                        content,
                    },
                );
            }
            Event::PI(pi) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                let raw = String::from_utf8_lossy(pi.as_ref());
                let inner = raw.trim();
                let (target, content) = match inner.find([' ', '\t', '\r', '\n']) {
                    Some(idx) => (inner[..idx].to_string(), inner[idx..].trim().to_string()),
                    None => (inner.to_string(), String::new()),
                };
                bump_nodes(&mut total_nodes, pos_before)?;
                push_node(
                    &mut roots,
                    &mut stack,
                    XmlNode::ProcessingInstruction { target, content },
                );
            }
            Event::Comment(c) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                let text = c
                    .decode()
                    .map_err(|err| make_err(err.to_string(), pos_before))?
                    .into_owned();
                bump_nodes(&mut total_nodes, pos_before)?;
                push_node(&mut roots, &mut stack, XmlNode::Comment(text));
            }
            Event::CData(c) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                let text = c
                    .decode()
                    .map_err(|err| make_err(err.to_string(), pos_before))?
                    .into_owned();
                bump_nodes(&mut total_nodes, pos_before)?;
                push_node(&mut roots, &mut stack, XmlNode::CData(text));
            }
            Event::DocType(_) => {
                return Err(make_err(
                    "XML DOCTYPE declarations are disabled for security reasons (no external or custom entity expansion). Showing raw response.".to_string(),
                    pos_before,
                ));
            }
            Event::Text(t) => {
                let text = t
                    .decode()
                    .map_err(|err| make_err(err.to_string(), pos_before))?;
                pending_text.push_str(&text);
            }
            Event::GeneralRef(r) => {
                if let Some(ch) = r
                    .resolve_char_ref()
                    .map_err(|err| make_err(err.to_string(), pos_before))?
                {
                    pending_text.push(ch);
                } else {
                    let entity = r
                        .decode()
                        .map_err(|err| make_err(err.to_string(), pos_before))?;
                    let resolved = match entity.as_ref() {
                        "lt" => '<',
                        "gt" => '>',
                        "amp" => '&',
                        "quot" => '"',
                        "apos" => '\'',
                        other => {
                            return Err(make_err(
                                format!(
                                    "Unsupported XML entity '&{other};'. External and DTD entity expansion is disabled."
                                ),
                                pos_before,
                            ));
                        }
                    };
                    pending_text.push(resolved);
                }
            }
            Event::Start(e) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                if stack.len() >= MAX_PARSE_DEPTH {
                    return Err(make_err(
                        format!("XML nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."),
                        pos_before,
                    ));
                }
                if stack.is_empty() {
                    root_element_count += 1;
                    if root_element_count > 1 {
                        return Err(make_err(
                            "XML document contains multiple root elements.".to_string(),
                            pos_before,
                        ));
                    }
                }
                bump_nodes(&mut total_nodes, pos_before)?;
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let attributes = parse_xml_attributes(&e, reader.decoder(), pos_before, &make_err)?;
                stack.push(XmlFrame {
                    name,
                    attributes,
                    children: Vec::new(),
                });
            }
            Event::Empty(e) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                if stack.len() >= MAX_PARSE_DEPTH {
                    return Err(make_err(
                        format!("XML nesting exceeds maximum supported depth ({MAX_PARSE_DEPTH})."),
                        pos_before,
                    ));
                }
                if stack.is_empty() {
                    root_element_count += 1;
                    if root_element_count > 1 {
                        return Err(make_err(
                            "XML document contains multiple root elements.".to_string(),
                            pos_before,
                        ));
                    }
                }
                bump_nodes(&mut total_nodes, pos_before)?;
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let attributes = parse_xml_attributes(&e, reader.decoder(), pos_before, &make_err)?;
                push_node(
                    &mut roots,
                    &mut stack,
                    XmlNode::Element {
                        name,
                        attributes,
                        children: Vec::new(),
                    },
                );
            }
            Event::End(_) => {
                flush_text(&mut pending_text, &mut stack, pos_before)?;
                let Some(frame) = stack.pop() else {
                    return Err(make_err(
                        "Unexpected closing XML tag.".to_string(),
                        pos_before,
                    ));
                };
                let preserve_space = frame
                    .attributes
                    .iter()
                    .any(|(k, v)| k == "xml:space" && v == "preserve");
                let cleaned_children = normalize_element_children(frame.children, preserve_space);
                push_node(
                    &mut roots,
                    &mut stack,
                    XmlNode::Element {
                        name: frame.name,
                        attributes: frame.attributes,
                        children: cleaned_children,
                    },
                );
            }
        }
    }

    flush_text(&mut pending_text, &mut stack, reader.buffer_position())?;
    if let Some(frame) = stack.pop() {
        return Err(make_err(
            format!("Unclosed XML element '<{}>'.", frame.name),
            reader.buffer_position(),
        ));
    }
    if root_element_count == 0 {
        return Err(FormatParseError {
            message: "XML document does not contain a root element.".to_string(),
            offset: 0,
        });
    }
    Ok(roots)
}

fn parse_xml_attributes<F>(
    start: &quick_xml::events::BytesStart<'_>,
    decoder: quick_xml::Decoder,
    pos: u64,
    make_err: &F,
) -> Result<Vec<(String, String)>, FormatParseError>
where
    F: Fn(String, u64) -> FormatParseError,
{
    let mut attributes = Vec::new();
    for attr_res in start.attributes().with_checks(true) {
        let attr = attr_res.map_err(|err| make_err(err.to_string(), pos))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let val = attr
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, decoder)
            .map_err(|err| make_err(err.to_string(), pos))?
            .into_owned();
        attributes.push((key, val));
    }
    Ok(attributes)
}

fn push_node(roots: &mut Vec<XmlNode>, stack: &mut [XmlFrame], node: XmlNode) {
    if let Some(frame) = stack.last_mut() {
        frame.children.push(node);
    } else {
        roots.push(node);
    }
}

/// Убирает чисто форматные пробелы между дочерними элементами, но сохраняет значимые пробелы
/// в текстовых элементах, mixed content и при `xml:space="preserve"`.
fn normalize_element_children(children: Vec<XmlNode>, preserve_space: bool) -> Vec<XmlNode> {
    if preserve_space {
        return children;
    }
    let has_non_text_child = children.iter().any(|c| !matches!(c, XmlNode::Text(_)));
    let has_non_ws_text = children
        .iter()
        .any(|c| matches!(c, XmlNode::Text(t) if !t.trim().is_empty()));
    if has_non_text_child && has_non_ws_text {
        // Mixed content: оставляем пробелы между текстом и тегами как есть.
        return children;
    }
    if has_non_text_child {
        return children
            .into_iter()
            .filter(|c| !matches!(c, XmlNode::Text(t) if t.trim().is_empty()))
            .collect();
    }
    children
}

/// Форматирует XML-документ с аккуратными отступами в 2 пробела, сохраняя mixed content и значимые пробелы.
pub fn pretty_print_xml(input: &str) -> Result<String, FormatParseError> {
    let nodes = parse_xml(input)?;
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    for (idx, node) in nodes.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        write_xml_pretty(node, 0, false, &mut out);
    }
    Ok(out)
}

fn element_has_mixed_or_preserved_content(
    attributes: &[(String, String)],
    children: &[XmlNode],
) -> bool {
    if attributes
        .iter()
        .any(|(k, v)| k == "xml:space" && v == "preserve")
    {
        return true;
    }
    let has_elem = children.iter().any(|c| !matches!(c, XmlNode::Text(_)));
    let has_non_ws_text = children
        .iter()
        .any(|c| matches!(c, XmlNode::Text(t) if !t.trim().is_empty()));
    has_elem && has_non_ws_text
}

fn write_xml_pretty(node: &XmlNode, indent: usize, inline: bool, out: &mut String) {
    match node {
        XmlNode::ProcessingInstruction { target, content } => {
            if !inline {
                push_indent(out, indent);
            }
            out.push_str("<?");
            out.push_str(target);
            if !content.is_empty() {
                out.push(' ');
                out.push_str(content);
            }
            out.push_str("?>");
        }
        XmlNode::Comment(text) => {
            if !inline {
                push_indent(out, indent);
            }
            out.push_str("<!--");
            out.push_str(text);
            out.push_str("-->");
        }
        XmlNode::CData(text) => {
            if !inline {
                push_indent(out, indent);
            }
            out.push_str("<![CDATA[");
            out.push_str(text);
            out.push_str("]]>");
        }
        XmlNode::Text(text) => {
            if !inline {
                push_indent(out, indent);
            }
            out.push_str(&xml_escape(text.as_str()));
        }
        XmlNode::Element {
            name,
            attributes,
            children,
        } => {
            if !inline {
                push_indent(out, indent);
            }
            out.push('<');
            out.push_str(name);
            for (k, v) in attributes {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                out.push_str(&xml_escape(v.as_str()));
                out.push('"');
            }
            if children.is_empty() {
                out.push_str("/>");
                return;
            }
            let keep_inline = inline
                || element_has_mixed_or_preserved_content(attributes, children)
                || (children.len() == 1
                    && matches!(&children[0], XmlNode::Text(t) if !t.contains('\n')));
            if keep_inline {
                out.push('>');
                for child in children {
                    write_xml_pretty(child, indent + 1, true, out);
                }
                out.push_str("</");
                out.push_str(name);
                out.push('>');
                return;
            }
            out.push_str(">\n");
            for child in children {
                write_xml_pretty(child, indent + 1, false, out);
                out.push('\n');
            }
            push_indent(out, indent);
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    }
}

/// Определяет формат тела ответа с учётом `Content-Type` и фактического содержимого.
pub fn detect_body_format(body: &[u8], content_type: Option<&str>) -> BodyFormat {
    if body.is_empty() {
        return BodyFormat::Empty;
    }
    if is_probably_binary(body, content_type) {
        return BodyFormat::Binary;
    }
    let Ok(text) = std::str::from_utf8(body) else {
        return BodyFormat::Binary;
    };
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if ct.contains("json") {
        return BodyFormat::Json;
    }
    if ct.contains("xml") || ct.contains("svg") {
        return BodyFormat::Xml;
    }
    let trimmed = text.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('[')) && validate_json(trimmed).is_ok() {
        return BodyFormat::Json;
    }
    let xml_trimmed = text.strip_prefix('\u{FEFF}').unwrap_or(text).trim_start();
    if xml_trimmed.starts_with('<') && parse_xml(text).is_ok() {
        return BodyFormat::Xml;
    }
    BodyFormat::Text
}

/// Проверяет, содержит ли тело бинарные байты или невалидный UTF-8.
pub fn is_probably_binary(body: &[u8], content_type: Option<&str>) -> bool {
    if body.is_empty() {
        return false;
    }
    if let Some(ct) = content_type {
        let lower = ct.to_ascii_lowercase();
        if lower.starts_with("image/")
            || lower.starts_with("audio/")
            || lower.starts_with("video/")
            || lower.contains("octet-stream")
            || lower.contains("pdf")
            || lower.contains("zip")
            || lower.contains("gzip")
            || lower.contains("protobuf")
        {
            return true;
        }
    }
    let sample = &body[..body.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    std::str::from_utf8(body).is_err()
}

/// Токенизирует фрагмент JSON для подсветки синтаксиса (без падений на невалидном тексте).
pub fn tokenize_json_slice(text: &str) -> Vec<(Range<usize>, ResponseTokenKind)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let start = i;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push((start..i, ResponseTokenKind::Plain));
            continue;
        }
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 1 + text[i + 1..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
            let mut look = i;
            while look < len && matches!(bytes[look], b' ' | b'\t') {
                look += 1;
            }
            let kind = if look < len && bytes[look] == b':' {
                ResponseTokenKind::Key
            } else {
                ResponseTokenKind::String
            };
            out.push((start..i, kind));
            continue;
        }
        if b == b'-' || b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                i += 1;
            }
            out.push((start..i, ResponseTokenKind::Number));
            continue;
        }
        if text[i..].starts_with("true") {
            out.push((i..(i + 4), ResponseTokenKind::Boolean));
            i += 4;
            continue;
        }
        if text[i..].starts_with("false") {
            out.push((i..(i + 5), ResponseTokenKind::Boolean));
            i += 5;
            continue;
        }
        if text[i..].starts_with("null") {
            out.push((i..(i + 4), ResponseTokenKind::Null));
            i += 4;
            continue;
        }
        if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            out.push((i..(i + 1), ResponseTokenKind::Punctuation));
            i += 1;
            continue;
        }
        let ch = text[i..].chars().next().expect("valid utf8");
        out.push((i..(i + ch.len_utf8()), ResponseTokenKind::Plain));
        i += ch.len_utf8();
    }

    out
}

/// Токенизирует фрагмент XML для подсветки синтаксиса.
pub fn tokenize_xml_slice(text: &str) -> Vec<(Range<usize>, ResponseTokenKind)> {
    let mut out = Vec::new();
    let len = text.len();
    let mut i = 0;

    while i < len {
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(len, |e| i + e + 3);
            out.push((i..end, ResponseTokenKind::Comment));
            i = end;
            continue;
        }
        if rest.starts_with('<') {
            let start = i;
            i += 1;
            if i < len && matches!(text.as_bytes()[i], b'/' | b'?' | b'!') {
                i += 1;
            }
            let tag_end = text[i..]
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/' || c == '?')
                .map_or(len, |rel| i + rel);
            out.push((start..tag_end, ResponseTokenKind::Tag));
            i = tag_end;
            while i < len {
                let b = text.as_bytes()[i];
                if b == b'>' {
                    out.push((i..(i + 1), ResponseTokenKind::Tag));
                    i += 1;
                    break;
                }
                if b == b'/' && i + 1 < len && text.as_bytes()[i + 1] == b'>' {
                    out.push((i..(i + 2), ResponseTokenKind::Tag));
                    i += 2;
                    break;
                }
                if b == b'"' || b == b'\'' {
                    let q = b;
                    let s = i;
                    i += 1;
                    while i < len && text.as_bytes()[i] != q {
                        i += text[i..].chars().next().map_or(1, char::len_utf8);
                    }
                    if i < len {
                        i += 1;
                    }
                    out.push((s..i, ResponseTokenKind::String));
                    continue;
                }
                if b.is_ascii_whitespace() || b == b'=' {
                    out.push((i..(i + 1), ResponseTokenKind::Punctuation));
                    i += 1;
                    continue;
                }
                let attr_end = text[i..]
                    .find(|c: char| c.is_whitespace() || c == '=' || c == '>' || c == '/')
                    .map_or(len, |rel| i + rel);
                if attr_end == i {
                    let ch = text[i..].chars().next().expect("valid utf8");
                    i += ch.len_utf8();
                } else {
                    out.push((i..attr_end, ResponseTokenKind::Attribute));
                    i = attr_end;
                }
            }
            continue;
        }
        let next_lt = rest.find('<').unwrap_or(rest.len());
        out.push((i..(i + next_lt), ResponseTokenKind::Plain));
        i += next_lt;
    }

    out
}

/// Тип значения узла в интерактивном дереве ответа.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeValueKind {
    Object,
    Array,
    String,
    Number,
    Boolean,
    Null,
    Element,
    Attribute,
    Text,
    Comment,
}

/// Одна видимая строка виртуализированного дерева ответа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatTreeRow {
    /// Стабильный идентификатор узла для хранения состояния раскрытия и копирования.
    pub node_id: usize,
    pub depth: usize,
    pub label: String,
    pub value_preview: String,
    pub kind: TreeValueKind,
    pub expandable: bool,
    pub expanded: bool,
}

/// Плоское индексированное дерево для быстрого ленивого отображения больших JSON и XML.
/// Видимые строки пересчитываются только при раскрытии/сворачивании узла.
#[derive(Debug, Clone)]
pub struct ResponseTree {
    nodes: Vec<IndexedTreeNode>,
    roots: Vec<usize>,
    expanded: HashSet<usize>,
    visible: Vec<FlatTreeRow>,
}

#[derive(Debug, Clone)]
struct IndexedTreeNode {
    label: String,
    value_preview: String,
    /// Для листьев хранится точное значение; для контейнеров строка формируется лениво при копировании.
    leaf_copy_value: Option<String>,
    kind: TreeValueKind,
    children: Vec<usize>,
}

impl ResponseTree {
    /// Строит дерево из разобранного JSON; по умолчанию раскрыт только корень и первый уровень.
    pub fn from_json(value: &JsonValue) -> Self {
        let mut nodes = Vec::new();
        let root_id = build_json_tree_node(&mut nodes, "root".to_string(), value);
        let mut expanded = HashSet::new();
        expanded.insert(root_id);
        let mut tree = Self {
            nodes,
            roots: vec![root_id],
            expanded,
            visible: Vec::new(),
        };
        tree.rebuild_visible();
        tree
    }

    /// Строит дерево из разобранного XML (элементы, атрибуты, текст, комментарии, CDATA).
    pub fn from_xml(roots_xml: &[XmlNode]) -> Self {
        let mut nodes = Vec::new();
        let mut roots = Vec::new();
        for node in roots_xml {
            if let Some(id) = build_xml_tree_node(&mut nodes, node) {
                roots.push(id);
            }
        }
        let mut expanded = HashSet::new();
        for &r in &roots {
            expanded.insert(r);
        }
        let mut tree = Self {
            nodes,
            roots,
            expanded,
            visible: Vec::new(),
        };
        tree.rebuild_visible();
        tree
    }

    /// Возвращает текущие видимые строки для `uniform_list`.
    pub fn visible_rows(&self) -> &[FlatTreeRow] {
        &self.visible
    }

    /// Переключает состояние раскрытия узла и обновляет только список видимых строк.
    pub fn toggle(&mut self, node_id: usize) {
        if node_id >= self.nodes.len() || self.nodes[node_id].children.is_empty() {
            return;
        }
        if !self.expanded.remove(&node_id) {
            self.expanded.insert(node_id);
        }
        self.rebuild_visible();
    }

    /// Сворачивает все узлы, кроме корней.
    pub fn collapse_all(&mut self) {
        self.expanded.clear();
        for &r in &self.roots {
            self.expanded.insert(r);
        }
        self.rebuild_visible();
    }

    /// Возвращает текст для копирования конкретного узла (для контейнеров сериализуется по требованию).
    pub fn copy_value_for(&self, node_id: usize) -> String {
        let Some(node) = self.nodes.get(node_id) else {
            return String::new();
        };
        if let Some(val) = &node.leaf_copy_value {
            return val.clone();
        }
        match node.kind {
            TreeValueKind::Object | TreeValueKind::Array => {
                let mut out = String::new();
                self.serialize_json_node(node_id, &mut out);
                out
            }
            _ => node.value_preview.clone(),
        }
    }

    /// Сериализует JSON-поддерево в компактную строку только при явном копировании.
    fn serialize_json_node(&self, node_id: usize, out: &mut String) {
        let node = &self.nodes[node_id];
        match node.kind {
            TreeValueKind::Object => {
                out.push('{');
                for (idx, &cid) in node.children.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    write_json_string(&self.nodes[cid].label, out);
                    out.push(':');
                    self.serialize_json_node(cid, out);
                }
                out.push('}');
            }
            TreeValueKind::Array => {
                out.push('[');
                for (idx, &cid) in node.children.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    self.serialize_json_node(cid, out);
                }
                out.push(']');
            }
            TreeValueKind::String => {
                if let Some(raw) = &node.leaf_copy_value {
                    write_json_string(raw, out);
                } else {
                    out.push_str("\"\"");
                }
            }
            _ => {
                if let Some(raw) = &node.leaf_copy_value {
                    out.push_str(raw);
                }
            }
        }
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        // Итеративный стек предотвращает переполнение стека на глубоких документах.
        let mut stack: Vec<(usize, usize)> = self.roots.iter().rev().map(|&id| (id, 0)).collect();
        while let Some((node_id, depth)) = stack.pop() {
            let node = &self.nodes[node_id];
            let expandable = !node.children.is_empty();
            let expanded = expandable && self.expanded.contains(&node_id);
            self.visible.push(FlatTreeRow {
                node_id,
                depth,
                label: node.label.clone(),
                value_preview: node.value_preview.clone(),
                kind: node.kind,
                expandable,
                expanded,
            });
            if expanded {
                for &child in node.children.iter().rev() {
                    stack.push((child, depth + 1));
                }
            }
        }
    }
}

fn build_json_tree_node(
    nodes: &mut Vec<IndexedTreeNode>,
    label: String,
    value: &JsonValue,
) -> usize {
    let id = nodes.len();
    nodes.push(IndexedTreeNode {
        label,
        value_preview: String::new(),
        leaf_copy_value: None,
        kind: TreeValueKind::Null,
        children: Vec::new(),
    });

    match value {
        JsonValue::Null => {
            nodes[id].value_preview = "null".to_string();
            nodes[id].leaf_copy_value = Some("null".to_string());
            nodes[id].kind = TreeValueKind::Null;
        }
        JsonValue::Bool(b) => {
            let text = if *b { "true" } else { "false" };
            nodes[id].value_preview = text.to_string();
            nodes[id].leaf_copy_value = Some(text.to_string());
            nodes[id].kind = TreeValueKind::Boolean;
        }
        JsonValue::Number(n) => {
            nodes[id].value_preview = n.clone();
            nodes[id].leaf_copy_value = Some(n.clone());
            nodes[id].kind = TreeValueKind::Number;
        }
        JsonValue::String(s) => {
            let preview = if s.chars().count() > 140 {
                let short: String = s.chars().take(140).collect();
                format!("\"{short}…\"")
            } else {
                format!("\"{s}\"")
            };
            nodes[id].value_preview = preview;
            nodes[id].leaf_copy_value = Some(s.clone());
            nodes[id].kind = TreeValueKind::String;
        }
        JsonValue::Array(items) => {
            nodes[id].kind = TreeValueKind::Array;
            nodes[id].value_preview = if items.is_empty() {
                "[]".to_string()
            } else {
                format!("[{} items]", items.len())
            };
            let mut children = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                children.push(build_json_tree_node(nodes, format!("[{idx}]"), item));
            }
            nodes[id].children = children;
        }
        JsonValue::Object(entries) => {
            nodes[id].kind = TreeValueKind::Object;
            nodes[id].value_preview = if entries.is_empty() {
                "{}".to_string()
            } else {
                format!("{{{} keys}}", entries.len())
            };
            let mut children = Vec::with_capacity(entries.len());
            for (key, val) in entries {
                children.push(build_json_tree_node(nodes, key.clone(), val));
            }
            nodes[id].children = children;
        }
    }
    id
}

fn build_xml_tree_node(nodes: &mut Vec<IndexedTreeNode>, node: &XmlNode) -> Option<usize> {
    let id = nodes.len();
    match node {
        XmlNode::Element {
            name,
            attributes,
            children,
        } => {
            nodes.push(IndexedTreeNode {
                label: format!("<{name}>"),
                value_preview: String::new(),
                leaf_copy_value: Some(name.clone()),
                kind: TreeValueKind::Element,
                children: Vec::new(),
            });
            let mut child_ids = Vec::with_capacity(attributes.len() + children.len());
            for (k, v) in attributes {
                let attr_id = nodes.len();
                nodes.push(IndexedTreeNode {
                    label: format!("@{k}"),
                    value_preview: format!("\"{v}\""),
                    leaf_copy_value: Some(v.clone()),
                    kind: TreeValueKind::Attribute,
                    children: Vec::new(),
                });
                child_ids.push(attr_id);
            }
            for child in children {
                if let Some(cid) = build_xml_tree_node(nodes, child) {
                    child_ids.push(cid);
                }
            }
            nodes[id].value_preview = if child_ids.is_empty() {
                String::new()
            } else {
                format!("({} items)", child_ids.len())
            };
            nodes[id].children = child_ids;
            Some(id)
        }
        XmlNode::Text(text) => {
            nodes.push(IndexedTreeNode {
                label: "#text".to_string(),
                value_preview: format!("\"{text}\""),
                leaf_copy_value: Some(text.clone()),
                kind: TreeValueKind::Text,
                children: Vec::new(),
            });
            Some(id)
        }
        XmlNode::CData(text) => {
            nodes.push(IndexedTreeNode {
                label: "#cdata".to_string(),
                value_preview: format!("\"{text}\""),
                leaf_copy_value: Some(text.clone()),
                kind: TreeValueKind::Text,
                children: Vec::new(),
            });
            Some(id)
        }
        XmlNode::Comment(text) => {
            nodes.push(IndexedTreeNode {
                label: "#comment".to_string(),
                value_preview: text.clone(),
                leaf_copy_value: Some(text.clone()),
                kind: TreeValueKind::Comment,
                children: Vec::new(),
            });
            Some(id)
        }
        XmlNode::ProcessingInstruction { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_pretty_prints_json_preserving_key_order_and_numbers() {
        let raw = r#"{"z":1.50,"a":"привет \"мир\"","b":[true,false,null,42],"nested":{}}"#;
        let pretty = pretty_print_json(raw).expect("valid json");
        assert!(pretty.find("\"z\"").unwrap() < pretty.find("\"a\"").unwrap());
        assert!(pretty.contains("1.50"));
        assert!(pretty.contains("\"привет \\\"мир\\\"\""));
        assert!(pretty.contains("true"));
        assert!(pretty.contains("null"));
    }

    #[test]
    fn preserves_huge_integers_decimals_and_primitives_at_root() {
        let huge = "99999999999999999999999999999999999999.12345678901234567890";
        let raw = format!(r#"{{"huge":{huge},"zero":0.00,"exp":1e200}}"#);
        let doc = parse_json_doc(&raw).unwrap();
        assert!(!doc.has_duplicate_keys);
        let pretty = pretty_print_json(&raw).unwrap();
        assert!(pretty.contains(huge));
        assert!(pretty.contains("0.00"));
        // serde_json с arbitrary_precision нормализует экспоненту без потери точности: 1e200 -> 1e+200.
        assert!(pretty.contains("1e+200"));

        assert_eq!(parse_json("42").unwrap(), JsonValue::Number("42".into()));
        assert_eq!(parse_json("true").unwrap(), JsonValue::Bool(true));
        assert_eq!(parse_json("null").unwrap(), JsonValue::Null);
        assert_eq!(
            parse_json("\"hello 🚀\"").unwrap(),
            JsonValue::String("hello 🚀".into())
        );
    }

    #[test]
    fn detects_and_preserves_duplicate_json_keys_without_data_loss() {
        let raw = r#"{"k":1,"other":"x","k":2}"#;
        let (pretty, has_dups) = pretty_print_json_with_info(raw).unwrap();
        assert!(has_dups);
        assert_eq!(pretty.matches("\"k\"").count(), 2);
        assert!(pretty.contains("1"));
        assert!(pretty.contains("2"));

        let doc = parse_json_doc(raw).unwrap();
        assert!(doc.has_duplicate_keys);
        let tree = ResponseTree::from_json(&doc.value);
        let k_count = tree
            .visible_rows()
            .iter()
            .filter(|r| r.label == "k")
            .count();
        assert_eq!(k_count, 2);
    }

    #[test]
    fn rejects_excessive_json_nesting_depth() {
        let depth = MAX_PARSE_DEPTH + 10;
        let input = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse_json(&input).is_err());
    }

    #[test]
    fn builds_lazy_json_tree_and_toggles_nodes() {
        let val = parse_json(r#"{"user":{"name":"Ada","scores":[10,20]}}"#).unwrap();
        let mut tree = ResponseTree::from_json(&val);
        // По умолчанию раскрыт только корень.
        assert_eq!(tree.visible_rows().len(), 2);
        let user_id = tree.visible_rows()[1].node_id;
        tree.toggle(user_id);
        assert_eq!(tree.visible_rows().len(), 4);
        tree.toggle(user_id);
        assert_eq!(tree.visible_rows().len(), 2);
    }

    #[test]
    fn parses_formats_and_builds_tree_for_xml() {
        let raw =
            r#"<?xml version="1.0"?><root id="1"><item>Hello &amp; World</item><empty/></root>"#;
        let pretty = pretty_print_xml(raw).expect("valid xml");
        assert!(pretty.contains("  <item>Hello &amp; World</item>"));
        assert!(pretty.contains("  <empty/>"));

        let parsed = parse_xml(raw).unwrap();
        let tree = ResponseTree::from_xml(&parsed);
        assert!(tree.visible_rows().iter().any(|r| r.label == "<root>"));
        assert!(tree.visible_rows().iter().any(|r| r.label == "@id"));
    }

    #[test]
    fn handles_xml_bom_namespaces_mixed_content_cdata_and_security_rules() {
        // UTF-8 BOM + namespaces + mixed content + CDATA + comment.
        let with_bom = "\u{FEFF}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
            <ns:root xmlns:ns=\"urn:test\"><!-- note --><p>Hello <b>world</b> &amp; friends</p>\
            <raw><![CDATA[<not>&a;tag]]></raw><sp xml:space=\"preserve\">  kept  </sp></ns:root>";
        let pretty = pretty_print_xml(with_bom).unwrap();
        assert!(pretty.contains("<ns:root xmlns:ns=\"urn:test\">"));
        assert!(pretty.contains("<!-- note -->"));
        assert!(pretty.contains("<p>Hello <b>world</b> &amp; friends</p>"));
        assert!(pretty.contains("<![CDATA[<not>&a;tag]]>"));
        assert!(pretty.contains("<sp xml:space=\"preserve\">  kept  </sp>"));

        // Reject multiple root elements.
        assert!(parse_xml("<a/><b/>").is_err());

        // Reject DOCTYPE and custom entities (XXE / billion laughs protection).
        let xxe =
            r#"<!DOCTYPE root [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><root>&xxe;</root>"#;
        let err = parse_xml(xxe).unwrap_err();
        assert!(err.message.contains("DOCTYPE"));
        assert!(parse_xml("<root>&custom;</root>").is_err());

        // Reject excessive XML nesting.
        let depth = MAX_PARSE_DEPTH + 5;
        let deep = format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
        assert!(parse_xml(&deep).is_err());

        // Reject text outside root element and empty document.
        assert!(parse_xml("garbage<root/>").is_err());
        assert!(parse_xml("<!-- only comment -->").is_err());
    }

    #[test]
    fn decodes_many_xml_entities_in_linear_time() {
        let payload = format!("<root>{}</root>", "&amp;".repeat(20_000));
        let nodes = parse_xml(&payload).unwrap();
        let XmlNode::Element { children, .. } = &nodes[0] else {
            panic!("expected root element");
        };
        let Some(XmlNode::Text(text)) = children.first() else {
            panic!("expected merged text node");
        };
        assert_eq!(text.len(), 20_000);
        assert!(text.bytes().all(|b| b == b'&'));
    }

    #[test]
    fn rejects_invalid_json_and_detects_binary_data() {
        assert!(parse_json("{broken").is_err());
        assert!(is_probably_binary(
            &[0x89, b'P', b'N', b'G', 0, 1],
            Some("image/png")
        ));
        assert!(!is_probably_binary(b"plain text", Some("text/plain")));
    }

    #[test]
    fn escapes_json_string_content_correctly() {
        assert_eq!(
            escape_json_string_content("John \"Smith\"\\\n\t🚀"),
            r#"John \"Smith\"\\\n\t🚀"#
        );
    }

    #[test]
    fn detects_xml_format_with_utf8_bom() {
        let bom_xml = "\u{FEFF}<root><ok>1</ok></root>".as_bytes();
        assert_eq!(detect_body_format(bom_xml, None), BodyFormat::Xml);
    }

    #[test]
    fn treats_serde_json_private_number_key_as_regular_object() {
        // Обычный JSON-объект со служебным ключом должен оставаться объектом, а не числом.
        let single = r#"{"$serde_json::private::Number":"123"}"#;
        let parsed = parse_json(single).unwrap();
        assert_eq!(
            parsed,
            JsonValue::Object(vec![(
                "$serde_json::private::Number".to_string(),
                JsonValue::String("123".to_string()),
            )])
        );
        let pretty = pretty_print_json(single).unwrap();
        assert!(pretty.contains("\"$serde_json::private::Number\": \"123\""));
        let tree = ResponseTree::from_json(&parsed);
        assert!(
            tree.visible_rows()
                .iter()
                .any(|r| r.label == "$serde_json::private::Number")
        );

        // Экранированный ключ и нечисловое значение.
        let escaped = r#"{"\u0024serde_json::private::Number":"\u00342"}"#;
        assert_eq!(
            parse_json(escaped).unwrap(),
            JsonValue::Object(vec![(
                "$serde_json::private::Number".to_string(),
                JsonValue::String("42".to_string()),
            )])
        );
        let non_num = r#"{"$serde_json::private::Number":"hello"}"#;
        assert!(matches!(parse_json(non_num).unwrap(), JsonValue::Object(_)));

        // Дополнительные поля, вложенность и дубликаты.
        let with_extra = r#"{"$serde_json::private::Number":"123","other":99}"#;
        assert!(matches!(
            parse_json(with_extra).unwrap(),
            JsonValue::Object(ref v) if v.len() == 2
        ));
        let nested = r#"{"wrap":{"$serde_json::private::Number":"999999999999999999999999"}}"#;
        let nested_val = parse_json(nested).unwrap();
        assert!(matches!(
            nested_val,
            JsonValue::Object(ref v) if matches!(v[0].1, JsonValue::Object(_))
        ));
        let dup = r#"{"$serde_json::private::Number":"1","$serde_json::private::Number":"2"}"#;
        let dup_doc = parse_json_doc(dup).unwrap();
        assert!(dup_doc.has_duplicate_keys);
        assert!(matches!(dup_doc.value, JsonValue::Object(ref v) if v.len() == 2));
    }
}
