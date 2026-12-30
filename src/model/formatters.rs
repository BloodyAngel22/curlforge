//! Разбор, форматирование, подсветка и ленивая модель дерева для JSON, XML и обычного текста.
//!
//! Модуль не зависит от GPUI и сторонних парсеров. Все рекурсивные операции защищены
//! лимитом глубины вложенности, чтобы большие или повреждённые ответы не вызывали переполнение стека.

use std::collections::HashSet;
use std::ops::Range;

/// Максимальная допустимая глубина вложенности при разборе JSON и XML.
pub const MAX_PARSE_DEPTH: usize = 256;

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

/// Узел JSON-документа с сохранением исходного порядка ключей и точного текста чисел.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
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

/// Разбирает строку как строгий JSON (RFC 8259) с сохранением порядка ключей и текста чисел.
pub fn parse_json(input: &str) -> Result<JsonValue, FormatParseError> {
    let mut parser = JsonParser::new(input);
    parser.skip_ws();
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(parser.err("Unexpected trailing characters after JSON value."));
    }
    Ok(value)
}

/// Проверяет, является ли строка валидным JSON-значением.
pub fn validate_json(input: &str) -> Result<(), FormatParseError> {
    parse_json(input).map(|_| ())
}

/// Форматирует JSON с отступами в 2 пробела, сохраняя порядок ключей и точность чисел.
pub fn pretty_print_json(input: &str) -> Result<String, FormatParseError> {
    let value = parse_json(input)?;
    let mut out = String::with_capacity(input.len() + input.len() / 3);
    write_json_pretty(&value, 0, &mut out);
    Ok(out)
}

/// Экранирует строку для безопасной вставки ВНУТРЬ JSON-строкового литерала (без внешних кавычек).
pub fn escape_json_string_content(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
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
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Записывает значение JSON с аккуратным форматированием.
fn write_json_pretty(value: &JsonValue, indent: usize, out: &mut String) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(true) => out.push_str("true"),
        JsonValue::Bool(false) => out.push_str("false"),
        JsonValue::Number(n) => out.push_str(n),
        JsonValue::String(s) => {
            out.push('"');
            out.push_str(&escape_json_string_content(s));
            out.push('"');
        }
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
                out.push('"');
                out.push_str(&escape_json_string_content(key));
                out.push_str("\": ");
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

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn err(&self, message: impl Into<String>) -> FormatParseError {
        FormatParseError {
            message: message.into(),
            offset: self.pos,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, FormatParseError> {
        if depth > MAX_PARSE_DEPTH {
            return Err(self.err("JSON nesting exceeds maximum supported depth."));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.parse_literal("true", JsonValue::Bool(true)),
            Some(b'f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some(b'n') => self.parse_literal("null", JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(JsonValue::Number),
            Some(b) => Err(self.err(format!("Unexpected character '{}' in JSON.", b as char))),
            None => Err(self.err("Unexpected end of JSON input.")),
        }
    }

    fn parse_literal(
        &mut self,
        lit: &str,
        value: JsonValue,
    ) -> Result<JsonValue, FormatParseError> {
        if self.src[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(value)
        } else {
            Err(self.err(format!("Expected '{lit}'.")))
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, FormatParseError> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(self.err("Expected ',' or ']' in JSON array.")),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, FormatParseError> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("Expected string key in JSON object."));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("Expected ':' after JSON object key."));
            }
            self.pos += 1;
            let value = self.parse_value(depth)?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_ws();
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => return Err(self.err("Expected ',' or '}' in JSON object.")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, FormatParseError> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(self.err("Unescaped control character in JSON string."));
            }
            if b == b'\\' {
                self.pos += 1;
                let Some(esc) = self.peek() else {
                    return Err(self.err("Unterminated escape sequence in JSON string."));
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // Суррогатная пара UTF-16.
                            if !self.src[self.pos..].starts_with("\\u") {
                                return Err(self.err("Missing low surrogate in JSON string."));
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(self.err("Invalid low surrogate in JSON string."));
                            }
                            let combined = 0x10000
                                + (((code - 0xD800) as u32) << 10)
                                + ((low - 0xDC00) as u32);
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| self.err("Invalid Unicode code point."))?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(self.err("Unexpected low surrogate in JSON string."));
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| self.err("Invalid Unicode escape."))?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(self.err("Invalid escape sequence in JSON string.")),
                }
                continue;
            }
            let ch = self.src[self.pos..].chars().next().expect("valid utf8");
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(self.err("Unterminated JSON string."))
    }

    fn parse_hex4(&mut self) -> Result<u16, FormatParseError> {
        if self.pos + 4 > self.bytes.len() {
            return Err(self.err("Incomplete \\uXXXX escape sequence."));
        }
        let slice = &self.src[self.pos..self.pos + 4];
        let val = u16::from_str_radix(slice, 16)
            .map_err(|_| self.err("Invalid hexadecimal digit in \\uXXXX escape."))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<String, FormatParseError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err("Invalid JSON number.")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("Expected digit after decimal point in JSON number."));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("Expected digit in JSON number exponent."));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(self.src[start..self.pos].to_string())
    }
}

