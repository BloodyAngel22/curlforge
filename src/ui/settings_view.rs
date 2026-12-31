//! Единое окно настроек CurlForge (`Ctrl+,`) с вкладками
//! `Appearance`, `Keyboard shortcuts`, `History & Storage` и `About`.

use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        Disableable, FocusTrapElement, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        kbd::Kbd,
    },
    div, img,
    prelude::FluentBuilder,
    px,
};

use crate::model::{
    AppearanceMode, AppearanceSettings, InterfaceDensity, MAX_EDITOR_FONT_SIZE,
    MIN_EDITOR_FONT_SIZE, ResponseLayoutMode, format_byte_size, history::HistoryStorageStats,
};

use super::app::{ActiveModal, CurlForgeApp};
use super::commands::SHORTCUTS;
use super::components::{checkbox_row, icon_button, status_badge};
use super::theme::{Metrics, SurfaceColors, ThemeSpec, themes_for_appearance, transparent};

/// Разделы окна настроек.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    Appearance,
    Shortcuts,
    #[default]
    HistoryStorage,
    About,
}

impl SettingsTab {
    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Shortcuts => "Keyboard shortcuts",
            Self::HistoryStorage => "History & Storage",
            Self::About => "About",
        }
    }

    fn icon(self) -> LucideIcon {
        match self {
            Self::Appearance => LucideIcon::Palette,
            Self::Shortcuts => LucideIcon::Keyboard,
            Self::HistoryStorage => LucideIcon::Settings2,
            Self::About => LucideIcon::Info,
        }
    }

    const ALL: [Self; 4] = [
        Self::Appearance,
        Self::Shortcuts,
        Self::HistoryStorage,
        Self::About,
    ];
}

/// Отрисовывает адаптивное окно настроек (Large Workspace Dialog) с фиксированной шапкой
/// и прокручиваемым содержимым раздела.
#[allow(clippy::too_many_arguments)]
pub fn render_settings_modal(
    colors: &SurfaceColors,
    focus_handle: &FocusHandle,
    viewport_w: f32,
    viewport_h: f32,
    tab: SettingsTab,
    appearance: &AppearanceSettings,
    system_is_dark: bool,
    response_layout: ResponseLayoutMode,
    left_open: bool,
    right_open: bool,
    enabled: bool,
    save_bodies: bool,
    max_age_input: &Entity<InputState>,
    max_runs_input: &Entity<InputState>,
    max_mib_input: &Entity<InputState>,
    stats: HistoryStorageStats,
    error: Option<String>,
    saving: bool,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let dialog_w = (viewport_w * 0.88)
        .clamp(640.0, 1120.0)
        .min((viewport_w - 32.0).max(320.0));
    let dialog_h = (viewport_h * 0.86)
        .clamp(440.0, 820.0)
        .min((viewport_h - 32.0).max(320.0));

    let nav = div()
        .w(px(210.0))
        .flex_none()
        .p(px(Metrics::SPACE_2))
        .bg(colors.sidebar_bg)
        .border_r_1()
        .border_color(colors.separator)
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_1))
        .children(SettingsTab::ALL.into_iter().enumerate().map(|(ix, item)| {
            let active = tab == item;
            div()
                .id(("settings-nav", ix))
                .h(px(36.0))
                .pr(px(Metrics::SPACE_3))
                .rounded(px(Metrics::RADIUS_MD))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .bg(if active {
                    colors.active_row
                } else {
                    transparent()
                })
                .text_size(px(Metrics::FONT_SECONDARY))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    colors.text_primary
                } else {
                    colors.text_secondary
                })
                .when(!active, |el| el.hover(|s| s.bg(colors.hover_row)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_settings_tab(item, cx);
                }))
                .child(div().w(px(2.0)).h(px(20.0)).rounded(px(1.0)).bg(if active {
                    colors.accent
                } else {
                    transparent()
                }))
                .child(
                    Icon::new(item.icon())
                        .size(px(Metrics::ICON_SM))
                        .text_color(if active {
                            colors.accent_text
                        } else {
                            colors.text_muted
                        }),
                )
                .child(item.label())
        }));

    let body: AnyElement = match tab {
        SettingsTab::Appearance => render_appearance_tab(
            colors,
            appearance,
            system_is_dark,
            response_layout,
            left_open,
            right_open,
            cx,
        ),
        SettingsTab::Shortcuts => render_shortcuts_tab(colors),
        SettingsTab::HistoryStorage => render_history_tab(
            colors,
            enabled,
            save_bodies,
            max_age_input,
            max_runs_input,
            max_mib_input,
            stats,
            error,
            saving,
            cx,
        ),
        SettingsTab::About => render_about_tab(colors),
    };

    div()
        .w(px(dialog_w))
        .h(px(dialog_h))
        .rounded(px(Metrics::RADIUS_DIALOG))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(48.0))
                .flex_none()
                .px(px(Metrics::SPACE_4))
                .bg(colors.panel_header_bg)
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Icon::new(LucideIcon::Settings2)
                                .size(px(Metrics::ICON_MD))
                                .text_color(colors.accent_text),
                        )
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_DIALOG_TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text_primary)
                                .child("Settings"),
                        ),
                )
                .child(
                    icon_button(
                        "settings-close-btn",
                        IconName::Close,
                        "Close settings (Esc)",
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_modal(window, cx);
                    })),
                ),
        )
        .child(
            div().flex_1().min_h_0().flex().child(nav).child(
                div()
                    .id("settings-tab-body")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p(px(Metrics::SPACE_4))
                    .child(body),
            ),
        )
        .focus_trap("settings-dialog", focus_handle)
        .into_any_element()
}

