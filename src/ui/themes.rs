//! Реестр встроенных цветовых тем CurlForge (7 тёмных + 6 светлых = 13 тем).
//!
//! Каждая палитра адаптирована из официального источника проекта-автора (MIT / MIT-X11)
//! с сохранением узнаваемого характера и проверкой контрастности WCAG 2.2 AA
//! для основного, второстепенного, приглушённого и синтаксического текста.
//! Подробные источники, лицензии и корректировки описаны в `docs/themes.md`.

use crate::model::{AppearanceSettings, DEFAULT_DARK_THEME_ID, DEFAULT_LIGHT_THEME_ID};

use super::theme::{SurfaceColors, SyntaxPalette, hex, hex_alpha, is_effective_dark};

/// Описание встроенной цветовой темы с метаданными атрибуции.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct ThemeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,
    pub character: &'static str,
    pub author: &'static str,
    pub license: &'static str,
    pub source_url: &'static str,
    pub colors: SurfaceColors,
    pub syntax: SyntaxPalette,
}

impl ThemeSpec {
    /// Короткий набор характерных цветов для мини-палитры предпросмотра.
    pub fn preview_swatches(&self) -> [gpui_kit::Hsla; 5] {
        [
            self.colors.editor_bg,
            self.colors.sidebar_bg,
            self.colors.accent,
            self.syntax.string,
            self.syntax.variable_fg,
        ]
    }
}

/// Все встроенные темы CurlForge (минимум 6 тёмных + 6 светлых + Graphite Dark).
pub fn all_themes() -> [ThemeSpec; 13] {
    [
        // Тёмные (7)
        graphite_dark(),
        one_dark(),
        catppuccin_mocha(),
        tokyo_night(),
        nord(),
        gruvbox_dark(),
        github_dark(),
        // Светлые (6)
        github_light(),
        catppuccin_latte(),
        solarized_light(),
        rose_pine_dawn(),
        gruvbox_light(),
        light_owl(),
    ]
}

/// Статический список идентификаторов и названий встроенных тем для быстрого доступа и тестов.
#[cfg(test)]
pub const THEMES: &[(&str, &str, bool)] = &[
    ("graphite-dark", "Graphite Dark", true),
    ("one-dark", "One Dark", true),
    ("catppuccin-mocha", "Catppuccin Mocha", true),
    ("tokyo-night", "Tokyo Night", true),
    ("nord", "Nord", true),
    ("gruvbox-dark", "Gruvbox Dark", true),
    ("github-dark", "GitHub Dark", true),
    ("github-light", "GitHub Light", false),
    ("catppuccin-latte", "Catppuccin Latte", false),
    ("solarized-light", "Solarized Light", false),
    ("rose-pine-dawn", "Rosé Pine Dawn", false),
    ("gruvbox-light", "Gruvbox Light", false),
    ("light-owl", "Light Owl", false),
];

/// Возвращает список тем заданной полярности (`is_dark == true` для тёмных).
pub fn themes_for_appearance(is_dark: bool) -> Vec<ThemeSpec> {
    all_themes()
        .into_iter()
        .filter(|t| t.is_dark == is_dark)
        .collect()
}

/// Ищет тему по идентификатору, безопасно возвращая тему по умолчанию при неизвестном id.
#[cfg(test)]
pub fn find_theme(id: &str) -> ThemeSpec {
    all_themes()
        .into_iter()
        .find(|t| t.id == id)
        .unwrap_or_else(graphite_dark)
}

/// Разрешает активную тему из настроек и текущего режима системы.
///
/// При неизвестном идентификаторе или несоответствии полярности (например, тёмная тема
/// в слоте светлой) безопасно возвращает тему по умолчанию нужной полярности.
pub fn resolve_active_theme(
    settings: &AppearanceSettings,
    system_is_dark: bool,
) -> &'static ThemeSpec {
    let want_dark = is_effective_dark(settings.mode, system_is_dark);
    let wanted_id = if want_dark {
        settings.dark_theme_id.as_str()
    } else {
        settings.light_theme_id.as_str()
    };
    let catalog = cached_themes();
    catalog
        .iter()
        .find(|t| t.id == wanted_id && t.is_dark == want_dark)
        .or_else(|| {
            let fallback_id = if want_dark {
                DEFAULT_DARK_THEME_ID
            } else {
                DEFAULT_LIGHT_THEME_ID
            };
            catalog.iter().find(|t| t.id == fallback_id)
        })
        .expect("default built-in theme must exist")
}

/// Однократно инициализируемый статический каталог (исключает повторное построение на каждом кадре).
fn cached_themes() -> &'static [ThemeSpec; 13] {
    use std::sync::OnceLock;
    static CACHE: OnceLock<[ThemeSpec; 13]> = OnceLock::new();
    CACHE.get_or_init(all_themes)
}

// =============================================================================
// Тёмные темы (7)
// =============================================================================

