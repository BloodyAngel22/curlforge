//! Дизайн-система CurlForge: единые токены цветов, типографики, размеров и отступов.
//!
//! Палитра основана на спокойной графитовой тёмной теме в стиле Zed / Linear / Bruno
//! с проверкой контраста WCAG AA для основного, второстепенного и служебного текста.

use gpui_kit::{
    App, Hsla,
    component::theme::{Theme, ThemeMode},
    hsla, px, rgb,
};

/// Единые константы размеров, типографики и сетки отступов (в логических пикселях).
pub struct Metrics;

#[allow(dead_code)]
impl Metrics {
    // Типографика
    pub const FONT_BODY: f32 = 14.0;
    pub const FONT_SECONDARY: f32 = 13.0;
    pub const FONT_CAPTION: f32 = 12.0;
    pub const FONT_EDITOR: f32 = 14.0;
    pub const EDITOR_LINE_HEIGHT: f32 = 21.0;

    // Иконки
    pub const ICON_SM: f32 = 16.0;
    pub const ICON_MD: f32 = 18.0;
    pub const ICON_LG: f32 = 20.0;

    // Интерактивные области (минимум 24×24, основные кнопки 32–36 px)
    pub const ICON_BTN: f32 = 32.0;
    pub const CONTROL_H: f32 = 32.0;
    pub const PRIMARY_BTN_H: f32 = 36.0;
    pub const INPUT_H: f32 = 36.0;

    // Строки списков и панели
    pub const TREE_ROW_H: f32 = 32.0;
    pub const RESPONSE_TREE_ROW_H: f32 = 30.0;
    pub const HISTORY_ROW_H: f32 = 40.0;
    pub const DIFF_ROW_H: f32 = 26.0;
    pub const JSON_DIFF_ROW_H: f32 = 32.0;
    pub const TOP_BAR_H: f32 = 48.0;
    pub const PANEL_HEADER_H: f32 = 44.0;
    pub const EDITOR_HEADER_H: f32 = 48.0;
    pub const FILTER_BAR_H: f32 = 40.0;
    pub const STATUS_BAR_H: f32 = 28.0;

    // Сетка отступов
    pub const SPACE_1: f32 = 4.0;
    pub const SPACE_2: f32 = 8.0;
    pub const SPACE_3: f32 = 12.0;
    pub const SPACE_4: f32 = 16.0;
    pub const SPACE_6: f32 = 24.0;
    pub const SPACE_8: f32 = 32.0;

    // Скругления
    pub const RADIUS_SM: f32 = 4.0;
    pub const RADIUS_MD: f32 = 6.0;
    pub const RADIUS_LG: f32 = 8.0;
    pub const RADIUS_DIALOG: f32 = 10.0;
}

/// Цвета синтаксической подсветки cURL, JSON, XML и переменных шаблона.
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
    /// Возвращает высококонтрастную палитру синтаксиса для фона редактора `#111318`.
    pub fn dark() -> Self {
        Self {
            plain: rgb(0xe5e7eb).into(),
            command: rgb(0x7fb4ff).into(),
            flag: rgb(0xc4a1ff).into(),
            url: rgb(0x6fd9ca).into(),
            string: rgb(0xa3dc8b).into(),
            number: rgb(0xffad70).into(),
            variable_fg: rgb(0x67e8f9).into(),
            variable_bg: hsla(189.0 / 360.0, 0.85, 0.65, 0.16),
            variable_invalid_fg: rgb(0xf88b8b).into(),
            variable_invalid_bg: hsla(0.0, 0.86, 0.72, 0.18),
            escape: rgb(0x8891a0).into(),
            comment: rgb(0x7c8594).into(),
            json_key: rgb(0x7fb4ff).into(),
            json_bool: rgb(0xc4a1ff).into(),
            json_null: rgb(0x949eae).into(),
            xml_tag: rgb(0x7fb4ff).into(),
            xml_attr: rgb(0xc4a1ff).into(),
        }
    }
}

/// Семантические токены поверхностей, границ, текста и статусов тёмной темы.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct SurfaceColors {
    pub app_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub editor_bg: Hsla,
    pub panel_header_bg: Hsla,
    pub elevated_bg: Hsla,
    pub border: Hsla,
    pub separator: Hsla,
    pub active_row: Hsla,
    pub hover_row: Hsla,
    pub pressed_row: Hsla,
    pub focus_ring: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub danger_bg: Hsla,
    pub danger_border: Hsla,
    pub warning: Hsla,
    pub warning_bg: Hsla,
    pub warning_border: Hsla,
    pub success: Hsla,
    pub success_bg: Hsla,
    pub success_border: Hsla,
    pub diff_added_bg: Hsla,
    pub diff_removed_bg: Hsla,
}