fn render_appearance_tab(
    colors: &SurfaceColors,
    appearance: &AppearanceSettings,
    system_is_dark: bool,
    response_layout: ResponseLayoutMode,
    left_open: bool,
    right_open: bool,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let is_bottom = response_layout == ResponseLayoutMode::Bottom;
    let dark_themes = themes_for_appearance(true);
    let light_themes = themes_for_appearance(false);
    let mode = appearance.mode;
    let font_size = appearance.editor_font_size;
    let sys_label = if system_is_dark { "Dark" } else { "Light" };

    div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_4))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .child(tab_heading(
                    colors,
                    "Appearance",
                    "Theme mode, color schemes, interface density, editor font size, and workspace layout.",
                ))
                .child(
                    Button::new("settings-reset-appearance")
                        .secondary()
                        .h(px(Metrics::CONTROL_H))
                        .icon(LucideIcon::RotateCcw)
                        .label("Reset Appearance Settings")
                        .tooltip("Reset theme, density, and editor font size only")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.reset_appearance_settings(window, cx);
                        })),
                ),
        )
        // 1. Appearance Mode (System / Light / Dark)
        .child(
            setting_card(colors)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(Metrics::SPACE_2))
                        .child(section_title(colors, "Appearance mode"))
                        .when(mode == AppearanceMode::System, |el| {
                            el.child(status_badge(
                                format!("System: {sys_label}"),
                                colors.accent_text,
                                Some(LucideIcon::Monitor),
                            ))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .children(AppearanceMode::ALL.into_iter().map(|item| {
                            let active = mode == item;
                            let icon = match item {
                                AppearanceMode::System => LucideIcon::Monitor,
                                AppearanceMode::Light => LucideIcon::Sun,
                                AppearanceMode::Dark => LucideIcon::Moon,
                            };
                            Button::new(SharedString::from(format!(
                                "appearance-mode-{}",
                                item.as_db_str()
                            )))
                            .h(px(Metrics::CONTROL_H))
                            .when(active, |b| b.primary())
                            .when(!active, |b| b.secondary())
                            .icon(icon)
                            .label(item.label())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_appearance_mode(item, window, cx);
                            }))
                        })),
                )
                .child(
                    div()
                        .text_size(px(Metrics::FONT_CAPTION))
                        .text_color(colors.text_muted)
                        .child("System mode follows your desktop color-scheme via XDG Desktop Portal on Wayland without polling."),
                ),
        )
        // 2. Dark Themes
        .child(
            setting_card(colors)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section_title(colors, "Dark theme"))
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.text_muted)
                                .child(format!("{} built-in themes", dark_themes.len())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(Metrics::SPACE_2))
                        .children(dark_themes.into_iter().map(|spec| {
                            let selected = appearance.dark_theme_id == spec.id;
                            render_theme_card(spec, selected, colors, cx)
                        })),
                ),
        )
        // 3. Light Themes
        .child(
            setting_card(colors)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section_title(colors, "Light theme"))
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.text_muted)
                                .child(format!("{} built-in themes", light_themes.len())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(Metrics::SPACE_2))
                        .children(light_themes.into_iter().map(|spec| {
                            let selected = appearance.light_theme_id == spec.id;
                            render_theme_card(spec, selected, colors, cx)
                        })),
                ),
        )
        // 4. Interface Density
        .child(
            setting_card(colors)
                .child(section_title(colors, "Interface density"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(Metrics::SPACE_2))
                        .children(InterfaceDensity::ALL.into_iter().map(|density| {
                            let active = appearance.density == density;
                            div()
                                .id(SharedString::from(format!(
                                    "density-opt-{}",
                                    density.as_db_str()
                                )))
                                .min_w(px(180.0))
                                .flex_1()
                                .p(px(Metrics::SPACE_3))
                                .rounded(px(Metrics::RADIUS_MD))
                                .cursor_pointer()
                                .bg(if active {
                                    colors.accent_soft
                                } else {
                                    colors.elevated_bg
                                })
                                .border_1()
                                .border_color(if active {
                                    colors.accent
                                } else {
                                    colors.separator
                                })
                                .hover(|s| {
                                    if !active {
                                        s.bg(colors.hover_row).border_color(colors.border)
                                    } else {
                                        s
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_interface_density(density, cx);
                                }))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(Metrics::FONT_SECONDARY))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if active {
                                                    colors.accent_text
                                                } else {
                                                    colors.text_primary
                                                })
                                                .child(density.label()),
                                        )
                                        .when(active, |el| {
                                            el.child(
                                                Icon::new(IconName::Check)
                                                    .size(px(14.0))
                                                    .text_color(colors.accent_text),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors.text_muted)
                                        .child(density.description()),
                                )
                        })),
                ),
        )
        // 5. Independent Editor Font Size (11-22 px)
        .child(
            setting_card(colors)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(section_title(colors, "Editor font size"))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors.text_muted)
                                        .child("Independent from Interface Density. Applies to Template, Resolved, Import, Pretty, Raw, History, and Diff."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(Metrics::SPACE_2))
                                .child(
                                    Button::new("editor-font-dec")
                                        .secondary()
                                        .h(px(Metrics::CONTROL_H))
                                        .px(px(12.0))
                                        .disabled(font_size <= MIN_EDITOR_FONT_SIZE)
                                        .label("−")
                                        .tooltip("Decrease editor font size")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.adjust_editor_font_size(-1.0, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .min_w(px(56.0))
                                        .text_center()
                                        .text_size(px(Metrics::FONT_BODY))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.text_primary)
                                        .child(format!("{font_size:.0} px")),
                                )
                                .child(
                                    Button::new("editor-font-inc")
                                        .secondary()
                                        .h(px(Metrics::CONTROL_H))
                                        .px(px(12.0))
                                        .disabled(font_size >= MAX_EDITOR_FONT_SIZE)
                                        .label("+")
                                        .tooltip("Increase editor font size")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.adjust_editor_font_size(1.0, cx);
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .p(px(Metrics::SPACE_3))
                        .rounded(px(Metrics::RADIUS_MD))
                        .bg(colors.editor_bg)
                        .border_1()
                        .border_color(colors.separator)
                        .text_size(px(font_size))
                        .line_height(px((font_size * 1.5).round()))
                        .text_color(colors.text_primary)
                        .child("curl -s 'https://api.example.com/v1/items?limit={{limit}}'"),
                ),
        )
        // 6. Response layout & Panels
        .child(
            setting_card(colors)
                .child(section_title(colors, "Response layout"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Button::new("settings-layout-bottom")
                                .h(px(Metrics::CONTROL_H))
                                .when(is_bottom, |b| b.primary())
                                .when(!is_bottom, |b| b.secondary())
                                .icon(LucideIcon::Rows2)
                                .label("Vertical (Editor above Response)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_response_layout(ResponseLayoutMode::Bottom, cx);
                                })),
                        )
                        .child(
                            Button::new("settings-layout-right")
                                .h(px(Metrics::CONTROL_H))
                                .when(!is_bottom, |b| b.primary())
                                .when(is_bottom, |b| b.secondary())
                                .icon(LucideIcon::Columns2)
                                .label("Horizontal (Side by side)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_response_layout(ResponseLayoutMode::Right, cx);
                                })),
                        ),
                ),
        )
        .child(
            setting_card(colors)
                .child(section_title(colors, "Panels"))
                .child(
                    checkbox_row(
                        "settings-toggle-left",
                        "Show Collections & Requests panel (Ctrl+B)",
                        left_open,
                        false,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_left_panel(cx);
                    })),
                )
                .child(
                    checkbox_row(
                        "settings-toggle-right",
                        "Show Variables & Profiles panel (Ctrl+Shift+B)",
                        right_open,
                        false,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_right_panel(cx);
                    })),
                ),
        )
        .into_any_element()
}