/// 1. Graphite Dark — исходная тема CurlForge (сохранена по умолчанию).
pub fn graphite_dark() -> ThemeSpec {
    ThemeSpec {
        id: "graphite-dark",
        name: "Graphite Dark",
        is_dark: true,
        character: "Neutral",
        author: "CurlForge",
        license: "MIT",
        source_url: "Built-in default",
        colors: SurfaceColors {
            app_bg: hex(0x17191e),
            sidebar_bg: hex(0x15181e),
            editor_bg: hex(0x111318),
            panel_header_bg: hex(0x1b1e26),
            elevated_bg: hex(0x22262e),
            input_bg: hex(0x13161c),
            backdrop: hex_alpha(0x000000, 0.58),
            border: hex(0x606979),
            separator: hex(0x272b34),
            border_strong: hex(0x788295),
            active_row: hex(0x252d3c),
            hover_row: hex(0x20252f),
            pressed_row: hex(0x2b3446),
            focus_ring: hex(0x5b9bf0),
            text_primary: hex(0xe5e7eb),
            text_secondary: hex(0xb0b7c3),
            text_muted: hex(0x8e97a6),
            text_disabled: hex(0x636b78),
            accent: hex(0x2a69c2),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x78b0fa),
            accent_hover: hex(0x3676d1),
            accent_active: hex(0x2258a6),
            accent_soft: hex_alpha(0x3478d4, 0.18),
            danger: hex(0xf48484),
            danger_fg: hex(0x1a090a),
            danger_bg: hex(0x2d171a),
            danger_border: hex(0x6b323a),
            warning: hex(0xf5c451),
            warning_bg: hex(0x292112),
            warning_border: hex(0x614a1e),
            success: hex(0x79d6a0),
            success_bg: hex(0x14261d),
            success_border: hex(0x2b523d),
            editor_active_line: hex(0x191d26),
            editor_line_number: hex(0x727b8c),
            editor_active_line_number: hex(0xc5ccd8),
            editor_selection: hex_alpha(0x3b82f6, 0.30),
            editor_caret: hex(0x78b0fa),
            editor_invisible: hex(0x3e4552),
            diff_added_bg: hex_alpha(0x3478d4, 0.18),
            diff_removed_bg: hex_alpha(0xe05252, 0.18),
        },
        syntax: SyntaxPalette {
            plain: hex(0xe5e7eb),
            command: hex(0x7fb4ff),
            flag: hex(0xc4a1ff),
            url: hex(0x6fd9ca),
            string: hex(0xa3dc8b),
            number: hex(0xffad70),
            variable_fg: hex(0x67e8f9),
            variable_bg: hex_alpha(0x67e8f9, 0.15),
            variable_invalid_fg: hex(0xf88b8b),
            variable_invalid_bg: hex_alpha(0xf88b8b, 0.18),
            escape: hex(0x959fae),
            comment: hex(0x8891a0),
            json_key: hex(0x7fb4ff),
            json_bool: hex(0xc4a1ff),
            json_null: hex(0x9ea7b5),
            xml_tag: hex(0x7fb4ff),
            xml_attr: hex(0xc4a1ff),
            header_name: hex(0x7fb4ff),
        },
    }
}

/// 2. One Dark — классическая сбалансированная тёмная тема Atom.
pub fn one_dark() -> ThemeSpec {
    ThemeSpec {
        id: "one-dark",
        name: "One Dark",
        is_dark: true,
        character: "Balanced",
        author: "Atom / GitHub Inc.",
        license: "MIT",
        source_url: "https://github.com/atom/one-dark-syntax",
        colors: SurfaceColors {
            app_bg: hex(0x282c34),
            sidebar_bg: hex(0x21252b),
            editor_bg: hex(0x23272e),
            panel_header_bg: hex(0x21252b),
            elevated_bg: hex(0x2c313c),
            input_bg: hex(0x1d1f23),
            backdrop: hex_alpha(0x000000, 0.56),
            border: hex(0x6d7585),
            separator: hex(0x333842),
            border_strong: hex(0x88909f),
            active_row: hex(0x323842),
            hover_row: hex(0x2c313a),
            pressed_row: hex(0x3a404c),
            focus_ring: hex(0x61afef),
            text_primary: hex(0xd4dae3),
            text_secondary: hex(0xabb2bf),
            text_muted: hex(0x9097a5),
            text_disabled: hex(0x6b727f),
            accent: hex(0x366fba),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x6eb8f5),
            accent_hover: hex(0x417cc9),
            accent_active: hex(0x2c5fa3),
            accent_soft: hex_alpha(0x61afef, 0.16),
            danger: hex(0xe87b83),
            danger_fg: hex(0x1e0e10),
            danger_bg: hex(0x3a2326),
            danger_border: hex(0x703940),
            warning: hex(0xe5c07b),
            warning_bg: hex(0x352e20),
            warning_border: hex(0x6b5835),
            success: hex(0x98c379),
            success_bg: hex(0x233022),
            success_border: hex(0x425e3c),
            editor_active_line: hex(0x2c323c),
            editor_line_number: hex(0x767d8a),
            editor_active_line_number: hex(0xd4dae3),
            editor_selection: hex(0x3e4451),
            editor_caret: hex(0x61afef),
            editor_invisible: hex(0x444b57),
            diff_added_bg: hex_alpha(0x98c379, 0.15),
            diff_removed_bg: hex_alpha(0xe06c75, 0.17),
        },
        syntax: SyntaxPalette {
            plain: hex(0xd4dae3),
            command: hex(0x6eb8f5),
            flag: hex(0xd08de5),
            url: hex(0x62c2ce),
            string: hex(0x98c379),
            number: hex(0xdaa470),
            variable_fg: hex(0x62c2ce),
            variable_bg: hex_alpha(0x56b6c2, 0.16),
            variable_invalid_fg: hex(0xe87b83),
            variable_invalid_bg: hex_alpha(0xe06c75, 0.18),
            escape: hex(0x959dab),
            comment: hex(0x88909f),
            json_key: hex(0x6eb8f5),
            json_bool: hex(0xd08de5),
            json_null: hex(0xa2aab7),
            xml_tag: hex(0xe87b83),
            xml_attr: hex(0xe5c07b),
            header_name: hex(0x6eb8f5),
        },
    }
}