impl SurfaceColors {
    /// Возвращает согласованную нейтральную графитовую тёмную палитру.
    ///
    /// Контраст текста на `#17191E`:
    /// - `text_primary` (`#E5E7EB`) > 13:1
    /// - `text_secondary` (`#A6ADB9`) > 7.5:1
    /// - `text_muted` (`#8891A0`) > 5.2:1 (проходит WCAG AA 4.5:1)
    pub fn dark() -> Self {
        Self {
            app_bg: rgb(0x17191e).into(),
            sidebar_bg: rgb(0x15181e).into(),
            editor_bg: rgb(0x111318).into(),
            panel_header_bg: rgb(0x1b1e26).into(),
            elevated_bg: rgb(0x22262e).into(),
            border: rgb(0x343840).into(),
            separator: rgb(0x272b34).into(),
            active_row: rgb(0x252d3c).into(),
            hover_row: rgb(0x20252f).into(),
            pressed_row: rgb(0x2b3446).into(),
            focus_ring: rgb(0x5b9bf0).into(),
            text_primary: rgb(0xe5e7eb).into(),
            text_secondary: rgb(0xa6adb9).into(),
            text_muted: rgb(0x8891a0).into(),
            text_disabled: rgb(0x5f6775).into(),
            accent: rgb(0x3478d4).into(),
            accent_text: rgb(0x6fa8f5).into(),
            accent_hover: rgb(0x4588e2).into(),
            accent_soft: hsla(214.0 / 360.0, 0.72, 0.56, 0.16),
            danger: rgb(0xf27b7b).into(),
            danger_bg: rgb(0x2d171a).into(),
            danger_border: rgb(0x632d34).into(),
            warning: rgb(0xf5c451).into(),
            warning_bg: rgb(0x292112).into(),
            warning_border: rgb(0x5a451c).into(),
            success: rgb(0x79d6a0).into(),
            success_bg: rgb(0x14261d).into(),
            success_border: rgb(0x294d3a).into(),
            // Нейтральные оттенки для diff: добавление и удаление дополнительно маркируются символами `+` / `-`.
            diff_added_bg: hsla(214.0 / 360.0, 0.68, 0.54, 0.16),
            diff_removed_bg: hsla(0.0, 0.64, 0.56, 0.16),
        }
    }
}

/// Настраивает глобальную тёмную тему GPUI Kit под дизайн-систему CurlForge.
pub fn apply_dark_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let palette = SurfaceColors::dark();
    Theme::update(cx, |theme| {
        theme.mode = ThemeMode::Dark;
        theme.font_size = px(Metrics::FONT_BODY);
        theme.mono_font_size = px(Metrics::FONT_EDITOR);
        theme.radius = px(Metrics::RADIUS_MD);
        theme.radius_lg = px(Metrics::RADIUS_LG);

        let colors = &mut theme.colors;
        colors.background = palette.app_bg;
        colors.foreground = palette.text_primary;
        colors.muted = palette.panel_header_bg;
        colors.muted_foreground = palette.text_muted;
        colors.border = palette.border;
        colors.input = palette.border;
        colors.ring = palette.focus_ring;

        colors.secondary = palette.elevated_bg;
        colors.secondary_foreground = palette.text_primary;
        colors.secondary_hover = palette.active_row;
        colors.accent = palette.active_row;
        colors.accent_foreground = palette.text_primary;
        colors.popover = palette.elevated_bg;
        colors.popover_foreground = palette.text_primary;

        colors.primary = palette.accent;
        colors.primary_foreground = rgb(0xffffff).into();
        colors.primary_hover = palette.accent_hover;
        colors.primary_active = rgb(0x2b68ba).into();

        colors.button_primary = palette.accent;
        colors.button_primary_foreground = rgb(0xffffff).into();
        colors.button_primary_hover = palette.accent_hover;
        colors.button_primary_active = rgb(0x2b68ba).into();

        colors.button_secondary = palette.elevated_bg;
        colors.button_secondary_foreground = palette.text_primary;
        colors.button_secondary_hover = palette.hover_row;
        colors.button_secondary_active = palette.pressed_row;

        colors.list = palette.sidebar_bg;
        colors.list_hover = palette.hover_row;
        colors.list_active = palette.active_row;
        colors.list_active_border = palette.accent;
        colors.list_head = palette.panel_header_bg;

        colors.danger = palette.danger;
        colors.danger_foreground = rgb(0x1b0b0c).into();
        colors.warning = palette.warning;
        colors.success = palette.success;
        colors.selection = hsla(214.0 / 360.0, 0.72, 0.56, 0.28);
        colors.caret = palette.accent_text;

        colors.sidebar = palette.sidebar_bg;
        colors.sidebar_border = palette.border;
        colors.sidebar_accent = palette.active_row;
        colors.sidebar_accent_foreground = palette.text_primary;
    });
}
