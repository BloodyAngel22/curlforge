//! Дизайн-система CurlForge: единые токены цветов, типографики, плотности,
//! размеров, скруглений, синтаксической подсветки и применения активной темы GPUI Kit.

use std::cell::Cell;
use std::sync::Arc;

use gpui_kit::{
    App, Hsla,
    component::{
        highlighter::HighlightTheme,
        theme::{Theme, ThemeMode},
    },
    hsla, px, rgb,
};

use crate::model::{AppearanceMode, AppearanceSettings, InterfaceDensity, clamp_editor_font_size};

pub use super::themes::{ThemeSpec, resolve_active_theme, themes_for_appearance};

thread_local! {
    /// Текущая палитра подсветки синтаксиса для live-обновления редакторов без их пересоздания.
    static ACTIVE_SYNTAX: Cell<SyntaxPalette> = Cell::new(super::themes::graphite_dark().syntax);
}

/// Возвращает актуальную палитру подсветки синтаксиса для активной темы.
pub fn active_syntax_palette() -> SyntaxPalette {
    ACTIVE_SYNTAX.with(Cell::get)
}

/// Обновляет глобальную палитру синтаксиса (вызывается из `apply_theme`).
fn set_active_syntax_palette(palette: SyntaxPalette) {
    ACTIVE_SYNTAX.with(|cell| cell.set(palette));
}

/// Возвращает полностью прозрачный цвет (для рамок/фонов в неактивном состоянии).
pub fn transparent() -> Hsla {
    hsla(0.0, 0.0, 0.0, 0.0)
}

/// Единые базовые константы отступов, скруглений и иконок (сетка 4 px).
pub struct Metrics;

#[allow(dead_code)]
impl Metrics {
    // Типографика (значения по умолчанию для Comfortable)
    pub const FONT_BODY: f32 = 14.0;
    pub const FONT_SECONDARY: f32 = 13.0;
    pub const FONT_CAPTION: f32 = 12.0;
    pub const FONT_TITLE: f32 = 16.0;
    pub const FONT_DIALOG_TITLE: f32 = 15.0;
    pub const FONT_EDITOR: f32 = 14.0;
    pub const EDITOR_LINE_HEIGHT: f32 = 21.0;

    // Иконки
    pub const ICON_SM: f32 = 16.0;
    pub const ICON_MD: f32 = 18.0;
    pub const ICON_LG: f32 = 20.0;

    // Интерактивные области (минимум >= 28 px даже в Compact, >= WCAG 2.2 SC 2.5.8 24×24 px)
    pub const ICON_BTN: f32 = 32.0;
    pub const CONTROL_H: f32 = 32.0;
    pub const PRIMARY_BTN_H: f32 = 36.0;
    pub const INPUT_H: f32 = 36.0;

    // Строки списков и панели (Comfortable)
    pub const TREE_ROW_H: f32 = 32.0;
    pub const RESPONSE_TREE_ROW_H: f32 = 30.0;
    pub const HISTORY_ROW_H: f32 = 40.0;
    pub const DIFF_ROW_H: f32 = 26.0;
    pub const JSON_DIFF_ROW_H: f32 = 32.0;
    pub const TOP_BAR_H: f32 = 46.0;
    pub const PANEL_HEADER_H: f32 = 44.0;
    pub const EDITOR_HEADER_H: f32 = 46.0;
    pub const FILTER_BAR_H: f32 = 40.0;
    pub const STATUS_BAR_H: f32 = 28.0;

    // Сетка отступов (4 / 8 / 12 / 16 / 24 / 32)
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

/// Метрики компонентов, масштабируемые выбранной плотностью интерфейса (`InterfaceDensity`).
///
/// Размер шрифта редактора хранится отдельно и не зависит от этих метрик.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DensityMetrics {
    pub btn_h: f32,
    pub primary_btn_h: f32,
    pub input_h: f32,
    pub icon_btn: f32,
    pub tab_h: f32,
    pub tree_row_h: f32,
    pub response_tree_row_h: f32,
    pub history_row_h: f32,
    pub diff_row_h: f32,
    pub json_diff_row_h: f32,
    pub top_bar_h: f32,
    pub panel_header_h: f32,
    pub editor_header_h: f32,
    pub filter_bar_h: f32,
    pub status_bar_h: f32,
    pub font_body: f32,
    pub font_secondary: f32,
    pub font_caption: f32,
    pub pad_sm: f32,
    pub pad_md: f32,
    pub pad_lg: f32,
    pub gap_sm: f32,
    pub gap_md: f32,
}