/// 3. Catppuccin Mocha — мягкая пастельная тёмная тема.
pub fn catppuccin_mocha() -> ThemeSpec {
    ThemeSpec {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        is_dark: true,
        character: "Pastel",
        author: "Catppuccin",
        license: "MIT",
        source_url: "https://github.com/catppuccin/palette",
        colors: SurfaceColors {
            app_bg: hex(0x1e1e2e),
            sidebar_bg: hex(0x181825),
            editor_bg: hex(0x181825),
            panel_header_bg: hex(0x181825),
            elevated_bg: hex(0x262638),
            input_bg: hex(0x14141f),
            backdrop: hex_alpha(0x11111b, 0.62),
            border: hex(0x656980),
            separator: hex(0x313244),
            border_strong: hex(0x7f849c),
            active_row: hex(0x313244),
            hover_row: hex(0x28293a),
            pressed_row: hex(0x3b3d52),
            focus_ring: hex(0x89b4fa),
            text_primary: hex(0xcdd6f4),
            text_secondary: hex(0xbac2de),
            text_muted: hex(0x9399b2),
            text_disabled: hex(0x6c7086),
            accent: hex(0x7b4ec9),
            accent_fg: hex(0xffffff),
            accent_text: hex(0xcba6f7),
            accent_hover: hex(0x8a5fd4),
            accent_active: hex(0x693eb5),
            accent_soft: hex_alpha(0xcba6f7, 0.16),
            danger: hex(0xf38ba8),
            danger_fg: hex(0x1b0b12),
            danger_bg: hex(0x351e2a),
            danger_border: hex(0x6e3a50),
            warning: hex(0xf9e2af),
            warning_bg: hex(0x302b20),
            warning_border: hex(0x665838),
            success: hex(0xa6e3a1),
            success_bg: hex(0x1e2e24),
            success_border: hex(0x3d6149),
            editor_active_line: hex(0x232334),
            editor_line_number: hex(0x7f849c),
            editor_active_line_number: hex(0xcdd6f4),
            editor_selection: hex_alpha(0x89b4fa, 0.28),
            editor_caret: hex(0xf5e0dc),
            editor_invisible: hex(0x45475a),
            diff_added_bg: hex_alpha(0xa6e3a1, 0.14),
            diff_removed_bg: hex_alpha(0xf38ba8, 0.16),
        },
        syntax: SyntaxPalette {
            plain: hex(0xcdd6f4),
            command: hex(0x89b4fa),
            flag: hex(0xcba6f7),
            url: hex(0x94e2d5),
            string: hex(0xa6e3a1),
            number: hex(0xfab387),
            variable_fg: hex(0x89dceb),
            variable_bg: hex_alpha(0x89dceb, 0.14),
            variable_invalid_fg: hex(0xf38ba8),
            variable_invalid_bg: hex_alpha(0xf38ba8, 0.18),
            escape: hex(0xa6adc8),
            comment: hex(0x8e95ae),
            json_key: hex(0x89b4fa),
            json_bool: hex(0xcba6f7),
            json_null: hex(0xa6adc8),
            xml_tag: hex(0x89b4fa),
            xml_attr: hex(0xf9e2af),
            header_name: hex(0x89b4fa),
        },
    }
}

/// 4. Tokyo Night — холодная сине-индиговая тема для ночной работы.
pub fn tokyo_night() -> ThemeSpec {
    ThemeSpec {
        id: "tokyo-night",
        name: "Tokyo Night",
        is_dark: true,
        character: "Cool Indigo",
        author: "enkia / tokyo-night",
        license: "MIT",
        source_url: "https://github.com/tokyo-night/tokyo-night-vscode-theme",
        colors: SurfaceColors {
            app_bg: hex(0x1a1b26),
            sidebar_bg: hex(0x16161e),
            editor_bg: hex(0x16161e),
            panel_header_bg: hex(0x16161e),
            elevated_bg: hex(0x24283b),
            input_bg: hex(0x13141c),
            backdrop: hex_alpha(0x0c0d14, 0.62),
            border: hex(0x5f688d),
            separator: hex(0x292e42),
            border_strong: hex(0x7983ad),
            active_row: hex(0x292e42),
            hover_row: hex(0x212433),
            pressed_row: hex(0x323850),
            focus_ring: hex(0x7aa2f7),
            text_primary: hex(0xc0caf5),
            text_secondary: hex(0xa9b1d6),
            text_muted: hex(0x858fb5),
            text_disabled: hex(0x5c6487),
            accent: hex(0x3d59a1),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x7aa2f7),
            accent_hover: hex(0x4968b8),
            accent_active: hex(0x314987),
            accent_soft: hex_alpha(0x7aa2f7, 0.16),
            danger: hex(0xf7768e),
            danger_fg: hex(0x1a090d),
            danger_bg: hex(0x341c24),
            danger_border: hex(0x6e3244),
            warning: hex(0xe0af68),
            warning_bg: hex(0x2e2517),
            warning_border: hex(0x634f2b),
            success: hex(0x9ece6a),
            success_bg: hex(0x1e2818),
            success_border: hex(0x3d542d),
            editor_active_line: hex(0x202333),
            editor_line_number: hex(0x6d7599),
            editor_active_line_number: hex(0xc0caf5),
            editor_selection: hex(0x33467c),
            editor_caret: hex(0xc0caf5),
            editor_invisible: hex(0x3b4261),
            diff_added_bg: hex_alpha(0x9ece6a, 0.14),
            diff_removed_bg: hex_alpha(0xf7768e, 0.16),
        },
        syntax: SyntaxPalette {
            plain: hex(0xc0caf5),
            command: hex(0x7aa2f7),
            flag: hex(0xbb9af7),
            url: hex(0x73daca),
            string: hex(0x9ece6a),
            number: hex(0xff9e64),
            variable_fg: hex(0x7dcfff),
            variable_bg: hex_alpha(0x7dcfff, 0.14),
            variable_invalid_fg: hex(0xf7768e),
            variable_invalid_bg: hex_alpha(0xf7768e, 0.18),
            escape: hex(0x9aa5ce),
            comment: hex(0x7c85ab),
            json_key: hex(0x7aa2f7),
            json_bool: hex(0xbb9af7),
            json_null: hex(0x9aa5ce),
            xml_tag: hex(0xf7768e),
            xml_attr: hex(0xe0af68),
            header_name: hex(0x7aa2f7),
        },
    }
}