/// Карточка темы с реальными цветовыми токенами, мини-предпросмотром редактора и палитрой.
fn render_theme_card(
    spec: ThemeSpec,
    selected: bool,
    ui_colors: &SurfaceColors,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let tc = spec.colors;
    let ts = spec.syntax;
    let swatches = spec.preview_swatches();
    let theme_id = spec.id;
    let is_dark = spec.is_dark;

    div()
        .id(SharedString::from(format!("theme-card-{theme_id}")))
        .w(px(210.0))
        .p(px(Metrics::SPACE_2))
        .rounded(px(Metrics::RADIUS_LG))
        .cursor_pointer()
        .bg(if selected {
            ui_colors.accent_soft
        } else {
            ui_colors.elevated_bg
        })
        .border_1()
        .border_color(if selected {
            ui_colors.accent
        } else {
            ui_colors.separator
        })
        .hover(|s| {
            if !selected {
                s.bg(ui_colors.hover_row).border_color(ui_colors.border)
            } else {
                s
            }
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.select_theme(theme_id, is_dark, window, cx);
        }))
        .flex()
        .flex_col()
        .gap(px(6.0))
        // Мини-превью интерфейса/редактора на реальных цветах темы (без картинок).
        .child(
            div()
                .w_full()
                .h(px(46.0))
                .rounded(px(Metrics::RADIUS_SM))
                .border_1()
                .border_color(tc.border)
                .overflow_hidden()
                .flex()
                .child(
                    div()
                        .w(px(34.0))
                        .h_full()
                        .bg(tc.sidebar_bg)
                        .border_r_1()
                        .border_color(tc.separator)
                        .p(px(5.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().h(px(4.0)).w_full().rounded(px(2.0)).bg(tc.accent))
                        .child(
                            div()
                                .h(px(3.0))
                                .w(px(18.0))
                                .rounded(px(1.5))
                                .bg(tc.text_muted),
                        )
                        .child(
                            div()
                                .h(px(3.0))
                                .w(px(22.0))
                                .rounded(px(1.5))
                                .bg(tc.text_muted),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .bg(tc.editor_bg)
                        .p(px(6.0))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(div().h(px(4.0)).w(px(22.0)).rounded(px(2.0)).bg(ts.command))
                                .child(div().h(px(4.0)).w(px(18.0)).rounded(px(2.0)).bg(ts.flag))
                                .child(div().h(px(4.0)).w(px(36.0)).rounded(px(2.0)).bg(ts.string)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .h(px(4.0))
                                        .w(px(14.0))
                                        .rounded(px(2.0))
                                        .bg(ts.json_key),
                                )
                                .child(
                                    div()
                                        .h(px(4.0))
                                        .w(px(28.0))
                                        .rounded(px(2.0))
                                        .bg(ts.variable_fg),
                                )
                                .child(div().h(px(4.0)).w(px(18.0)).rounded(px(2.0)).bg(ts.number)),
                        ),
                ),
        )
        // Название, характер и индикатор выбора.
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if selected {
                                    ui_colors.accent_text
                                } else {
                                    ui_colors.text_primary
                                })
                                .truncate()
                                .child(spec.name),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(ui_colors.text_muted)
                                .child(format!(
                                    "{} · {}",
                                    if spec.is_dark { "Dark" } else { "Light" },
                                    spec.character
                                )),
                        ),
                )
                .when(selected, |el| {
                    el.child(
                        Icon::new(IconName::Check)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(ui_colors.accent_text),
                    )
                }),
        )
        // Компактная полоска характерных цветов палитры.
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(swatches.into_iter().map(|sw| {
                    div()
                        .w(px(14.0))
                        .h(px(10.0))
                        .rounded(px(2.0))
                        .bg(sw)
                        .border_1()
                        .border_color(ui_colors.separator)
                })),
        )
}

