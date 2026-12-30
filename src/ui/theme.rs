//! Цветовая палитра тёмной темы CurlForge в стиле Zed / Linear / Bruno.

use gpui_kit::{
    App, Hsla,
    component::theme::{Theme, ThemeMode},
    hsla, rgb,
};

/// Цвета синтаксической подсветки cURL и переменных шаблона.
#[derive(Debug, Clone, Copy)]
pub struct SyntaxPalette {
    pub plain: Hsla,
    pub command: Hsla,
    pub flag: Hsla,
    pub url: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub variable_fg: Hsla,
    pub variable_bg: Hsla,
    pub variable_invalid_fg: Hsla,
    pub variable_invalid_bg: Hsla,
    pub escape: Hsla,
    pub comment: Hsla,
    pub json_key: Hsla,
    pub json_bool: Hsla,
    pub json_null: Hsla,
    pub xml_tag: Hsla,
    pub xml_attr: Hsla,
}

impl SyntaxPalette {
    /// Возвращает спокойную высококонтрастную палитру для тёмного редактора.
    pub fn dark() -> Self {
        Self {
            plain: rgb(0xd4d8e0).into(),
            command: rgb(0x7aa2f7).into(),
            flag: rgb(0xc099ff).into(),
            url: rgb(0x73daca).into(),
            string: rgb(0x9ece6a).into(),
            number: rgb(0xff9e64).into(),
            variable_fg: rgb(0x5eead4).into(),
            variable_bg: hsla(171.0 / 360.0, 0.77, 0.64, 0.14),
            variable_invalid_fg: rgb(0xf87171).into(),
            variable_invalid_bg: hsla(0.0, 0.91, 0.71, 0.14),
            escape: rgb(0x6b7280).into(),
            comment: rgb(0x5f6675).into(),
            json_key: rgb(0x7aa2f7).into(),
            json_bool: rgb(0xc099ff).into(),
            json_null: rgb(0x6b7485).into(),
            xml_tag: rgb(0x7aa2f7).into(),
            xml_attr: rgb(0xc099ff).into(),
        }
    }
}

/// Дополнительные цвета панелей и акцентов поверх темы GPUI Kit.
#[derive(Clone, Copy)]
pub struct SurfaceColors {
    pub app_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub editor_bg: Hsla,
    pub panel_header_bg: Hsla,
    pub elevated_bg: Hsla,
    pub border: Hsla,
    pub active_row: Hsla,
    pub hover_row: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub success: Hsla,
}

impl SurfaceColors {
    /// Возвращает согласованную тёмную палитру поверхностей.
    pub fn dark() -> Self {
        Self {
            app_bg: rgb(0x0f1115).into(),
            sidebar_bg: rgb(0x13161c).into(),
            editor_bg: rgb(0x0c0e12).into(),
            panel_header_bg: rgb(0x151921).into(),
            elevated_bg: rgb(0x181c25).into(),
            border: rgb(0x252a35).into(),
            active_row: rgb(0x1e2532).into(),
            hover_row: rgb(0x191e28).into(),
            text_primary: rgb(0xe6e9ef).into(),
            text_secondary: rgb(0xa3adbf).into(),
            text_muted: rgb(0x6b7485).into(),
            accent: rgb(0x38bdf8).into(),
            accent_soft: hsla(199.0 / 360.0, 0.93, 0.60, 0.14),
            danger: rgb(0xf87171).into(),
            warning: rgb(0xfbbf24).into(),
            success: rgb(0x4ade80).into(),
        }
    }
}

/// Настраивает глобальную тёмную тему GPUI Kit под визуальный стиль CurlForge.
pub fn apply_dark_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let palette = SurfaceColors::dark();
    Theme::update(cx, |theme| {
        theme.mode = ThemeMode::Dark;
        theme.font_size = gpui_kit::px(13.0);
        theme.mono_font_size = gpui_kit::px(13.0);
        theme.radius = gpui_kit::px(6.0);
        theme.radius_lg = gpui_kit::px(8.0);

        let colors = &mut theme.colors;
        colors.background = palette.app_bg;
        colors.foreground = palette.text_primary;
        colors.muted = palette.panel_header_bg;
        colors.muted_foreground = palette.text_muted;
        colors.border = palette.border;
        colors.input = palette.border;
        colors.secondary = palette.elevated_bg;
        colors.secondary_foreground = palette.text_primary;
        colors.secondary_hover = palette.active_row;
        colors.accent = palette.active_row;
        colors.accent_foreground = palette.text_primary;
        colors.popover = palette.elevated_bg;
        colors.popover_foreground = palette.text_primary;
        colors.primary = palette.accent;
        colors.primary_foreground = rgb(0x081018).into();
        colors.primary_hover = rgb(0x7dd3fc).into();
        colors.danger = palette.danger;
        colors.warning = palette.warning;
        colors.success = palette.success;
        colors.selection = hsla(199.0 / 360.0, 0.93, 0.60, 0.24);
        colors.caret = palette.accent;
        colors.sidebar = palette.sidebar_bg;
        colors.sidebar_border = palette.border;
        colors.sidebar_accent = palette.active_row;
        colors.sidebar_accent_foreground = palette.text_primary;
    });
}