impl DensityMetrics {
    /// Возвращает набор размеров для указанного режима плотности.
    pub fn for_density(density: InterfaceDensity) -> Self {
        match density {
            InterfaceDensity::Compact => Self {
                btn_h: 28.0,
                primary_btn_h: 30.0,
                input_h: 30.0,
                icon_btn: 28.0,
                tab_h: 26.0,
                tree_row_h: 26.0,
                response_tree_row_h: 25.0,
                history_row_h: 36.0,
                diff_row_h: 23.0,
                json_diff_row_h: 28.0,
                top_bar_h: 40.0,
                panel_header_h: 36.0,
                editor_header_h: 40.0,
                filter_bar_h: 36.0,
                status_bar_h: 26.0,
                font_body: 13.0,
                font_secondary: 12.0,
                font_caption: 11.5,
                pad_sm: 6.0,
                pad_md: 8.0,
                pad_lg: 12.0,
                gap_sm: 4.0,
                gap_md: 6.0,
            },
            InterfaceDensity::Comfortable => Self {
                btn_h: 32.0,
                primary_btn_h: 36.0,
                input_h: 36.0,
                icon_btn: 32.0,
                tab_h: 30.0,
                tree_row_h: 32.0,
                response_tree_row_h: 30.0,
                history_row_h: 40.0,
                diff_row_h: 26.0,
                json_diff_row_h: 32.0,
                top_bar_h: 46.0,
                panel_header_h: 44.0,
                editor_header_h: 46.0,
                filter_bar_h: 40.0,
                status_bar_h: 28.0,
                font_body: 14.0,
                font_secondary: 13.0,
                font_caption: 12.0,
                pad_sm: 8.0,
                pad_md: 12.0,
                pad_lg: 16.0,
                gap_sm: 4.0,
                gap_md: 8.0,
            },
            InterfaceDensity::Spacious => Self {
                btn_h: 38.0,
                primary_btn_h: 40.0,
                input_h: 42.0,
                icon_btn: 36.0,
                tab_h: 34.0,
                tree_row_h: 38.0,
                response_tree_row_h: 34.0,
                history_row_h: 46.0,
                diff_row_h: 30.0,
                json_diff_row_h: 36.0,
                top_bar_h: 52.0,
                panel_header_h: 48.0,
                editor_header_h: 52.0,
                filter_bar_h: 46.0,
                status_bar_h: 32.0,
                font_body: 15.0,
                font_secondary: 14.0,
                font_caption: 12.5,
                pad_sm: 12.0,
                pad_md: 16.0,
                pad_lg: 24.0,
                gap_sm: 6.0,
                gap_md: 10.0,
            },
        }
    }
}

/// Цвета синтаксической подсветки cURL, JSON, XML, HTTP-заголовков и переменных шаблона.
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
    pub header_name: Hsla,
}

impl SyntaxPalette {
    /// Возвращает стандартную палитру синтаксиса темы по умолчанию (`Graphite Dark`).
    #[allow(dead_code)]
    pub fn dark() -> Self {
        super::themes::graphite_dark().syntax
    }
}

/// Семантические токены поверхностей, границ, текста, состояний, редактора и Diff.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct SurfaceColors {
    // Поверхности
    pub app_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub editor_bg: Hsla,
    pub panel_header_bg: Hsla,
    pub elevated_bg: Hsla,
    pub input_bg: Hsla,
    pub backdrop: Hsla,
    // Границы и разделители
    pub border: Hsla,
    pub separator: Hsla,
    pub border_strong: Hsla,
    // Интерактивные состояния
    pub active_row: Hsla,
    pub hover_row: Hsla,
    pub pressed_row: Hsla,
    pub focus_ring: Hsla,
    // Текст
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,
    // Акцент и кнопки
    pub accent: Hsla,
    pub accent_fg: Hsla,
    pub accent_text: Hsla,
    pub accent_hover: Hsla,
    pub accent_active: Hsla,
    pub accent_soft: Hsla,
    // Семантические состояния
    pub danger: Hsla,
    pub danger_fg: Hsla,
    pub danger_bg: Hsla,
    pub danger_border: Hsla,
    pub warning: Hsla,
    pub warning_bg: Hsla,
    pub warning_border: Hsla,
    pub success: Hsla,
    pub success_bg: Hsla,
    pub success_border: Hsla,
    // Редактор
    pub editor_active_line: Hsla,
    pub editor_line_number: Hsla,
    pub editor_active_line_number: Hsla,
    pub editor_selection: Hsla,
    pub editor_caret: Hsla,
    pub editor_invisible: Hsla,
    // Diff
    pub diff_added_bg: Hsla,
    pub diff_removed_bg: Hsla,
}

impl SurfaceColors {
    /// Возвращает палитру темы по умолчанию (`Graphite Dark`).
    #[allow(dead_code)]
    pub fn dark() -> Self {
        super::themes::graphite_dark().colors
    }
}

/// Удобный хелпер преобразования 24-битного HEX в `Hsla`.
pub(super) fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Удобный хелпер создания полупрозрачного оттенка от базового HEX-цвета.
pub(super) fn hex_alpha(value: u32, alpha: f32) -> Hsla {
    let c: Hsla = rgb(value).into();
    hsla(c.h, c.s, c.l, alpha)
}