/// 5. Nord — спокойная арктическая сине-серая палитра.
pub fn nord() -> ThemeSpec {
    ThemeSpec {
        id: "nord",
        name: "Nord",
        is_dark: true,
        character: "Arctic",
        author: "Arctic Ice Studio / Sven Greb",
        license: "MIT",
        source_url: "https://github.com/nordtheme/nord",
        colors: SurfaceColors {
            app_bg: hex(0x2e3440),
            sidebar_bg: hex(0x272c36),
            editor_bg: hex(0x292e39),
            panel_header_bg: hex(0x272c36),
            elevated_bg: hex(0x3b4252),
            input_bg: hex(0x242933),
            backdrop: hex_alpha(0x1b1f27, 0.58),
            border: hex(0x717f9a),
            separator: hex(0x3b4252),
            border_strong: hex(0x8b98b2),
            active_row: hex(0x3b4252),
            hover_row: hex(0x343b49),
            pressed_row: hex(0x434c5e),
            focus_ring: hex(0x88c0d0),
            text_primary: hex(0xeceff4),
            text_secondary: hex(0xd8dee9),
            text_muted: hex(0xa5b1c5),
            text_disabled: hex(0x758096),
            accent: hex(0x4c6e96),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x88c0d0),
            accent_hover: hex(0x5e81ac),
            accent_active: hex(0x3e5c7d),
            accent_soft: hex_alpha(0x88c0d0, 0.16),
            danger: hex(0xe2838c),
            danger_fg: hex(0x1f0d0f),
            danger_bg: hex(0x3d2a30),
            danger_border: hex(0x7a4852),
            warning: hex(0xebcb8b),
            warning_bg: hex(0x3a3428),
            warning_border: hex(0x706342),
            success: hex(0xa3be8c),
            success_bg: hex(0x2b362b),
            success_border: hex(0x4e664b),
            editor_active_line: hex(0x323946),
            editor_line_number: hex(0x8793a8),
            editor_active_line_number: hex(0xeceff4),
            editor_selection: hex(0x434c5e),
            editor_caret: hex(0xd8dee9),
            editor_invisible: hex(0x4c566a),
            diff_added_bg: hex_alpha(0xa3be8c, 0.16),
            diff_removed_bg: hex_alpha(0xbf616a, 0.22),
        },
        syntax: SyntaxPalette {
            plain: hex(0xe5e9f0),
            command: hex(0x88c0d0),
            flag: hex(0xc6a3c0),
            url: hex(0x8fbcbb),
            string: hex(0xa3be8c),
            number: hex(0xdf9f89),
            variable_fg: hex(0x88c0d0),
            variable_bg: hex_alpha(0x88c0d0, 0.16),
            variable_invalid_fg: hex(0xe2838c),
            variable_invalid_bg: hex_alpha(0xbf616a, 0.22),
            escape: hex(0xabb5c7),
            comment: hex(0x95a1b6),
            json_key: hex(0x88c0d0),
            json_bool: hex(0xc6a3c0),
            json_null: hex(0xb3bdce),
            xml_tag: hex(0x97b4d4),
            xml_attr: hex(0x8fbcbb),
            header_name: hex(0x88c0d0),
        },
    }
}

/// 6. Gruvbox Dark — тёплая ретро-контрастная палитра.
pub fn gruvbox_dark() -> ThemeSpec {
    ThemeSpec {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        is_dark: true,
        character: "Warm Retro",
        author: "Pavel Pertsev (morhetz)",
        license: "MIT/X11",
        source_url: "https://github.com/morhetz/gruvbox",
        colors: SurfaceColors {
            app_bg: hex(0x282828),
            sidebar_bg: hex(0x1d2021),
            editor_bg: hex(0x1d2021),
            panel_header_bg: hex(0x1d2021),
            elevated_bg: hex(0x32302f),
            input_bg: hex(0x17191a),
            backdrop: hex_alpha(0x111212, 0.62),
            border: hex(0x7c7166),
            separator: hex(0x3c3836),
            border_strong: hex(0x98897b),
            active_row: hex(0x3c3836),
            hover_row: hex(0x32302f),
            pressed_row: hex(0x4a4440),
            focus_ring: hex(0x83a598),
            text_primary: hex(0xebdbb2),
            text_secondary: hex(0xd5c4a1),
            text_muted: hex(0xa89984),
            text_disabled: hex(0x7c6f64),
            accent: hex(0xb84c0c),
            accent_fg: hex(0xffffff),
            accent_text: hex(0xfe9642),
            accent_hover: hex(0xc95814),
            accent_active: hex(0x9c3f08),
            accent_soft: hex_alpha(0xfe8019, 0.16),
            danger: hex(0xfb6a58),
            danger_fg: hex(0x210806),
            danger_bg: hex(0x3b201e),
            danger_border: hex(0x7a3932),
            warning: hex(0xfabd2f),
            warning_bg: hex(0x352c1b),
            warning_border: hex(0x6e592d),
            success: hex(0xb8bb26),
            success_bg: hex(0x282b1a),
            success_border: hex(0x52572b),
            editor_active_line: hex(0x282828),
            editor_line_number: hex(0x928374),
            editor_active_line_number: hex(0xfabd2f),
            editor_selection: hex(0x504945),
            editor_caret: hex(0xebdbb2),
            editor_invisible: hex(0x504945),
            diff_added_bg: hex_alpha(0xb8bb26, 0.15),
            diff_removed_bg: hex_alpha(0xfb4934, 0.17),
        },
        syntax: SyntaxPalette {
            plain: hex(0xebdbb2),
            command: hex(0x83a598),
            flag: hex(0xd3869b),
            url: hex(0x8ec07c),
            string: hex(0xb8bb26),
            number: hex(0xfe9642),
            variable_fg: hex(0x8ec07c),
            variable_bg: hex_alpha(0x8ec07c, 0.14),
            variable_invalid_fg: hex(0xfb6a58),
            variable_invalid_bg: hex_alpha(0xfb4934, 0.18),
            escape: hex(0xbdae93),
            comment: hex(0x9c8e7f),
            json_key: hex(0x83a598),
            json_bool: hex(0xd3869b),
            json_null: hex(0xbdae93),
            xml_tag: hex(0xfe9642),
            xml_attr: hex(0xfabd2f),
            header_name: hex(0x83a598),
        },
    }
}

