//! Единое окно настроек CurlForge (`Ctrl+,`) с вкладками
//! `Appearance`, `Keyboard shortcuts`, `History & Storage` и `About`.

use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        Disableable, FocusTrapElement, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        kbd::Kbd,
    },
    div, hsla,
    prelude::FluentBuilder,
    px,
};

use crate::model::{ResponseLayoutMode, format_byte_size, history::HistoryStorageStats};

use super::app::{ActiveModal, CurlForgeApp};
use super::commands::SHORTCUTS;
use super::components::{checkbox_row, icon_button};
use super::theme::{Metrics, SurfaceColors};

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
            Self::Appearance => LucideIcon::Layers,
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

/// Отрисовывает единое модальное окно настроек с боковой навигацией по разделам.
#[allow(clippy::too_many_arguments)]
pub fn render_settings_modal(
    colors: &SurfaceColors,
    focus_handle: &FocusHandle,
    tab: SettingsTab,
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
    let nav = div()
        .w(px(196.0))
        .flex_none()
        .p(px(Metrics::SPACE_2))
        .bg(colors.sidebar_bg)
        .border_r_1()
        .border_color(colors.separator)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .children(SettingsTab::ALL.into_iter().enumerate().map(|(ix, item)| {
            let active = tab == item;
            div()
                .id(("settings-nav", ix))
                .h(px(36.0))
                .px(px(Metrics::SPACE_3))
                .rounded(px(Metrics::RADIUS_MD))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .bg(if active {
                    colors.active_row
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
                })
                .border_l_2()
                .border_color(if active {
                    colors.accent
                } else {
                    hsla(0.0, 0.0, 0.0, 0.0)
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
        SettingsTab::Appearance => {
            render_appearance_tab(colors, response_layout, left_open, right_open, cx)
        }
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
        .w(px(720.0))
        .max_w(px(760.0))
        .h(px(500.0))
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
                                .text_size(px(15.0))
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
    response_layout: ResponseLayoutMode,
    left_open: bool,
    right_open: bool,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let is_bottom = response_layout == ResponseLayoutMode::Bottom;

    div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_4))
        .child(tab_heading(colors, "Appearance", "Workspace layout and visual theme."))
        .child(
            setting_card(colors)
                .child(
                    div()
                        .text_size(px(Metrics::FONT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .child("Theme"),
                )
                .child(
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_secondary)
                        .child("Graphite Dark (default) — tuned for WCAG AA contrast on Linux Wayland displays."),
                ),
        )
        .child(
            setting_card(colors)
                .child(
                    div()
                        .text_size(px(Metrics::FONT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .child("Response layout"),
                )
                .child(
                    div()
                        .flex()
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
                .child(
                    div()
                        .text_size(px(Metrics::FONT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .child("Panels"),
                )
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
                                        .text_size(px(11.0))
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
        .child(tab_heading(
            colors,
            "About CurlForge",
            "Native Linux desktop client for cURL templates, variable profiles, and execution history.",
        ))
        .child(
            setting_card(colors)
                .child(about_row(colors, "Version", "0.1.0 (Stage 4.2 UI/UX Redesign)"))
                .child(about_row(colors, "UI stack", "Rust · GPUI · GPUI Kit (Wayland-first)"))
                .child(about_row(colors, "HTTP engine", "System curl (>= 8.3.0)"))
                .child(about_row(colors, "Local storage", "SQLite ($XDG_DATA_HOME/curlforge)"))
                .child(about_row(colors, "Secret storage", "Linux Secret Service (oo7 D-Bus)")),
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
                .text_size(px(16.0))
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
