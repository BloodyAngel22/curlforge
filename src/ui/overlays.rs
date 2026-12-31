//! Всплывающие оверлеи навигации: быстрый поиск запросов (`Ctrl+P`)
//! и палитра команд (`Ctrl+Shift+P`).

use gpui_kit::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        FocusTrapElement, Icon, IconName,
        input::{Input, InputState},
        kbd::Kbd,
    },
    div, hsla,
    prelude::FluentBuilder,
    px,
};

use super::app::CurlForgeApp;
use super::commands::{CommandCandidate, QuickSearchItem};
use super::components::icon_button;
use super::theme::{Metrics, SurfaceColors};

/// Отрисовывает оверлей быстрого поиска запросов (`Ctrl+P`).
pub fn render_quick_search_overlay(
    colors: &SurfaceColors,
    focus_handle: &FocusHandle,
    search_input: &Entity<InputState>,
    items: &[QuickSearchItem],
    selected_idx: usize,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let list_body: AnyElement = if items.is_empty() {
        div()
            .p(px(Metrics::SPACE_6))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(Metrics::SPACE_1))
            .child(
                div()
                    .text_size(px(Metrics::FONT_BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.text_secondary)
                    .child("No matching requests"),
            )
            .child(
                div()
                    .text_size(px(Metrics::FONT_CAPTION))
                    .text_color(colors.text_muted)
                    .child("Try searching by request name or collection path."),
            )
            .into_any_element()
    } else {
        let mut list = div()
            .id("quick-search-list")
            .max_h(px(340.0))
            .overflow_y_scroll()
            .p(px(Metrics::SPACE_1))
            .flex()
            .flex_col()
            .gap(px(2.0));

        for (idx, item) in items.iter().enumerate() {
            let is_selected = idx == selected_idx;
            let req_id = item.request_id.clone();
            let path_label = if item.collection_path.is_empty() {
                "Root".to_string()
            } else {
                item.collection_path.clone()
            };
            list = list.child(
                div()
                    .id(("qs-item", idx))
                    .min_h(px(40.0))
                    .px(px(Metrics::SPACE_3))
                    .py(px(6.0))
                    .rounded(px(Metrics::RADIUS_MD))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(Metrics::SPACE_3))
                    .bg(if is_selected {
                        colors.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .border_l_2()
                    .border_color(if is_selected {
                        colors.accent
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .when(!is_selected, |el| el.hover(|s| s.bg(colors.hover_row)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_quick_search_item(req_id.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .min_w_0()
                            .child(
                                Icon::new(IconName::FileText)
                                    .size(px(Metrics::ICON_SM))
                                    .text_color(if is_selected {
                                        colors.accent_text
                                    } else {
                                        colors.text_muted
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_BODY))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(colors.text_primary)
                                    .truncate()
                                    .child(item.request_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(220.0))
                            .truncate()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_muted)
                            .child(path_label),
                    ),
            );
        }
        list.into_any_element()
    };

    palette_shell(
        "quick-search-dialog",
        focus_handle,
        "Quick Search",
        LucideIcon::Search,
        search_input,
        list_body,
        "↑↓ Navigate  ·  Enter Open  ·  Esc Close",
        colors,
        cx.listener(|this, _, window, cx| {
            this.close_overlay(window, cx);
        }),
    )
}

/// Отрисовывает оверлей палитры команд (`Ctrl+Shift+P`).
pub fn render_command_palette_overlay(
    colors: &SurfaceColors,
    focus_handle: &FocusHandle,
    search_input: &Entity<InputState>,
    commands: &[CommandCandidate],
    selected_idx: usize,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let list_body: AnyElement = if commands.is_empty() {
        div()
            .p(px(Metrics::SPACE_6))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(Metrics::SPACE_1))
            .child(
                div()
                    .text_size(px(Metrics::FONT_BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.text_secondary)
                    .child("No matching commands"),
            )
            .child(
                div()
                    .text_size(px(Metrics::FONT_CAPTION))
                    .text_color(colors.text_muted)
                    .child("Try typing Send, History, Layout, Format, or Settings."),
            )
            .into_any_element()
    } else {
        let mut list = div()
            .id("command-palette-list")
            .max_h(px(360.0))
            .overflow_y_scroll()
            .p(px(Metrics::SPACE_1))
            .flex()
            .flex_col()
            .gap(px(2.0));

        for (idx, candidate) in commands.iter().enumerate() {
            let is_selected = idx == selected_idx;
            let enabled = candidate.enabled;
            let cmd_id = candidate.descriptor.id;
            let label = candidate.descriptor.label;
            let category = candidate.descriptor.category;
            let shortcut = candidate.descriptor.shortcut;
            let reason = candidate.disabled_reason;

            list = list.child(
                div()
                    .id(("cmd-item", idx))
                    .min_h(px(40.0))
                    .px(px(Metrics::SPACE_3))
                    .py(px(6.0))
                    .rounded(px(Metrics::RADIUS_MD))
                    .when(enabled, |el| el.cursor_pointer())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(Metrics::SPACE_3))
                    .bg(if is_selected {
                        colors.active_row
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .border_l_2()
                    .border_color(if is_selected {
                        if enabled {
                            colors.accent
                        } else {
                            colors.border
                        }
                    } else {
                        hsla(0.0, 0.0, 0.0, 0.0)
                    })
                    .when(enabled && !is_selected, |el| {
                        el.hover(|s| s.bg(colors.hover_row))
                    })
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            this.execute_command(cmd_id, window, cx);
                        }))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(Metrics::RADIUS_SM))
                                    .bg(colors.sidebar_bg)
                                    .border_1()
                                    .border_color(colors.separator)
                                    .text_size(px(11.0))
                                    .text_color(if enabled {
                                        colors.text_muted
                                    } else {
                                        colors.text_disabled
                                    })
                                    .child(category),
                            )
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_BODY))
                                    .font_weight(if is_selected && enabled {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if enabled {
                                        colors.text_primary
                                    } else {
                                        colors.text_disabled
                                    })
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .when_some(reason, |el, r| {
                                el.child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors.text_disabled)
                                        .child(r),
                                )
                            })
                            .when_some(shortcut, |el, s| el.child(Kbd::label(s))),
                    ),
            );
        }
        list.into_any_element()
    };

    palette_shell(
        "command-palette-dialog",
        focus_handle,
        "Command Palette",
        LucideIcon::Command,
        search_input,
        list_body,
        "↑↓ Navigate  ·  Enter Run  ·  Esc Close",
        colors,
        cx.listener(|this, _, window, cx| {
            this.close_overlay(window, cx);
        }),
    )
}

#[allow(clippy::too_many_arguments)]
fn palette_shell(
    id: &'static str,
    focus_handle: &FocusHandle,
    title: &'static str,
    icon: LucideIcon,
    search_input: &Entity<InputState>,
    list_body: AnyElement,
    hint: &'static str,
    colors: &SurfaceColors,
    on_close: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .w(px(560.0))
        .max_w(px(640.0))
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
                .px(px(Metrics::SPACE_3))
                .py(px(Metrics::SPACE_2))
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .child(
                    Icon::new(icon)
                        .size(px(Metrics::ICON_MD))
                        .text_color(colors.accent_text),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(search_input).cleanable(true)),
                )
                .child(
                    icon_button(
                        "overlay-close-btn",
                        IconName::Close,
                        format!("Close {title} (Esc)"),
                    )
                    .on_click(on_close),
                ),
        )
        .child(list_body)
        .child(
            div()
                .px(px(Metrics::SPACE_3))
                .py(px(6.0))
                .bg(colors.panel_header_bg)
                .border_t_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(Metrics::FONT_CAPTION))
                .text_color(colors.text_muted)
                .child(title)
                .child(hint),
        )
        .focus_trap(id, focus_handle)
        .into_any_element()
}
