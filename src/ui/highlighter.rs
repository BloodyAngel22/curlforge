//! Адаптер подсветки cURL и переменных `{{name}}` для `EditorState` из GPUI Base.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::{
    Context, FontWeight, HighlightStyle, SharedString, Window,
    component::input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope,
    },
};

use crate::model::{TokenKind, tokenize_curl};

use super::theme::active_syntax_palette;

/// Создаёт фабрику подсветки для cURL-редактора.
pub fn curl_highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|language| {
        if language == "curl" {
            Some(Box::new(CurlHighlighter::new()))
        } else {
            None
        }
    })
}

/// Инкрементально обновляемый кеш токенов cURL для текущего содержимого редактора.
struct CurlHighlighter {
    tokens: Vec<(Range<usize>, TokenKind)>,
}

impl CurlHighlighter {
    fn new() -> Self {
        Self { tokens: Vec::new() }
    }

    /// Преобразует категорию токена в стиль GPUI с актуальной палитрой активной темы.
    fn style_for(&self, kind: TokenKind) -> HighlightStyle {
        let palette = active_syntax_palette();
        match kind {
            TokenKind::Plain => HighlightStyle {
                color: Some(palette.plain),
                ..Default::default()
            },
            TokenKind::Command => HighlightStyle {
                color: Some(palette.command),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
            TokenKind::Flag => HighlightStyle {
                color: Some(palette.flag),
                ..Default::default()
            },
            TokenKind::Url => HighlightStyle {
                color: Some(palette.url),
                ..Default::default()
            },
            TokenKind::String => HighlightStyle {
                color: Some(palette.string),
                ..Default::default()
            },
            TokenKind::Number => HighlightStyle {
                color: Some(palette.number),
                ..Default::default()
            },
            TokenKind::Variable => HighlightStyle {
                color: Some(palette.variable_fg),
                background_color: Some(palette.variable_bg),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            },
            TokenKind::VariableInvalid => HighlightStyle {
                color: Some(palette.variable_invalid_fg),
                background_color: Some(palette.variable_invalid_bg),
                ..Default::default()
            },
            TokenKind::Escape => HighlightStyle {
                color: Some(palette.escape),
                ..Default::default()
            },
            TokenKind::Comment => HighlightStyle {
                color: Some(palette.comment),
                ..Default::default()
            },
        }
    }
}

impl InputHighlighter for CurlHighlighter {
    fn language(&self) -> SharedString {
        "curl".into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        // cURL-команды обычно компактны, поэтому полный проход лексером надёжнее
        // и избавляет от ошибок смещения при многострочных вставках и заменах.
        let full = text.to_string();
        self.tokens = tokenize_curl(&full);
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, latest_text)) = edits.last() {
            self.update(None, latest_text, folding, window, cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.start >= range.end {
            return Vec::new();
        }

        let mut out = Vec::new();
        let mut cursor = range.start;

        for (tok_range, kind) in &self.tokens {
            if tok_range.end <= range.start {
                continue;
            }
            if tok_range.start >= range.end {
                break;
            }
            let start = tok_range.start.max(range.start);
            let end = tok_range.end.min(range.end);
            if cursor < start {
                out.push((cursor..start, HighlightStyle::default()));
            }
            if start < end {
                out.push((start..end, self.style_for(*kind)));
                cursor = end;
            }
        }

        // Гарантируем полное покрытие запрошенного диапазона согласно контракту GPUI Base.
        if cursor < range.end {
            out.push((cursor..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