/// 7. GitHub Dark — высококонтрастная инженерная тема из Primer.
pub fn github_dark() -> ThemeSpec {
    ThemeSpec {
        id: "github-dark",
        name: "GitHub Dark",
        is_dark: true,
        character: "High Contrast",
        author: "GitHub (Primer)",
        license: "MIT",
        source_url: "https://github.com/primer/github-vscode-theme",
        colors: SurfaceColors {
            app_bg: hex(0x0d1117),
            sidebar_bg: hex(0x010409),
            editor_bg: hex(0x0d1117),
            panel_header_bg: hex(0x161b22),
            elevated_bg: hex(0x1c2128),
            input_bg: hex(0x090c10),
            backdrop: hex_alpha(0x010409, 0.65),
            border: hex(0x59626d),
            separator: hex(0x21262d),
            border_strong: hex(0x77818d),
            active_row: hex(0x1f2630),
            hover_row: hex(0x161b22),
            pressed_row: hex(0x262f3b),
            focus_ring: hex(0x58a6ff),
            text_primary: hex(0xf0f6fc),
            text_secondary: hex(0xc9d1d9),
            text_muted: hex(0x8b949e),
            text_disabled: hex(0x656d76),
            accent: hex(0x1f6feb),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x58a6ff),
            accent_hover: hex(0x2f7df0),
            accent_active: hex(0x195bc4),
            accent_soft: hex_alpha(0x388bfd, 0.18),
            danger: hex(0xff7b72),
            danger_fg: hex(0x1b0706),
            danger_bg: hex(0x2b1214),
            danger_border: hex(0x702a2c),
            warning: hex(0xe3b341),
            warning_bg: hex(0x271e0c),
            warning_border: hex(0x634b19),
            success: hex(0x56d364),
            success_bg: hex(0x102415),
            success_border: hex(0x255730),
            editor_active_line: hex(0x161b22),
            editor_line_number: hex(0x76808a),
            editor_active_line_number: hex(0xf0f6fc),
            editor_selection: hex_alpha(0x388bfd, 0.30),
            editor_caret: hex(0x58a6ff),
            editor_invisible: hex(0x3a414a),
            diff_added_bg: hex_alpha(0x2ea043, 0.18),
            diff_removed_bg: hex_alpha(0xf85149, 0.18),
        },
        syntax: SyntaxPalette {
            plain: hex(0xe6edf3),
            command: hex(0x79c0ff),
            flag: hex(0xd2a8ff),
            url: hex(0x76e3ea),
            string: hex(0xa5d6ff),
            number: hex(0xffa657),
            variable_fg: hex(0x76e3ea),
            variable_bg: hex_alpha(0x76e3ea, 0.14),
            variable_invalid_fg: hex(0xff7b72),
            variable_invalid_bg: hex_alpha(0xff7b72, 0.18),
            escape: hex(0x9ea7b3),
            comment: hex(0x8b949e),
            json_key: hex(0x7ee787),
            json_bool: hex(0x79c0ff),
            json_null: hex(0xa5d6ff),
            xml_tag: hex(0x7ee787),
            xml_attr: hex(0x79c0ff),
            header_name: hex(0x79c0ff),
        },
    }
}

// =============================================================================
// Светлые темы (6)
// =============================================================================

/// 8. GitHub Light — чёткая нейтральная светлая тема из Primer.
pub fn github_light() -> ThemeSpec {
    ThemeSpec {
        id: "github-light",
        name: "GitHub Light",
        is_dark: false,
        character: "Crisp Neutral",
        author: "GitHub (Primer)",
        license: "MIT",
        source_url: "https://github.com/primer/github-vscode-theme",
        colors: SurfaceColors {
            app_bg: hex(0xffffff),
            sidebar_bg: hex(0xf6f8fa),
            editor_bg: hex(0xffffff),
            panel_header_bg: hex(0xf6f8fa),
            elevated_bg: hex(0xffffff),
            input_bg: hex(0xf6f8fa),
            backdrop: hex_alpha(0x1f2328, 0.36),
            border: hex(0x858e98),
            separator: hex(0xd8dee4),
            border_strong: hex(0x656d76),
            active_row: hex(0xddf4ff),
            hover_row: hex(0xeff2f5),
            pressed_row: hex(0xdde3e9),
            focus_ring: hex(0x0969da),
            text_primary: hex(0x1f2328),
            text_secondary: hex(0x424a53),
            text_muted: hex(0x57606a),
            text_disabled: hex(0x8c959f),
            accent: hex(0x0969da),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x0550ae),
            accent_hover: hex(0x085ec2),
            accent_active: hex(0x054da1),
            accent_soft: hex_alpha(0x0969da, 0.12),
            danger: hex(0xcf222e),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xffebe9),
            danger_border: hex(0xe3a2a6),
            warning: hex(0x7d4e00),
            warning_bg: hex(0xfff8c5),
            warning_border: hex(0xd4b14b),
            success: hex(0x1a7f37),
            success_bg: hex(0xdafbe1),
            success_border: hex(0x82c996),
            editor_active_line: hex(0xf6f8fa),
            editor_line_number: hex(0x656d76),
            editor_active_line_number: hex(0x1f2328),
            editor_selection: hex_alpha(0x0969da, 0.18),
            editor_caret: hex(0x0969da),
            editor_invisible: hex(0xb8c0c8),
            diff_added_bg: hex_alpha(0x1a7f37, 0.12),
            diff_removed_bg: hex_alpha(0xcf222e, 0.11),
        },
        syntax: SyntaxPalette {
            plain: hex(0x1f2328),
            command: hex(0x0550ae),
            flag: hex(0x6639ba),
            url: hex(0x0a6672),
            string: hex(0x116329),
            number: hex(0x953800),
            variable_fg: hex(0x055d6e),
            variable_bg: hex_alpha(0x0969da, 0.10),
            variable_invalid_fg: hex(0xb62324),
            variable_invalid_bg: hex_alpha(0xcf222e, 0.12),
            escape: hex(0x57606a),
            comment: hex(0x5c6670),
            json_key: hex(0x0550ae),
            json_bool: hex(0x6639ba),
            json_null: hex(0x57606a),
            xml_tag: hex(0x116329),
            xml_attr: hex(0x0550ae),
            header_name: hex(0x0550ae),
        },
    }
}

/// 9. Catppuccin Latte — мягкая светлая пастельная тема.
pub fn catppuccin_latte() -> ThemeSpec {
    ThemeSpec {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        is_dark: false,
        character: "Soft Pastel",
        author: "Catppuccin",
        license: "MIT",
        source_url: "https://github.com/catppuccin/palette",
        colors: SurfaceColors {
            app_bg: hex(0xeff1f5),
            sidebar_bg: hex(0xe6e9ef),
            editor_bg: hex(0xf5f6fa),
            panel_header_bg: hex(0xe6e9ef),
            elevated_bg: hex(0xfafbfd),
            input_bg: hex(0xf5f6fa),
            backdrop: hex_alpha(0x4c4f69, 0.34),
            border: hex(0x808498),
            separator: hex(0xccd0da),
            border_strong: hex(0x65687b),
            active_row: hex(0xd6dced),
            hover_row: hex(0xdce0e8),
            pressed_row: hex(0xcbd0dc),
            focus_ring: hex(0x1e66f5),
            text_primary: hex(0x3e4159),
            text_secondary: hex(0x4c4f69),
            text_muted: hex(0x5c5f77),
            text_disabled: hex(0x8c8fa1),
            accent: hex(0x702fd1),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x6a28c9),
            accent_hover: hex(0x803ee0),
            accent_active: hex(0x5a22b0),
            accent_soft: hex_alpha(0x8839ef, 0.12),
            danger: hex(0xc41237),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xfbe4e8),
            danger_border: hex(0xd996a4),
            warning: hex(0x8d5300),
            warning_bg: hex(0xfbf1dc),
            warning_border: hex(0xd6b06b),
            success: hex(0x28781a),
            success_bg: hex(0xe2f3dc),
            success_border: hex(0x90c482),
            editor_active_line: hex(0xe6e9ef),
            editor_line_number: hex(0x6c7086),
            editor_active_line_number: hex(0x3e4159),
            editor_selection: hex_alpha(0x1e66f5, 0.18),
            editor_caret: hex(0x702fd1),
            editor_invisible: hex(0xbcc0cc),
            diff_added_bg: hex_alpha(0x40a02b, 0.14),
            diff_removed_bg: hex_alpha(0xd20f39, 0.12),
        },
        syntax: SyntaxPalette {
            plain: hex(0x3e4159),
            command: hex(0x1b54cc),
            flag: hex(0x702fd1),
            url: hex(0x106e74),
            string: hex(0x2c7a1b),
            number: hex(0xb54400),
            variable_fg: hex(0x0c6b78),
            variable_bg: hex_alpha(0x179299, 0.12),
            variable_invalid_fg: hex(0xc41237),
            variable_invalid_bg: hex_alpha(0xd20f39, 0.12),
            escape: hex(0x5c5f77),
            comment: hex(0x61657a),
            json_key: hex(0x1b54cc),
            json_bool: hex(0x702fd1),
            json_null: hex(0x5c5f77),
            xml_tag: hex(0x1b54cc),
            xml_attr: hex(0x8d5300),
            header_name: hex(0x1b54cc),
        },
    }
}