/// Вычисляет относительную яркость цвета по спецификации WCAG 2.2 (sRGB -> Linear).
#[cfg(test)]
pub fn relative_luminance(color: Hsla) -> f32 {
    let rgba = color.to_rgb();
    fn channel(v: f32) -> f32 {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(rgba.r) + 0.7152 * channel(rgba.g) + 0.0722 * channel(rgba.b)
}

/// Вычисляет коэффициент контрастности WCAG 2.2 между двумя непрозрачными цветами.
#[cfg(test)]
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (light, dark) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (light + 0.05) / (dark + 0.05)
}

/// Применяет выбранную тему, плотность и размер шрифта редактора ко всему приложению
/// без пересоздания окон, редакторов и потери состояния.
pub fn apply_theme(
    spec: &ThemeSpec,
    density: InterfaceDensity,
    editor_font_size: f32,
    cx: &mut App,
) {
    let target_mode = if spec.is_dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let font_size = clamp_editor_font_size(editor_font_size);
    let dm = DensityMetrics::for_density(density);
    let palette = spec.colors;
    let syntax = spec.syntax;

    set_active_syntax_palette(syntax);

    // Переключаем базовый ThemeMode только при фактической смене Light ↔ Dark,
    // чтобы не вызывать лишний поиск системных шрифтов на каждом переключении темы.
    let needs_mode_change = !cx.has_global::<Theme>() || Theme::global(cx).mode != target_mode;
    if needs_mode_change {
        Theme::change(target_mode, None, cx);
    }

    Theme::update(cx, |theme| {
        theme.font_size = px(dm.font_body);
        theme.mono_font_size = px(font_size);
        theme.radius = px(Metrics::RADIUS_MD);
        theme.radius_lg = px(Metrics::RADIUS_LG);

        // Обновляем цвета редактора и подсветки синтаксиса GPUI Component.
        let mut ht = if spec.is_dark {
            (*HighlightTheme::default_dark()).clone()
        } else {
            (*HighlightTheme::default_light()).clone()
        };
        ht.name = spec.name.to_string();
        ht.appearance = target_mode;
        ht.style.editor_background = Some(palette.editor_bg);
        ht.style.editor_foreground = Some(palette.text_primary);
        ht.style.editor_active_line = Some(palette.editor_active_line);
        ht.style.editor_gutter_background = Some(palette.editor_bg);
        ht.style.editor_line_number = Some(palette.editor_line_number);
        ht.style.editor_active_line_number = Some(palette.editor_active_line_number);
        ht.style.editor_invisible = Some(palette.editor_invisible);
        theme.highlight_theme = Arc::new(ht);

        let colors = &mut theme.colors;
        colors.background = palette.app_bg;
        colors.foreground = palette.text_primary;
        colors.muted = palette.panel_header_bg;
        colors.muted_foreground = palette.text_muted;
        colors.border = palette.border;
        // В gpui-component `colors.input` задаёт цвет рамки полей ввода.
        colors.input = palette.border;
        colors.ring = palette.focus_ring;

        colors.secondary = palette.elevated_bg;
        colors.secondary_foreground = palette.text_primary;
        colors.secondary_hover = palette.hover_row;
        colors.secondary_active = palette.pressed_row;

        colors.accent = palette.active_row;
        colors.accent_foreground = palette.text_primary;
        colors.popover = palette.elevated_bg;
        colors.popover_foreground = palette.text_primary;

        colors.primary = palette.accent;
        colors.primary_foreground = palette.accent_fg;
        colors.primary_hover = palette.accent_hover;
        colors.primary_active = palette.accent_active;

        colors.button_primary = palette.accent;
        colors.button_primary_foreground = palette.accent_fg;
        colors.button_primary_hover = palette.accent_hover;
        colors.button_primary_active = palette.accent_active;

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
        colors.danger_foreground = palette.danger_fg;
        colors.warning = palette.warning;
        colors.success = palette.success;
        colors.selection = palette.editor_selection;
        colors.caret = palette.editor_caret;

        colors.sidebar = palette.sidebar_bg;
        colors.sidebar_border = palette.border;
        colors.sidebar_accent = palette.active_row;
        colors.sidebar_accent_foreground = palette.text_primary;
    });
}

/// Определяет, должен ли режим `AppearanceMode` сейчас отображаться как тёмный.
pub fn is_effective_dark(mode: AppearanceMode, system_is_dark: bool) -> bool {
    match mode {
        AppearanceMode::System => system_is_dark,
        AppearanceMode::Light => false,
        AppearanceMode::Dark => true,
    }
}

/// Удобный вызов применения полных настроек внешнего вида с учётом системной темы.
pub fn apply_appearance(settings: &AppearanceSettings, system_is_dark: bool, cx: &mut App) {
    let spec = resolve_active_theme(settings, system_is_dark);
    apply_theme(spec, settings.density, settings.editor_font_size, cx);
}