fn render_shortcuts_tab(colors: &SurfaceColors) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(tab_heading(
            colors,
            "Keyboard shortcuts",
            "Available shortcuts across CurlForge. Standard text editing shortcuts remain active inside editors.",
        ))
        .child(
            div()
                .rounded(px(Metrics::RADIUS_LG))
                .border_1()
                .border_color(colors.separator)
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(SHORTCUTS.iter().enumerate().map(|(ix, entry)| {
                    div()
                        .id(("shortcut-row", ix))
                        .min_h(px(36.0))
                        .px(px(Metrics::SPACE_3))
                        .py(px(6.0))
                        .bg(if ix % 2 == 0 {
                            colors.app_bg
                        } else {
                            colors.sidebar_bg
                        })
                        .border_t_1()
                        .when(ix == 0, |el| el.border_t_0())
                        .border_color(colors.separator)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(Metrics::SPACE_3))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors.text_primary)
                                        .child(entry.action),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors.text_muted)
                                        .child(entry.scope),
                                ),
                        )
                        .child(div().flex_none().child(Kbd::label(entry.keys)))
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_history_tab(
    colors: &SurfaceColors,
    enabled: bool,
    save_bodies: bool,
    max_age_input: &Entity<InputState>,
    max_runs_input: &Entity<InputState>,
    max_mib_input: &Entity<InputState>,
    stats: HistoryStorageStats,
    error: Option<String>,
    saving: bool,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(tab_heading(
            colors,
            "History & Storage",
            "Control local execution history, retention limits, and disk usage.",
        ))
        .child(
            setting_card(colors)
                .child(
                    checkbox_row(
                        "hs-toggle-enabled",
                        "Save execution history locally",
                        enabled,
                        false,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ActiveModal::HistorySettings {
                            enabled: cur_enabled,
                            ..
                        }) = &mut this.modal
                        {
                            *cur_enabled = !*cur_enabled;
                        }
                        cx.notify();
                    })),
                )
                .child(
                    checkbox_row(
                        "hs-toggle-bodies",
                        "Save response bodies to disk (raw bytes)",
                        save_bodies,
                        false,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ActiveModal::HistorySettings {
                            save_bodies: cur_save_bodies,
                            ..
                        }) = &mut this.modal
                        {
                            *cur_save_bodies = !*cur_save_bodies;
                        }
                        cx.notify();
                    })),
                ),
        )
        .child(
            setting_card(colors)
                .child(field_row(colors, "Max age (days, empty = off)", max_age_input))
                .child(field_row(
                    colors,
                    "Max runs per request (empty = off)",
                    max_runs_input,
                ))
                .child(field_row(
                    colors,
                    "Max total size (MiB, empty = off)",
                    max_mib_input,
                )),
        )
        .child(
            div()
                .p(px(Metrics::SPACE_3))
                .rounded(px(Metrics::RADIUS_MD))
                .bg(colors.editor_bg)
                .border_1()
                .border_color(colors.separator)
                .flex()
                .flex_col()
                .gap(px(Metrics::SPACE_1))
                .child(
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_secondary)
                        .child(format!(
                            "Logical usage: {} across {} run(s) ({} pinned). Does not measure SQLite overhead.",
                            format_byte_size(stats.logical_bytes as usize),
                            stats.total_runs,
                            stats.pinned_runs
                        )),
                )
                .child(
                    div()
                        .text_size(px(Metrics::FONT_CAPTION))
                        .text_color(colors.warning)
                        .child("Privacy note: History files are stored locally unencrypted (mode 0600). Secret variable values and known secret tokens in metadata/URLs are excluded, while raw response bodies, templates, and plain variables are saved as-is."),
                ),
        )
        .when_some(error, |el, msg| {
            el.child(
                div()
                    .text_size(px(Metrics::FONT_SECONDARY))
                    .text_color(colors.danger)
                    .child(msg),
            )
        })
        .child(
            div()
                .pt(px(Metrics::SPACE_1))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    Button::new("hs-clear-all")
                        .danger()
                        .ghost()
                        .h(px(Metrics::CONTROL_H))
                        .disabled(stats.total_runs == 0 || saving)
                        .icon(LucideIcon::Trash)
                        .label("Clear all…")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_clear_all_history_modal(cx);
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Button::new("hs-cancel")
                                .ghost()
                                .h(px(Metrics::PRIMARY_BTN_H))
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("hs-save")
                                .primary()
                                .h(px(Metrics::PRIMARY_BTN_H))
                                .disabled(saving)
                                .label(if saving { "Saving…" } else { "Save settings" })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_history_settings(window, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_about_tab(colors: &SurfaceColors) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_3))
                .child(img("branding/curlforge-128.png").size(px(48.0)).flex_none())
                .child(tab_heading(
                    colors,
                    "About CurlForge",
                    "A native cURL workspace for Linux.",
                )),
        )
        .child(
            setting_card(colors)
                .child(about_row(
                    colors,
                    "Version",
                    concat!("v", env!("CARGO_PKG_VERSION")),
                ))
                .child(about_row(colors, "License", "MIT License"))
                .child(about_row(
                    colors,
                    "Repository",
                    "https://github.com/BloodyAngel22/curlforge",
                ))
                .child(about_row(
                    colors,
                    "App ID",
                    "io.github.bloodyangel22.curlforge",
                ))
                .child(about_row(
                    colors,
                    "UI stack",
                    "Rust · GPUI · GPUI Kit (Wayland-first)",
                ))
                .child(about_row(colors, "HTTP engine", "System curl (>= 8.3.0)"))
                .child(about_row(
                    colors,
                    "Local storage",
                    "SQLite ($XDG_DATA_HOME/curlforge)",
                ))
                .child(about_row(
                    colors,
                    "Secret storage",
                    "Linux Secret Service (oo7 D-Bus)",
                ))
                .child(about_row(
                    colors,
                    "Built-in themes",
                    "13 (7 Dark, 6 Light) — docs/themes.md",
                )),
        )
        .into_any_element()
}

fn tab_heading(
    colors: &SurfaceColors,
    title: &'static str,
    subtitle: &'static str,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(Metrics::FONT_TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child(title),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_muted)
                .child(subtitle),
        )
}

fn section_title(colors: &SurfaceColors, title: &'static str) -> gpui_kit::Div {
    div()
        .text_size(px(Metrics::FONT_BODY))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors.text_primary)
        .child(title)
}

fn setting_card(colors: &SurfaceColors) -> gpui_kit::Div {
    div()
        .p(px(Metrics::SPACE_3))
        .rounded(px(Metrics::RADIUS_LG))
        .bg(colors.app_bg)
        .border_1()
        .border_color(colors.separator)
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_2))
}

fn field_row(
    colors: &SurfaceColors,
    label: &'static str,
    input: &Entity<InputState>,
) -> gpui_kit::Div {
    div()
        .min_h(px(Metrics::INPUT_H))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_secondary)
                .child(label),
        )
        .child(div().w(px(120.0)).child(Input::new(input)))
}

fn about_row(colors: &SurfaceColors, label: &'static str, value: &'static str) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_muted)
                .child(label),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.text_primary)
                .child(value),
        )
}