/// 10. Solarized Light — культовая кремово-тёплая светлая палитра Итана Скуновера.
pub fn solarized_light() -> ThemeSpec {
    ThemeSpec {
        id: "solarized-light",
        name: "Solarized Light",
        is_dark: false,
        character: "Cream Warm",
        author: "Ethan Schoonover",
        license: "MIT",
        source_url: "https://github.com/altercation/solarized",
        colors: SurfaceColors {
            app_bg: hex(0xfdf6e3),
            sidebar_bg: hex(0xeee8d5),
            editor_bg: hex(0xfdf6e3),
            panel_header_bg: hex(0xeee8d5),
            elevated_bg: hex(0xfefbf2),
            input_bg: hex(0xf8f1dc),
            backdrop: hex_alpha(0x073642, 0.34),
            border: hex(0x85908b),
            separator: hex(0xdcd5bf),
            border_strong: hex(0x586e75),
            active_row: hex(0xe1dac4),
            hover_row: hex(0xe7e1cc),
            pressed_row: hex(0xd7cfba),
            focus_ring: hex(0x268bd2),
            text_primary: hex(0x3a4d54),
            text_secondary: hex(0x485d64),
            text_muted: hex(0x51666d),
            text_disabled: hex(0x839496),
            accent: hex(0x1c6ea8),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x176299),
            accent_hover: hex(0x237bb8),
            accent_active: hex(0x155787),
            accent_soft: hex_alpha(0x268bd2, 0.14),
            danger: hex(0xb82422),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xf8e5df),
            danger_border: hex(0xd99b96),
            warning: hex(0x7c5d00),
            warning_bg: hex(0xf5edd0),
            warning_border: hex(0xc7af63),
            success: hex(0x536600),
            success_bg: hex(0xeaf0cf),
            success_border: hex(0xa2b359),
            editor_active_line: hex(0xeee8d5),
            editor_line_number: hex(0x5e737a),
            editor_active_line_number: hex(0x3a4d54),
            editor_selection: hex_alpha(0x268bd2, 0.20),
            editor_caret: hex(0x1c6ea8),
            editor_invisible: hex(0xbec3b8),
            diff_added_bg: hex_alpha(0x859900, 0.15),
            diff_removed_bg: hex_alpha(0xdc322f, 0.13),
        },
        syntax: SyntaxPalette {
            plain: hex(0x3a4d54),
            command: hex(0x176299),
            flag: hex(0x585db0),
            url: hex(0x1c756e),
            string: hex(0x536600),
            number: hex(0xa83c10),
            variable_fg: hex(0x1a7069),
            variable_bg: hex_alpha(0x2aa198, 0.14),
            variable_invalid_fg: hex(0xb82422),
            variable_invalid_bg: hex_alpha(0xdc322f, 0.13),
            escape: hex(0x586e75),
            comment: hex(0x5d7278),
            json_key: hex(0x176299),
            json_bool: hex(0x585db0),
            json_null: hex(0x586e75),
            xml_tag: hex(0x176299),
            xml_attr: hex(0x826200),
            header_name: hex(0x176299),
        },
    }
}

/// 11. Rosé Pine Dawn — мягкая тёпло-розовая светлая тема.
pub fn rose_pine_dawn() -> ThemeSpec {
    ThemeSpec {
        id: "rose-pine-dawn",
        name: "Rosé Pine Dawn",
        is_dark: false,
        character: "Warm Muted",
        author: "Rosé Pine",
        license: "MIT",
        source_url: "https://github.com/rose-pine/rose-pine-theme",
        colors: SurfaceColors {
            app_bg: hex(0xfaf4ed),
            sidebar_bg: hex(0xf2e9e1),
            editor_bg: hex(0xfffaf3),
            panel_header_bg: hex(0xf2e9e1),
            elevated_bg: hex(0xfffaf3),
            input_bg: hex(0xf5ede5),
            backdrop: hex_alpha(0x575279, 0.34),
            border: hex(0x8f889e),
            separator: hex(0xdfdad9),
            border_strong: hex(0x6e6a86),
            active_row: hex(0xe7dfd8),
            hover_row: hex(0xebe3dc),
            pressed_row: hex(0xdcd3cc),
            focus_ring: hex(0x286983),
            text_primary: hex(0x464166),
            text_secondary: hex(0x575279),
            text_muted: hex(0x65607d),
            text_disabled: hex(0x9893a5),
            accent: hex(0x286983),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x225c73),
            accent_hover: hex(0x2f7896),
            accent_active: hex(0x1d4f63),
            accent_soft: hex_alpha(0x286983, 0.12),
            danger: hex(0x9e425e),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xf6e4ea),
            danger_border: hex(0xd194a7),
            warning: hex(0x8f5607),
            warning_bg: hex(0xf8edd8),
            warning_border: hex(0xd4ad6a),
            success: hex(0x2e6f78),
            success_bg: hex(0xe2f0f2),
            success_border: hex(0x89b8bf),
            editor_active_line: hex(0xf4ede8),
            editor_line_number: hex(0x706b87),
            editor_active_line_number: hex(0x464166),
            editor_selection: hex(0xdfdad9),
            editor_caret: hex(0x286983),
            editor_invisible: hex(0xcbc4cd),
            diff_added_bg: hex_alpha(0x56949f, 0.16),
            diff_removed_bg: hex_alpha(0xb4637a, 0.15),
        },
        syntax: SyntaxPalette {
            plain: hex(0x464166),
            command: hex(0x225c73),
            flag: hex(0x6d558a),
            url: hex(0x2e6f78),
            string: hex(0x2d6d76),
            number: hex(0x965604),
            variable_fg: hex(0x286983),
            variable_bg: hex_alpha(0x56949f, 0.15),
            variable_invalid_fg: hex(0x9e425e),
            variable_invalid_bg: hex_alpha(0xb4637a, 0.15),
            escape: hex(0x65607d),
            comment: hex(0x6c6782),
            json_key: hex(0x225c73),
            json_bool: hex(0x6d558a),
            json_null: hex(0x65607d),
            xml_tag: hex(0x225c73),
            xml_attr: hex(0x6d558a),
            header_name: hex(0x225c73),
        },
    }
}

