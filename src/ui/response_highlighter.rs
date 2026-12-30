//! Ленивая подсветка JSON и XML для панели Response (Pretty).
//!
//! Хранит ссылку на `Rope` (O(1) клон в `ropey`) и токенизирует только фактически
//! запрошенный видимый диапазон байт, поэтому даже ответы размером 10 МиБ не вызывают
//! лишних полных копий и задержек при отрисовке.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    Context, HighlightStyle, SharedString, Window,
    component::input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope,
    },
};

use crate::model::{ResponseTokenKind, tokenize_json_slice, tokenize_xml_slice};

use super::theme::SyntaxPalette;

/// Создаёт фабрику подсветки для ответов JSON и XML.
pub fn response_highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|language| match language {
        "json" => Some(Box::new(ResponseHighlighter::new(ResponseLang::Json))),
        "xml" => Some(Box::new(ResponseHighlighter::new(ResponseLang::Xml))),
        _ => None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseLang {
    Json,
    Xml,
}

impl ResponseLang {
    fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Xml => "xml",
        }
    }
}

struct ResponseHighlighter {
    lang: ResponseLang,
    palette: SyntaxPalette,
    rope: Rope,
}

impl ResponseHighlighter {
    fn new(lang: ResponseLang) -> Self {
        Self {
            lang,
            palette: SyntaxPalette::dark(),
            rope: Rope::new(),
        }
    }

    fn style_for(&self, kind: ResponseTokenKind) -> HighlightStyle {
        match kind {
            ResponseTokenKind::Plain => HighlightStyle {
                color: Some(self.palette.plain),
                ..Default::default()
            },
            ResponseTokenKind::Key => HighlightStyle {
                color: Some(self.palette.json_key),
                ..Default::default()
            },
            ResponseTokenKind::String => HighlightStyle {
                color: Some(self.palette.string),
                ..Default::default()
            },
            ResponseTokenKind::Number => HighlightStyle {
                color: Some(self.palette.number),
                ..Default::default()
            },
            ResponseTokenKind::Boolean => HighlightStyle {
                color: Some(self.palette.json_bool),
                ..Default::default()
            },
            ResponseTokenKind::Null => HighlightStyle {
                color: Some(self.palette.json_null),
                ..Default::default()
            },
            ResponseTokenKind::Punctuation => HighlightStyle {
                color: Some(self.palette.text_dim()),
                ..Default::default()
            },
            ResponseTokenKind::Tag => HighlightStyle {
                color: Some(self.palette.xml_tag),
                ..Default::default()
            },
            ResponseTokenKind::Attribute => HighlightStyle {
                color: Some(self.palette.xml_attr),
                ..Default::default()
            },
            ResponseTokenKind::Comment => HighlightStyle {
                color: Some(self.palette.comment),
                ..Default::default()
            },
        }
    }
}

trait PaletteExt {
    fn text_dim(&self) -> gpui_kit::Hsla;
}

impl PaletteExt for SyntaxPalette {
    fn text_dim(&self) -> gpui_kit::Hsla {
        self.escape
    }
}

impl InputHighlighter for ResponseHighlighter {
    fn language(&self) -> SharedString {
        self.lang.as_str().into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        // O(1) копирование ссылки на дерево чанков ropey без копирования всего текста.
        self.rope = text.clone();
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, latest)) = edits.last() {
            self.update(None, latest, folding, window, cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.start >= range.end || self.rope.len() == 0 {
            return Vec::new();
        }
        let max_len = self.rope.len();
        let start = range.start.min(max_len);
        let end = range.end.min(max_len);
        if start >= end {
            return Vec::new();
        }

        // Не токенизируем гигантский одиночный диапазон длиннее 256 КиБ, чтобы сохранять 60 FPS.
        if end - start > 256 * 1024 {
            return vec![(range.start..range.end, HighlightStyle::default())];
        }

        let slice_text = self.rope.slice(start..end).to_string();

        let tokens = match self.lang {
            ResponseLang::Json => tokenize_json_slice(&slice_text),
            ResponseLang::Xml => tokenize_xml_slice(&slice_text),
        };

        let mut out = Vec::with_capacity(tokens.len() + 2);
        let mut cursor = range.start;
        for (tok_range, kind) in tokens {
            let abs_start = start + tok_range.start;
            let abs_end = start + tok_range.end;
            if cursor < abs_start {
                out.push((cursor..abs_start, HighlightStyle::default()));
            }
            if abs_start < abs_end {
                out.push((abs_start..abs_end, self.style_for(kind)));
                cursor = abs_end;
            }
        }
        if cursor < range.end {
            out.push((cursor..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