/// Разбирает XML-документ в список корневых узлов (элементы, комментарии, PI).
pub fn parse_xml(input: &str) -> Result<Vec<XmlNode>, FormatParseError> {
    let mut parser = XmlParser::new(input);
    let nodes = parser.parse_nodes(None, 0)?;
    if !nodes.iter().any(|n| matches!(n, XmlNode::Element { .. })) {
        return Err(FormatParseError {
            message: "XML document does not contain a root element.".to_string(),
            offset: 0,
        });
    }
    Ok(nodes)
}

/// Форматирует XML-документ с аккуратными отступами в 2 пробела.
pub fn pretty_print_xml(input: &str) -> Result<String, FormatParseError> {
    let nodes = parse_xml(input)?;
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    for (idx, node) in nodes.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        write_xml_pretty(node, 0, &mut out);
    }
    Ok(out)
}

fn write_xml_pretty(node: &XmlNode, indent: usize, out: &mut String) {
    match node {
        XmlNode::ProcessingInstruction { target, content } => {
            push_indent(out, indent);
            out.push_str("<?");
            out.push_str(target);
            if !content.is_empty() {
                out.push(' ');
                out.push_str(content);
            }
            out.push_str("?>");
        }
        XmlNode::Comment(text) => {
            push_indent(out, indent);
            out.push_str("<!--");
            out.push_str(text);
            out.push_str("-->");
        }
        XmlNode::CData(text) => {
            push_indent(out, indent);
            out.push_str("<![CDATA[");
            out.push_str(text);
            out.push_str("]]>");
        }
        XmlNode::Text(text) => {
            push_indent(out, indent);
            out.push_str(&escape_xml_text(text));
        }
        XmlNode::Element {
            name,
            attributes,
            children,
        } => {
            push_indent(out, indent);
            out.push('<');
            out.push_str(name);
            for (k, v) in attributes {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                out.push_str(&escape_xml_attr(v));
                out.push('"');
            }
            if children.is_empty() {
                out.push_str("/>");
                return;
            }
            // Короткий единственный текстовый потомок оставляем на одной строке.
            if children.len() == 1
                && let XmlNode::Text(text) = &children[0]
                && !text.contains('\n')
            {
                out.push('>');
                out.push_str(&escape_xml_text(text));
                out.push_str("</");
                out.push_str(name);
                out.push('>');
                return;
            }
            out.push_str(">\n");
            for child in children {
                write_xml_pretty(child, indent + 1, out);
                out.push('\n');
            }
            push_indent(out, indent);
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
    }
}

fn escape_xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_xml_attr(text: &str) -> String {
    escape_xml_text(text).replace('"', "&quot;")
}

fn decode_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        if let Some(rel_semi) = rest.strip_prefix('&').and_then(|s| s.find(';')) {
            let entity = &rest[1..1 + rel_semi];
            let decoded = match entity {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += 2 + rel_semi;
                continue;
            }
        }
        let ch = rest.chars().next().expect("valid utf8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn err(&self, message: impl Into<String>) -> FormatParseError {
        FormatParseError {
            message: message.into(),
            offset: self.pos,
        }
    }

    fn skip_ws(&mut self) {
        let trimmed = self.rest().trim_start_matches([' ', '\t', '\r', '\n']);
        self.pos = self.src.len() - trimmed.len();
    }

    fn parse_nodes(
        &mut self,
        closing_tag: Option<&str>,
        depth: usize,
    ) -> Result<Vec<XmlNode>, FormatParseError> {
        if depth > MAX_PARSE_DEPTH {
            return Err(self.err("XML nesting exceeds maximum supported depth."));
        }
        let mut nodes = Vec::new();
        while self.pos < self.src.len() {
            if self.rest().starts_with('<') {
                if self.rest().starts_with("</") {
                    let Some(expected) = closing_tag else {
                        return Err(self.err("Unexpected closing XML tag."));
                    };
                    self.pos += 2;
                    let name = self.parse_name()?;
                    self.skip_ws();
                    if !self.rest().starts_with('>') {
                        return Err(self.err("Expected '>' in closing XML tag."));
                    }
                    self.pos += 1;
                    if name != expected {
                        return Err(self.err(format!(
                            "Mismatched closing tag '</{name}>', expected '</{expected}>'."
                        )));
                    }
                    return Ok(nodes);
                }
                if self.rest().starts_with("<!--") {
                    self.pos += 4;
                    let Some(end) = self.rest().find("-->") else {
                        return Err(self.err("Unterminated XML comment."));
                    };
                    let text = self.rest()[..end].to_string();
                    self.pos += end + 3;
                    nodes.push(XmlNode::Comment(text));
                    continue;
                }
                if self.rest().starts_with("<![CDATA[") {
                    self.pos += 9;
                    let Some(end) = self.rest().find("]]>") else {
                        return Err(self.err("Unterminated CDATA section."));
                    };
                    let text = self.rest()[..end].to_string();
                    self.pos += end + 3;
                    nodes.push(XmlNode::CData(text));
                    continue;
                }
                if self.rest().starts_with("<?") {
                    self.pos += 2;
                    let Some(end) = self.rest().find("?>") else {
                        return Err(self.err("Unterminated XML processing instruction."));
                    };
                    let inner = self.rest()[..end].trim();
                    self.pos += end + 2;
                    let (target, content) = match inner.find([' ', '\t', '\r', '\n']) {
                        Some(idx) => (inner[..idx].to_string(), inner[idx..].trim().to_string()),
                        None => (inner.to_string(), String::new()),
                    };
                    nodes.push(XmlNode::ProcessingInstruction { target, content });
                    continue;
                }
                if self.rest().starts_with("<!") {
                    // Пропускаем DOCTYPE/декларации безопасно без загрузки внешних сущностей.
                    let Some(end) = self.rest().find('>') else {
                        return Err(self.err("Unterminated XML declaration."));
                    };
                    self.pos += end + 1;
                    continue;
                }
                nodes.push(self.parse_element(depth + 1)?);
            } else {
                let end = self.rest().find('<').unwrap_or(self.rest().len());
                let raw = &self.rest()[..end];
                self.pos += end;
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    nodes.push(XmlNode::Text(decode_xml_entities(trimmed)));
                }
            }
        }
        if let Some(expected) = closing_tag {
            return Err(self.err(format!("Unclosed XML element '<{expected}>'.")));
        }
        Ok(nodes)
    }

    fn parse_element(&mut self, depth: usize) -> Result<XmlNode, FormatParseError> {
        self.pos += 1; // '<'
        let name = self.parse_name()?;
        let mut attributes = Vec::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                return Ok(XmlNode::Element {
                    name,
                    attributes,
                    children: Vec::new(),
                });
            }
            if self.rest().starts_with('>') {
                self.pos += 1;
                let children = self.parse_nodes(Some(&name), depth)?;
                return Ok(XmlNode::Element {
                    name,
                    attributes,
                    children,
                });
            }
            if self.pos >= self.src.len() {
                return Err(self.err(format!("Unclosed opening tag '<{name}'.")));
            }
            let attr_name = self.parse_name()?;
            self.skip_ws();
            if !self.rest().starts_with('=') {
                return Err(self.err(format!("Expected '=' after attribute '{attr_name}'.")));
            }
            self.pos += 1;
            self.skip_ws();
            let quote = self
                .rest()
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'')
                .ok_or_else(|| self.err(format!("Expected quoted value for '{attr_name}'.")))?;
            self.pos += quote.len_utf8();
            let Some(end) = self.rest().find(quote) else {
                return Err(self.err("Unterminated XML attribute value."));
            };
            let attr_val = decode_xml_entities(&self.rest()[..end]);
            self.pos += end + quote.len_utf8();
            attributes.push((attr_name, attr_val));
        }
    }

    fn parse_name(&mut self) -> Result<String, FormatParseError> {
        let start = self.pos;
        for ch in self.rest().chars() {
            if ch.is_alphanumeric() || matches!(ch, '_' | '-' | ':' | '.') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("Expected XML tag or attribute name."));
        }
        Ok(self.src[start..self.pos].to_string())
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
    if trimmed.starts_with('<') && parse_xml(trimmed).is_ok() {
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
            // Имя тега или закрывающий слэш.
            if i < len && matches!(text.as_bytes()[i], b'/' | b'?' | b'!') {
                i += 1;
            }
            let tag_end = text[i..]
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/' || c == '?')
                .map_or(len, |rel| i + rel);
            out.push((start..tag_end, ResponseTokenKind::Tag));
            i = tag_end;
            // Внутри открывающего тега подсвечиваем атрибуты и значения.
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

    /// Строит дерево из разобранного XML (элементы, атрибуты, текст, комментарии).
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
                    out.push('"');
                    out.push_str(&escape_json_string_content(&self.nodes[cid].label));
                    out.push_str("\":");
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
                out.push('"');
                if let Some(raw) = &node.leaf_copy_value {
                    out.push_str(&escape_json_string_content(raw));
                }
                out.push('"');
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
}