/// 12. Gruvbox Light — тёплая бумажно-контрастная светлая тема.
pub fn gruvbox_light() -> ThemeSpec {
    ThemeSpec {
        id: "gruvbox-light",
        name: "Gruvbox Light",
        is_dark: false,
        character: "Warm Paper",
        author: "Pavel Pertsev (morhetz)",
        license: "MIT/X11",
        source_url: "https://github.com/morhetz/gruvbox",
        colors: SurfaceColors {
            app_bg: hex(0xfbf1c7),
            sidebar_bg: hex(0xf2e5bc),
            editor_bg: hex(0xf9f5d7),
            panel_header_bg: hex(0xf2e5bc),
            elevated_bg: hex(0xfdf8e2),
            input_bg: hex(0xf5ecc8),
            backdrop: hex_alpha(0x282828, 0.36),
            border: hex(0x8a7d6d),
            separator: hex(0xd5c4a1),
            border_strong: hex(0x665c54),
            active_row: hex(0xe3d6ae),
            hover_row: hex(0xebdbb2),
            pressed_row: hex(0xd5c4a1),
            focus_ring: hex(0x076678),
            text_primary: hex(0x282828),
            text_secondary: hex(0x3c3836),
            text_muted: hex(0x5c534c),
            text_disabled: hex(0x8c7f72),
            accent: hex(0x9e3403),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x993202),
            accent_hover: hex(0xb53e07),
            accent_active: hex(0x802a02),
            accent_soft: hex_alpha(0xaf3a03, 0.12),
            danger: hex(0x9d0006),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xf7dcd8),
            danger_border: hex(0xcf8780),
            warning: hex(0x7c4e00),
            warning_bg: hex(0xf7e7b8),
            warning_border: hex(0xc29c44),
            success: hex(0x575308),
            success_bg: hex(0xe7e6bc),
            success_border: hex(0xa39f49),
            editor_active_line: hex(0xf2e5bc),
            editor_line_number: hex(0x6b6057),
            editor_active_line_number: hex(0x282828),
            editor_selection: hex(0xd5c4a1),
            editor_caret: hex(0x282828),
            editor_invisible: hex(0xbdae93),
            diff_added_bg: hex_alpha(0x79740e, 0.15),
            diff_removed_bg: hex_alpha(0x9d0006, 0.12),
        },
        syntax: SyntaxPalette {
            plain: hex(0x282828),
            command: hex(0x076678),
            flag: hex(0x8f3f71),
            url: hex(0x38694a),
            string: hex(0x575308),
            number: hex(0x9e3403),
            variable_fg: hex(0x076678),
            variable_bg: hex_alpha(0x076678, 0.12),
            variable_invalid_fg: hex(0x9d0006),
            variable_invalid_bg: hex_alpha(0x9d0006, 0.12),
            escape: hex(0x5c534c),
            comment: hex(0x665c54),
            json_key: hex(0x076678),
            json_bool: hex(0x8f3f71),
            json_null: hex(0x5c534c),
            xml_tag: hex(0x9e3403),
            xml_attr: hex(0x7c4e00),
            header_name: hex(0x076678),
        },
    }
}

/// 13. Light Owl — светлая версия темы Сары Драснер с высоким контрастом для дневной работы.
pub fn light_owl() -> ThemeSpec {
    ThemeSpec {
        id: "light-owl",
        name: "Light Owl",
        is_dark: false,
        character: "Daytime Vivid",
        author: "Sarah Drasner",
        license: "MIT",
        source_url: "https://github.com/sdras/night-owl-vscode-theme",
        colors: SurfaceColors {
            app_bg: hex(0xfbfbfb),
            sidebar_bg: hex(0xf0f2f5),
            editor_bg: hex(0xfbfbfb),
            panel_header_bg: hex(0xf0f2f5),
            elevated_bg: hex(0xffffff),
            input_bg: hex(0xf3f5f8),
            backdrop: hex_alpha(0x282738, 0.34),
            border: hex(0x83879c),
            separator: hex(0xd9dde6),
            border_strong: hex(0x5e6378),
            active_row: hex(0xdbe8f8),
            hover_row: hex(0xe7ebf0),
            pressed_row: hex(0xd3dce8),
            focus_ring: hex(0x0c749e),
            text_primary: hex(0x363547),
            text_secondary: hex(0x4a495f),
            text_muted: hex(0x5d6175),
            text_disabled: hex(0x8c90a1),
            accent: hex(0x7c34ab),
            accent_fg: hex(0xffffff),
            accent_text: hex(0x732ea0),
            accent_hover: hex(0x8d42bd),
            accent_active: hex(0x66298f),
            accent_soft: hex_alpha(0x994cc3, 0.12),
            danger: hex(0xbe2b29),
            danger_fg: hex(0xffffff),
            danger_bg: hex(0xfbe6e6),
            danger_border: hex(0xdc9998),
            warning: hex(0x854f00),
            warning_bg: hex(0xfbf1dc),
            warning_border: hex(0xd4ad66),
            success: hex(0x1b6f63),
            success_bg: hex(0xe0f2ef),
            success_border: hex(0x82bfb5),
            editor_active_line: hex(0xf0f2f5),
            editor_line_number: hex(0x6a6e82),
            editor_active_line_number: hex(0x363547),
            editor_selection: hex(0xe0edfd),
            editor_caret: hex(0x7c34ab),
            editor_invisible: hex(0xc2c6d4),
            diff_added_bg: hex_alpha(0x1b6f63, 0.13),
            diff_removed_bg: hex_alpha(0xbe2b29, 0.12),
        },
        syntax: SyntaxPalette {
            plain: hex(0x363547),
            command: hex(0x0c6b94),
            flag: hex(0x7c34ab),
            url: hex(0x1b6f63),
            string: hex(0x1c6b60),
            number: hex(0x9e4c00),
            variable_fg: hex(0x0c6b94),
            variable_bg: hex_alpha(0x0c749e, 0.11),
            variable_invalid_fg: hex(0xbe2b29),
            variable_invalid_bg: hex_alpha(0xbe2b29, 0.12),
            escape: hex(0x5d6175),
            comment: hex(0x63677a),
            json_key: hex(0x0c6b94),
            json_bool: hex(0x7c34ab),
            json_null: hex(0x5d6175),
            xml_tag: hex(0x8f006b),
            xml_attr: hex(0x7c34ab),
            header_name: hex(0x0c6b94),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::ui::theme::contrast_ratio;

    #[test]
    fn registry_has_13_unique_themes_with_required_polarity_counts() {
        let all = all_themes();
        assert_eq!(all.len(), 13);
        let ids: HashSet<&str> = all.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 13, "theme IDs must be unique");

        let dark_count = all.iter().filter(|t| t.is_dark).count();
        let light_count = all.iter().filter(|t| !t.is_dark).count();
        assert!(
            dark_count >= 7,
            "expected at least 7 dark themes (6 + Graphite Dark)"
        );
        assert!(light_count >= 6, "expected at least 6 light themes");

        // Проверяем синхронность статического списка THEMES с all_themes().
        assert_eq!(THEMES.len(), all.len());
        for (spec, &(id, name, is_dark)) in all.iter().zip(THEMES.iter()) {
            assert_eq!(spec.id, id);
            assert_eq!(spec.name, name);
            assert_eq!(spec.is_dark, is_dark);
            assert!(!spec.author.is_empty());
            assert!(!spec.license.is_empty());
            assert!(!spec.source_url.is_empty());
        }
    }

    #[test]
    fn unknown_theme_id_falls_back_safely_by_polarity() {
        let fallback = find_theme("does-not-exist-theme");
        assert_eq!(fallback.id, DEFAULT_DARK_THEME_ID);

        let settings = AppearanceSettings {
            mode: crate::model::AppearanceMode::Light,
            light_theme_id: "unknown-light".into(),
            dark_theme_id: "unknown-dark".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_active_theme(&settings, true).id,
            DEFAULT_LIGHT_THEME_ID
        );

        let dark_in_light = AppearanceSettings {
            mode: crate::model::AppearanceMode::Light,
            light_theme_id: "tokyo-night".into(),
            dark_theme_id: "nord".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_active_theme(&dark_in_light, false).id,
            DEFAULT_LIGHT_THEME_ID
        );
    }

    #[test]
    fn all_themes_meet_wcag_22_contrast_targets() {
        let mut failures = Vec::new();
        for theme in all_themes() {
            let c = theme.colors;
            let s = theme.syntax;

            // Обычный текст и акценты >= 4.5:1
            let text_pairs = [
                ("text_primary on app_bg", c.text_primary, c.app_bg, 4.5),
                (
                    "text_primary on sidebar_bg",
                    c.text_primary,
                    c.sidebar_bg,
                    4.5,
                ),
                (
                    "text_primary on editor_bg",
                    c.text_primary,
                    c.editor_bg,
                    4.5,
                ),
                (
                    "text_primary on elevated_bg",
                    c.text_primary,
                    c.elevated_bg,
                    4.5,
                ),
                ("text_secondary on app_bg", c.text_secondary, c.app_bg, 4.5),
                ("text_muted on app_bg", c.text_muted, c.app_bg, 4.5),
                ("text_muted on sidebar_bg", c.text_muted, c.sidebar_bg, 4.5),
                ("accent_fg on accent", c.accent_fg, c.accent, 4.5),
                ("accent_text on app_bg", c.accent_text, c.app_bg, 4.5),
                ("danger on danger_bg", c.danger, c.danger_bg, 4.5),
                ("danger_fg on danger", c.danger_fg, c.danger, 4.5),
                ("warning on warning_bg", c.warning, c.warning_bg, 4.5),
                ("success on success_bg", c.success, c.success_bg, 4.5),
                ("syntax plain on editor_bg", s.plain, c.editor_bg, 4.5),
                ("syntax command on editor_bg", s.command, c.editor_bg, 4.5),
                ("syntax flag on editor_bg", s.flag, c.editor_bg, 4.5),
                ("syntax string on editor_bg", s.string, c.editor_bg, 4.5),
                ("syntax number on editor_bg", s.number, c.editor_bg, 4.5),
                (
                    "syntax variable on editor_bg",
                    s.variable_fg,
                    c.editor_bg,
                    4.5,
                ),
                ("syntax comment on editor_bg", s.comment, c.editor_bg, 4.5),
                ("syntax json_key on editor_bg", s.json_key, c.editor_bg, 4.5),
                ("header_name on editor_bg", s.header_name, c.editor_bg, 4.5),
                (
                    "line_number on editor_bg",
                    c.editor_line_number,
                    c.editor_bg,
                    3.0,
                ),
                ("border on app_bg (SC 1.4.11)", c.border, c.app_bg, 3.0),
                (
                    "focus_ring on app_bg (SC 1.4.11)",
                    c.focus_ring,
                    c.app_bg,
                    3.0,
                ),
            ];
            for (label, fg, bg, min_ratio) in text_pairs {
                let ratio = contrast_ratio(fg, bg);
                if ratio < min_ratio {
                    failures.push(format!(
                        "{}: {} = {:.2}:1 (min {:.1}:1)",
                        theme.id, label, ratio, min_ratio
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "WCAG contrast failures:\n{}",
            failures.join("\n")
        );
    }
}
