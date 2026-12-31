//! Панель истории выполнения запросов (`History`) и сравнения двух ответов (`Text Diff` / `JSON Diff`).
//!
//! Отображается внутри существующей области ответа через переключатель `Response | History`,
//! сохраняя поддержку вертикальной и горизонтальной компоновок без отдельного полноэкранного окна.

use std::sync::Arc;

use gpui_kit::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, UniformListScrollHandle,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, IconName, Sizable,
        button::{Button, ButtonVariants},
    },
    div, hsla,
    prelude::FluentBuilder,
    px, rgb, uniform_list,
};

use crate::model::{
    diff::{DiffMode, JsonDiffEntry, JsonDiffKind, JsonDiffResult, TextDiffResult, TextDiffTag},
    format_byte_size, format_duration_display,
    history::{
        HistoryFilter, HistoryOutcome, HistoryRunDetail, HistoryRunMeta, format_timestamp_utc,
    },
    ids::{HistoryRunId, ProfileId, RequestId},
};

use super::components::{
    empty_state, error_state, icon_button, loading_state, segmented_tab, status_badge,
};
use super::response_view::{PrettyState, RequestResponseSlot, ResponseViewMode, TreeState};
use super::theme::{Metrics, SurfaceColors, SyntaxPalette};

/// Верхний переключатель области ответа.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponsePaneMode {
    #[default]
    Response,
    History,
}

/// Вкладка внутри просмотра выбранной записи истории.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryDetailTab {
    #[default]
    Response,
    Snapshot,
}

/// Состояние панели истории и сравнения для окна.
pub struct HistoryUiState {
    pub pane_mode: ResponsePaneMode,
    pub filter: HistoryFilter,
    pub profile_filter: Option<ProfileId>,
    pub available_profiles: Vec<(ProfileId, String)>,
    pub runs: Vec<HistoryRunMeta>,
    pub loaded_for_request: Option<RequestId>,
    pub list_gen: u64,
    pub loading_list: bool,
    pub list_error: Option<String>,

    pub selected_run_id: Option<HistoryRunId>,
    pub selected_detail: Option<HistoryRunDetail>,
    pub detail_gen: u64,
    pub loading_detail: bool,
    pub detail_error: Option<String>,
    pub detail_slot: RequestResponseSlot,
    pub detail_sub_tab: HistoryDetailTab,
    pub detail_view_mode: ResponseViewMode,

    pub compare_left: Option<HistoryRunId>,
    pub compare_right: Option<HistoryRunId>,
    pub compare_active: bool,
    pub diff_mode: DiffMode,
    pub diff_formatted: bool,
    pub diff_gen: u64,
    pub diff_loading: bool,
    pub diff_error: Option<String>,
    pub diff_pair_meta: Option<(HistoryRunMeta, HistoryRunMeta)>,
    pub diff_text_result: Option<Arc<TextDiffResult>>,
    pub diff_json_result: Option<Arc<JsonDiffResult>>,

    /// Защита от повторного запуска асинхронных операций истории и устаревших результатов.
    pub action_gen: u64,
    pub action_in_flight: bool,
    pub settings_loading: bool,
    pub settings_saving: bool,

    pub list_scroll: UniformListScrollHandle,
    pub detail_tree_scroll: UniformListScrollHandle,
    pub diff_scroll: UniformListScrollHandle,
}

impl Default for HistoryUiState {
    fn default() -> Self {
        Self {
            pane_mode: ResponsePaneMode::Response,
            filter: HistoryFilter::All,
            profile_filter: None,
            available_profiles: Vec::new(),
            runs: Vec::new(),
            loaded_for_request: None,
            list_gen: 0,
            loading_list: false,
            list_error: None,
            selected_run_id: None,
            selected_detail: None,
            detail_gen: 0,
            loading_detail: false,
            detail_error: None,
            detail_slot: RequestResponseSlot::default(),
            detail_sub_tab: HistoryDetailTab::Response,
            detail_view_mode: ResponseViewMode::Pretty,
            compare_left: None,
            compare_right: None,
            compare_active: false,
            diff_mode: DiffMode::Text,
            diff_formatted: true,
            diff_gen: 0,
            diff_loading: false,
            diff_error: None,
            diff_pair_meta: None,
            diff_text_result: None,
            diff_json_result: None,
            action_gen: 0,
            action_in_flight: false,
            settings_loading: false,
            settings_saving: false,
            list_scroll: UniformListScrollHandle::new(),
            detail_tree_scroll: UniformListScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
        }
    }
}

impl HistoryUiState {
    /// Сбрасывает состояние при переключении активного запроса, чтобы исключить показ чужой истории.
    pub fn reset_for_request(&mut self, request_id: Option<RequestId>) {
        self.loaded_for_request = request_id;
        self.list_gen = self.list_gen.wrapping_add(1);
        self.detail_gen = self.detail_gen.wrapping_add(1);
        self.diff_gen = self.diff_gen.wrapping_add(1);
        self.runs.clear();
        self.available_profiles.clear();
        self.profile_filter = None;
        self.loading_list = false;
        self.list_error = None;
        self.selected_run_id = None;
        self.selected_detail = None;
        self.loading_detail = false;
        self.detail_error = None;
        self.detail_slot = RequestResponseSlot::default();
        self.compare_left = None;
        self.compare_right = None;
        self.compare_active = false;
        self.diff_loading = false;
        self.diff_error = None;
        self.diff_pair_meta = None;
        self.diff_text_result = None;
        self.diff_json_result = None;
    }

    /// Возвращает число выбранных выполнений для сравнения (0, 1 или 2).
    pub fn selected_compare_count(&self) -> usize {
        usize::from(self.compare_left.is_some()) + usize::from(self.compare_right.is_some())
    }

    /// Переключает отметку выбора записи для сравнения (максимум 2 записи).
    pub fn toggle_compare_run(&mut self, id: HistoryRunId) {
        if self.compare_left.as_ref() == Some(&id) {
            self.compare_left = self.compare_right.take();
            return;
        }
        if self.compare_right.as_ref() == Some(&id) {
            self.compare_right = None;
            return;
        }
        if self.compare_left.is_none() {
            self.compare_left = Some(id);
        } else if self.compare_right.is_none() {
            self.compare_right = Some(id);
        } else {
            // Заменяем более старый выбор.
            self.compare_left = self.compare_right.take();
            self.compare_right = Some(id);
        }
    }
}

/// Отрисовывает переключатель `Response | History` для общей шапки панели.
pub fn render_pane_mode_toggle(
    colors: &SurfaceColors,
    mode: ResponsePaneMode,
    history_count: usize,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let hist_label = if history_count > 0 {
        format!("History ({history_count})")
    } else {
        "History".to_string()
    };

    div()
        .flex()
        .items_center()
        .p(px(2.0))
        .rounded(px(Metrics::RADIUS_MD))
        .bg(colors.editor_bg)
        .border_1()
        .border_color(colors.separator)
        .gap(px(2.0))
        .child(
            segmented_tab(
                "pane-tab-response",
                "Response",
                mode == ResponsePaneMode::Response,
                colors,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_response_pane_mode(ResponsePaneMode::Response, window, cx);
            })),
        )
        .child(
            segmented_tab(
                "pane-tab-history",
                hist_label,
                mode == ResponsePaneMode::History,
                colors,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_response_pane_mode(ResponsePaneMode::History, window, cx);
            })),
        )
}

/// Отрисовывает панель `History` (список, просмотр снимка или сравнение двух выполнений).
pub fn render_history_panel(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let body: gpui_kit::AnyElement = if ui.compare_active {
        render_compare_view(colors, ui, cx).into_any_element()
    } else {
        render_list_and_detail_view(colors, ui, cx).into_any_element()
    };

    div()
        .size_full()
        .bg(colors.app_bg)
        .flex()
        .flex_col()
        // Верхняя шапка с переключателем Response | History и кнопками управления.
        .child(
            div()
                .h(px(Metrics::PANEL_HEADER_H))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .bg(colors.panel_header_bg)
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .child(render_pane_mode_toggle(
                    colors,
                    ResponsePaneMode::History,
                    ui.runs.len(),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_1))
                        .when(!ui.compare_active, |el| {
                            let can_compare = ui.selected_compare_count() == 2;
                            el.child(
                                Button::new("hist-compare-btn")
                                    .primary()
                                    .h(px(Metrics::CONTROL_H))
                                    .disabled(!can_compare)
                                    .icon(LucideIcon::GitCompareArrows)
                                    .label(if can_compare {
                                        "Compare (2)"
                                    } else {
                                        "Compare"
                                    })
                                    .tooltip("Select two executions to compare")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_history_compare(cx);
                                    })),
                            )
                            .child(
                                icon_button(
                                    "hist-clear-btn",
                                    LucideIcon::Trash,
                                    "Clear history for this request",
                                )
                                .disabled(ui.runs.is_empty())
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.open_clear_request_history_modal(cx);
                                    },
                                )),
                            )
                        })
                        .child(
                            icon_button(
                                "hist-settings-btn",
                                LucideIcon::Settings2,
                                "History & Storage settings (Ctrl+,)",
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_history_settings_modal(window, cx);
                                },
                            )),
                        ),
                ),
        )
        .child(body)
}

fn render_list_and_detail_view(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let filter_bar = render_filter_bar(colors, ui, cx);
    let list_section: gpui_kit::AnyElement = if ui.loading_list && ui.runs.is_empty() {
        loading_state(
            "Loading history…",
            "Reading local metadata from SQLite.",
            colors,
        )
        .into_any_element()
    } else if let Some(err) = &ui.list_error {
        error_state("Failed to load history", err.clone(), colors).into_any_element()
    } else if ui.runs.is_empty() {
        empty_state(
            LucideIcon::CalendarClock,
            "No execution history",
            "Send this request or change the filter above to view past runs.",
            colors,
        )
        .into_any_element()
    } else {
        let rows = ui.runs.clone();
        let selected_id = ui.selected_run_id.clone();
        let cmp_left = ui.compare_left.clone();
        let cmp_right = ui.compare_right.clone();
        let colors_copy = *colors;
        let count = rows.len();
        let app_entity = cx.entity();

        uniform_list("history-runs-list", count, move |range, _window, _cx| {
            range
                .map(|ix| {
                    let run = &rows[ix];
                    let is_active = selected_id.as_ref() == Some(&run.id);
                    let is_cmp =
                        cmp_left.as_ref() == Some(&run.id) || cmp_right.as_ref() == Some(&run.id);
                    let badge_color = outcome_color(run.outcome, &colors_copy);
                    let rid_select = run.id.clone();
                    let rid_cmp = run.id.clone();
                    let rid_pin = run.id.clone();
                    let next_pinned = !run.pinned;
                    let a_sel = app_entity.clone();
                    let a_cmp = app_entity.clone();
                    let a_pin = app_entity.clone();

                    div()
                        .id(("hist-row", ix))
                        .h(px(Metrics::HISTORY_ROW_H))
                        .px(px(Metrics::SPACE_2))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(Metrics::SPACE_2))
                        .border_b_1()
                        .border_color(colors_copy.separator)
                        .border_l_2()
                        .border_color(if is_active {
                            colors_copy.accent
                        } else if is_cmp {
                            colors_copy.accent_text
                        } else {
                            colors_copy.separator
                        })
                        .bg(if is_active || is_cmp {
                            colors_copy.active_row
                        } else {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        })
                        .hover(|s| s.bg(colors_copy.hover_row))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            a_sel.update(cx, |this, cx| {
                                this.select_history_run(rid_select.clone(), cx);
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(Metrics::SPACE_2))
                                .min_w_0()
                                .child(
                                    // Увеличенная область нажатия 32×32 px вокруг флажка сравнения 18×18 px.
                                    div()
                                        .id(("hist-cmp-check", ix))
                                        .w(px(Metrics::ICON_BTN))
                                        .h(px(Metrics::ICON_BTN))
                                        .flex_none()
                                        .rounded(px(Metrics::RADIUS_MD))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(colors_copy.elevated_bg))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            a_cmp.update(cx, |this, cx| {
                                                this.toggle_history_compare_run(
                                                    rid_cmp.clone(),
                                                    cx,
                                                );
                                            });
                                        })
                                        .child(
                                            div()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(Metrics::RADIUS_SM))
                                                .border_1()
                                                .border_color(if is_cmp {
                                                    colors_copy.accent
                                                } else {
                                                    colors_copy.border
                                                })
                                                .bg(if is_cmp {
                                                    colors_copy.accent_soft
                                                } else {
                                                    colors_copy.editor_bg
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(is_cmp, |el| {
                                                    el.child(
                                                        Icon::new(IconName::Check)
                                                            .size(px(12.0))
                                                            .text_color(colors_copy.accent_text),
                                                    )
                                                }),
                                        ),
                                )
                                .child(status_badge(
                                    run.status_badge(),
                                    badge_color,
                                    outcome_icon(run.outcome),
                                ))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors_copy.text_primary)
                                        .truncate()
                                        .child(format_timestamp_utc(run.started_at_ms)),
                                )
                                .child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(Metrics::RADIUS_SM))
                                        .bg(colors_copy.elevated_bg)
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors_copy.text_secondary)
                                        .child(run.profile_name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(Metrics::SPACE_2))
                                .flex_none()
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors_copy.text_secondary)
                                        .child(format_duration_display(
                                            std::time::Duration::from_millis(run.duration_ms),
                                        )),
                                )
                                .child(
                                    div()
                                        .min_w(px(60.0))
                                        .text_right()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors_copy.text_muted)
                                        .child(format_byte_size(run.response_size as usize)),
                                )
                                .child(
                                    div()
                                        .id(("hist-pin-btn", ix))
                                        .w(px(Metrics::ICON_BTN))
                                        .h(px(Metrics::ICON_BTN))
                                        .rounded(px(Metrics::RADIUS_MD))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(colors_copy.elevated_bg))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            a_pin.update(cx, |this, cx| {
                                                this.set_history_run_pinned(
                                                    rid_pin.clone(),
                                                    next_pinned,
                                                    cx,
                                                );
                                            });
                                        })
                                        .child(
                                            Icon::new(LucideIcon::Pin)
                                                .size(px(Metrics::ICON_SM))
                                                .text_color(if run.pinned {
                                                    colors_copy.warning
                                                } else {
                                                    colors_copy.text_muted
                                                }),
                                        ),
                                ),
                        )
                })
                .collect()
        })
        .track_scroll(&ui.list_scroll)
        .size_full()
        .into_any_element()
    };

    if ui.selected_run_id.is_some() {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(render_selected_run_detail(colors, ui, cx))
            .into_any_element();
    }

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(filter_bar)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(list_section),
        )
        .into_any_element()
}

fn render_filter_bar(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let profile_label = match &ui.profile_filter {
        None => "All profiles".to_string(),
        Some(pid) => ui
            .available_profiles
            .iter()
            .find(|(id, _)| id == pid)
            .map(|(_, name)| format!("Profile: {name}"))
            .unwrap_or_else(|| "Profile".to_string()),
    };

    div()
        .h(px(Metrics::FILTER_BAR_H))
        .flex_none()
        .px(px(Metrics::SPACE_3))
        .bg(colors.sidebar_bg)
        .border_b_1()
        .border_color(colors.separator)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_2))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_1))
                .child(
                    segmented_tab("hist-f-all", "All", ui.filter == HistoryFilter::All, colors)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_history_filter(HistoryFilter::All, cx);
                        })),
                )
                .child(
                    segmented_tab(
                        "hist-f-success",
                        "Success",
                        ui.filter == HistoryFilter::Success,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_history_filter(HistoryFilter::Success, cx);
                    })),
                )
                .child(
                    segmented_tab(
                        "hist-f-errors",
                        "Errors",
                        ui.filter == HistoryFilter::Errors,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_history_filter(HistoryFilter::Errors, cx);
                    })),
                )
                .child(
                    segmented_tab(
                        "hist-f-pinned",
                        "Pinned",
                        ui.filter == HistoryFilter::Pinned,
                        colors,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_history_filter(HistoryFilter::Pinned, cx);
                    })),
                ),
        )
        .when(ui.available_profiles.len() > 1, |el| {
            el.child(
                Button::new("hist-profile-filter")
                    .secondary()
                    .h(px(Metrics::CONTROL_H))
                    .label(profile_label)
                    .tooltip("Cycle profile filter")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_history_profile_filter(cx);
                    })),
            )
        })
}

fn render_back_to_history_button(
    id: &'static str,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    Button::new(id)
        .secondary()
        .h(px(Metrics::CONTROL_H))
        .icon(LucideIcon::ArrowLeft)
        .label("Back to history")
        .tooltip("Return to execution history list (Esc)")
        .on_click(cx.listener(|this, _, _, cx| {
            this.back_to_history_list(cx);
        }))
}

fn render_selected_run_detail(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    if ui.loading_detail {
        return div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(32.0))
                    .flex_none()
                    .px(px(8.0))
                    .bg(colors.sidebar_bg)
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .child(render_back_to_history_button("hist-det-back-loading", cx)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("Loading saved execution…"),
            )
            .into_any_element();
    }
    if let Some(err) = &ui.detail_error {
        return div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(32.0))
                    .flex_none()
                    .px(px(8.0))
                    .bg(colors.sidebar_bg)
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .child(render_back_to_history_button("hist-det-back-error", cx)),
            )
            .child(
                div()
                    .p(px(12.0))
                    .text_xs()
                    .text_color(colors.danger)
                    .child(err.clone()),
            )
            .into_any_element();
    }
    let Some(detail) = &ui.selected_detail else {
        return div().size_full().into_any_element();
    };

    let run_id_pin = detail.meta.id.clone();
    let run_id_del = detail.meta.id.clone();
    let is_pinned = detail.meta.pinned;
    let banner_text = format!(
        "Historical snapshot — {} ({}) · {}",
        format_timestamp_utc(detail.meta.started_at_ms),
        detail.meta.profile_name,
        detail.meta.status_badge()
    );

    let sub_tab_btn = |id: &'static str,
                       label: &'static str,
                       target: HistoryDetailTab,
                       cx: &mut Context<super::app::CurlForgeApp>| {
        let active = ui.detail_sub_tab == target;
        div()
            .id(id)
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .text_xs()
            .bg(if active {
                colors.active_row
            } else {
                hsla(0.0, 0.0, 0.0, 0.0)
            })
            .text_color(if active {
                colors.text_primary
            } else {
                colors.text_muted
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_history_detail_tab(target, cx);
            }))
            .child(label)
    };

    let content: gpui_kit::AnyElement = match ui.detail_sub_tab {
        HistoryDetailTab::Response => render_history_response_body(colors, ui, detail, cx),
        HistoryDetailTab::Snapshot => render_history_snapshot_body(colors, detail),
    };

    div()
        .size_full()
        .flex()
        .flex_col()
        // Верхняя панель с кнопкой возврата к списку и явной меткой исторического снимка.
        .child(
            div()
                .min_h(px(Metrics::PANEL_HEADER_H))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .py(px(6.0))
                .bg(colors.warning_bg)
                .border_b_1()
                .border_color(colors.warning_border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_none()
                                .child(render_back_to_history_button("hist-det-back", cx)),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h(px(18.0))
                                .flex_none()
                                .bg(colors.warning_border),
                        )
                        .child(
                            Icon::new(LucideIcon::CalendarClock)
                                .size(px(Metrics::ICON_SM))
                                .text_color(colors.warning),
                        )
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.warning)
                                .truncate()
                                .child(banner_text),
                        )
                        .child(sub_tab_btn(
                            "hist-det-resp",
                            "Response",
                            HistoryDetailTab::Response,
                            cx,
                        ))
                        .child(sub_tab_btn(
                            "hist-det-snap",
                            "Snapshot",
                            HistoryDetailTab::Snapshot,
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_1))
                        .flex_none()
                        .child(
                            Button::new("hist-det-restore")
                                .secondary()
                                .h(px(Metrics::CONTROL_H))
                                .icon(LucideIcon::RotateCcw)
                                .label("Restore")
                                .tooltip("Restore snapshot parameters (does not auto-send)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.restore_selected_history_snapshot(window, cx);
                                })),
                        )
                        .child(
                            icon_button(
                                "hist-det-copy",
                                IconName::Copy,
                                "Copy saved response body",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_selected_history_body(cx);
                            })),
                        )
                        .child(
                            icon_button(
                                "hist-det-pin",
                                LucideIcon::Pin,
                                if is_pinned { "Unpin run" } else { "Pin run" },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set_history_run_pinned(run_id_pin.clone(), !is_pinned, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button("hist-det-del", LucideIcon::Trash, "Delete this run")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_history_run(run_id_del.clone(), cx);
                                })),
                        ),
                ),
        )
        .child(div().flex_1().min_h_0().overflow_hidden().child(content))
        .into_any_element()
}

fn render_history_response_body(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    detail: &HistoryRunDetail,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> gpui_kit::AnyElement {
    let view_tab = |id: &'static str,
                    label: &'static str,
                    target: ResponseViewMode,
                    cx: &mut Context<super::app::CurlForgeApp>| {
        let active = ui.detail_view_mode == target;
        div()
            .id(id)
            .px(px(6.0))
            .py(px(1.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .text_xs()
            .bg(if active {
                colors.active_row
            } else {
                hsla(0.0, 0.0, 0.0, 0.0)
            })
            .text_color(if active {
                colors.text_primary
            } else {
                colors.text_muted
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_history_detail_view_mode(target, cx);
            }))
            .child(label)
    };

    if detail.meta.status_code.is_none() {
        let msg =
            detail.meta.error_message.clone().unwrap_or_else(|| {
                "Execution failed before receiving an HTTP response.".to_string()
            });
        return div()
            .size_full()
            .p(px(12.0))
            .text_xs()
            .text_color(colors.danger)
            .child(msg)
            .into_any_element();
    }

    let body_content: gpui_kit::AnyElement = match ui.detail_view_mode {
        ResponseViewMode::Headers => {
            if detail.headers.is_empty() {
                div()
                    .p(px(12.0))
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("No headers stored.")
                    .into_any_element()
            } else {
                let mut col = div()
                    .id("hist-headers-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col();
                for (ix, h) in detail.headers.iter().enumerate() {
                    col = col.child(
                        div()
                            .id(("hist-hdr", ix))
                            .px(px(10.0))
                            .py(px(3.0))
                            .border_b_1()
                            .border_color(colors.border)
                            .flex()
                            .gap(px(10.0))
                            .text_xs()
                            .child(
                                div()
                                    .w(px(180.0))
                                    .flex_none()
                                    .text_color(colors.accent)
                                    .child(h.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(colors.text_primary)
                                    .child(h.value.clone()),
                            ),
                    );
                }
                col.into_any_element()
            }
        }
        ResponseViewMode::Tree => match &ui.detail_slot.tree {
            TreeState::Building => div()
                .p(px(12.0))
                .text_xs()
                .text_color(colors.text_muted)
                .child("Building tree…")
                .into_any_element(),
            TreeState::Unsupported(msg) => div()
                .p(px(12.0))
                .text_xs()
                .text_color(colors.text_muted)
                .child(msg.clone())
                .into_any_element(),
            TreeState::NotBuilt => div()
                .p(px(12.0))
                .text_xs()
                .text_color(colors.text_muted)
                .child("Preparing tree…")
                .into_any_element(),
            TreeState::Ready(tree) => {
                let rows = tree.visible_rows().to_vec();
                let colors_copy = *colors;
                let palette = SyntaxPalette::dark();
                let app_entity = cx.entity();
                uniform_list("hist-tree-list", rows.len(), move |range, _window, _cx| {
                    range
                        .map(|ix| {
                            let row = &rows[ix];
                            let indent = px((row.depth as f32) * 14.0 + 8.0);
                            let nid = row.node_id;
                            let val_copy = row.value_preview.clone();
                            let a_tree = app_entity.clone();
                            div()
                                .id(("hist-tree-row", ix))
                                .h(px(Metrics::RESPONSE_TREE_ROW_H))
                                .pl(indent)
                                .pr(px(Metrics::SPACE_2))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .hover(|s| s.bg(colors_copy.hover_row))
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    a_tree.update(cx, |this, cx| {
                                        if this.history_ui.detail_slot.tree_has_expandable(nid) {
                                            this.toggle_history_tree_node(nid, cx);
                                        } else {
                                            this.copy_text_value(val_copy.clone(), cx);
                                        }
                                    });
                                })
                                .child(
                                    div()
                                        .w(px(16.0))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(row.expandable, |el| {
                                            el.child(
                                                Icon::new(if row.expanded {
                                                    LucideIcon::ChevronDown
                                                } else {
                                                    LucideIcon::ChevronRight
                                                })
                                                .size(px(14.0))
                                                .text_color(colors_copy.text_secondary),
                                            )
                                        }),
                                )
                                .child(div().text_color(palette.json_key).child(row.label.clone()))
                                .child(
                                    div()
                                        .text_color(colors_copy.text_secondary)
                                        .truncate()
                                        .child(row.value_preview.clone()),
                                )
                        })
                        .collect()
                })
                .track_scroll(&ui.detail_tree_scroll)
                .size_full()
                .into_any_element()
            }
        },
        ResponseViewMode::Pretty => {
            if detail.body_missing {
                div()
                    .p(px(12.0))
                    .text_xs()
                    .text_color(colors.warning)
                    .child("Saved response body file is missing on disk.")
                    .into_any_element()
            } else if !detail.meta.has_body {
                div()
                    .p(px(12.0))
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("Response body was not saved (disabled when this run completed).")
                    .into_any_element()
            } else {
                match &ui.detail_slot.pretty {
                    PrettyState::Ready(payload) => render_scrollable_text(
                        colors,
                        "hist-pretty-scroll",
                        payload.warning.as_deref(),
                        &payload.text,
                    ),
                    _ => div()
                        .p(px(12.0))
                        .text_xs()
                        .text_color(colors.text_muted)
                        .child("Formatting response…")
                        .into_any_element(),
                }
            }
        }
        ResponseViewMode::Raw => {
            if let Some(bytes) = &detail.body {
                match std::str::from_utf8(bytes) {
                    Ok(text) => render_scrollable_text(colors, "hist-raw-scroll", None, text),
                    Err(_) => div()
                        .p(px(12.0))
                        .text_xs()
                        .text_color(colors.text_muted)
                        .child(format!("Binary response ({} bytes).", bytes.len()))
                        .into_any_element(),
                }
            } else {
                div()
                    .p(px(12.0))
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("No body bytes stored for this run.")
                    .into_any_element()
            }
        }
    };

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(26.0))
                .flex_none()
                .px(px(8.0))
                .bg(colors.panel_header_bg)
                .border_b_1()
                .border_color(colors.border)
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(view_tab(
                    "hist-v-pretty",
                    "Pretty",
                    ResponseViewMode::Pretty,
                    cx,
                ))
                .child(view_tab("hist-v-tree", "Tree", ResponseViewMode::Tree, cx))
                .child(view_tab("hist-v-raw", "Raw", ResponseViewMode::Raw, cx))
                .child(view_tab(
                    "hist-v-headers",
                    "Headers",
                    ResponseViewMode::Headers,
                    cx,
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(body_content),
        )
        .into_any_element()
}

fn render_scrollable_text(
    colors: &SurfaceColors,
    id: &'static str,
    warning: Option<&str>,
    text: &str,
) -> gpui_kit::AnyElement {
    let preview = if text.len() > 256 * 1024 {
        format!(
            "{}\n\n… [Preview truncated at 256 KiB; use Copy to copy the full saved response.]",
            &text[..text.floor_char_boundary(256 * 1024)]
        )
    } else {
        text.to_string()
    };
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .p(px(8.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when_some(warning, |el, w| {
            el.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x2a2314))
                    .text_xs()
                    .text_color(colors.warning)
                    .child(w.to_string()),
            )
        })
        .child(
            div()
                .text_xs()
                .text_color(colors.text_primary)
                .child(preview),
        )
        .into_any_element()
}

fn render_history_snapshot_body(
    colors: &SurfaceColors,
    detail: &HistoryRunDetail,
) -> gpui_kit::AnyElement {
    let mut el = div()
        .id("hist-snapshot-scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_secondary)
                .child("Template at execution time"),
        )
        .child(
            div()
                .p(px(8.0))
                .rounded(px(5.0))
                .bg(colors.editor_bg)
                .border_1()
                .border_color(colors.border)
                .text_xs()
                .text_color(colors.text_primary)
                .child(detail.template.clone()),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_secondary)
                .child("Variables snapshot"),
        );

    if detail.variables.is_empty() {
        el = el.child(
            div()
                .text_xs()
                .text_color(colors.text_muted)
                .child("No variables defined in this snapshot."),
        );
    } else {
        for var in &detail.variables {
            let value_label = if var.is_secret() {
                "Not saved (Secret — enter again when restoring)".to_string()
            } else {
                var.value.clone().unwrap_or_default()
            };
            el = el.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_xs()
                    .child(
                        div()
                            .w(px(130.0))
                            .flex_none()
                            .text_color(colors.accent)
                            .child(format!("{{{{{}}}}}", var.name)),
                    )
                    .child(
                        div()
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .bg(colors.elevated_bg)
                            .text_color(colors.text_muted)
                            .child(var.var_type.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(if var.is_secret() {
                                colors.warning
                            } else {
                                colors.text_primary
                            })
                            .child(value_label),
                    ),
            );
        }
    }
    el.into_any_element()
}

fn render_compare_view(
    colors: &SurfaceColors,
    ui: &HistoryUiState,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let pair_label = ui
        .diff_pair_meta
        .as_ref()
        .map(|(l, r)| {
            format!(
                "Before: {} ({})   →   After: {} ({})",
                format_timestamp_utc(l.started_at_ms),
                l.profile_name,
                format_timestamp_utc(r.started_at_ms),
                r.profile_name
            )
        })
        .unwrap_or_else(|| "Comparing two runs".to_string());

    let mode_btn = |id: &'static str,
                    label: &'static str,
                    target: DiffMode,
                    cx: &mut Context<super::app::CurlForgeApp>| {
        let active = ui.diff_mode == target;
        div()
            .id(id)
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .text_xs()
            .bg(if active {
                colors.active_row
            } else {
                hsla(0.0, 0.0, 0.0, 0.0)
            })
            .text_color(if active {
                colors.text_primary
            } else {
                colors.text_muted
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_diff_mode(target, cx);
            }))
            .child(label)
    };

    let content: gpui_kit::AnyElement = if ui.diff_loading {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(colors.text_muted)
            .child("Computing diff in background…")
            .into_any_element()
    } else if let Some(err) = &ui.diff_error {
        div()
            .flex_1()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_xs()
                    .text_color(colors.warning)
                    .child(err.clone()),
            )
            .when(ui.diff_mode == DiffMode::Json, |el| {
                el.child(
                    Button::new("diff-fallback-text")
                        .secondary()
                        .xsmall()
                        .label("Switch to Text Diff")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_diff_mode(DiffMode::Text, cx);
                        })),
                )
            })
            .into_any_element()
    } else {
        match ui.diff_mode {
            DiffMode::Text => render_text_diff_body(colors, ui),
            DiffMode::Json => render_json_diff_body(colors, ui),
        }
    };

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(Metrics::FILTER_BAR_H))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .bg(colors.sidebar_bg)
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .min_w_0()
                        .child(
                            Button::new("diff-back-btn")
                                .secondary()
                                .h(px(Metrics::CONTROL_H))
                                .icon(LucideIcon::ArrowLeft)
                                .label("Back to history")
                                .tooltip("Return to execution history list (Esc)")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_history_compare(cx);
                                })),
                        )
                        .child(mode_btn("diff-mode-text", "Text Diff", DiffMode::Text, cx))
                        .child(mode_btn("diff-mode-json", "JSON Diff", DiffMode::Json, cx))
                        .when(ui.diff_mode == DiffMode::Text, |el| {
                            el.child(
                                Button::new("diff-fmt-toggle")
                                    .secondary()
                                    .h(px(Metrics::CONTROL_H))
                                    .label(if ui.diff_formatted {
                                        "Formatted"
                                    } else {
                                        "Raw"
                                    })
                                    .tooltip("Toggle formatted vs raw comparison")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_diff_formatted(cx);
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.text_secondary)
                                .child(pair_label),
                        )
                        .child(
                            icon_button("diff-copy-btn", IconName::Copy, "Copy unified diff")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_active_diff(cx);
                                })),
                        ),
                ),
        )
        .child(div().flex_1().min_h_0().overflow_hidden().child(content))
}

fn render_text_diff_body(colors: &SurfaceColors, ui: &HistoryUiState) -> gpui_kit::AnyElement {
    let Some(result) = &ui.diff_text_result else {
        return div().into_any_element();
    };
    if result.is_identical {
        return div()
            .p(px(16.0))
            .text_xs()
            .text_color(colors.text_secondary)
            .child("The two responses are identical.")
            .into_any_element();
    }
    let lines = result.lines.clone();
    let colors_copy = *colors;
    let header_summary = format!(
        "+{} added   -{} removed{}",
        result.added_count,
        result.removed_count,
        if result.used_formatted {
            "   (formatted)"
        } else {
            "   (raw)"
        }
    );

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(colors.border)
                .text_xs()
                .text_color(colors.text_secondary)
                .child(header_summary),
        )
        .when_some(result.warning.clone(), |el, w| {
            el.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .bg(rgb(0x2a2314))
                    .text_xs()
                    .text_color(colors.warning)
                    .child(w),
            )
        })
        .child(
            div().flex_1().min_h_0().overflow_hidden().child(
                uniform_list("text-diff-list", lines.len(), move |range, _window, _cx| {
                    range
                        .map(|ix| {
                            let line = &lines[ix];
                            let (bg, prefix, fg) = match line.tag {
                                TextDiffTag::Equal => {
                                    (hsla(0.0, 0.0, 0.0, 0.0), " ", colors_copy.text_secondary)
                                }
                                TextDiffTag::Removed => {
                                    (colors_copy.diff_removed_bg, "-", colors_copy.text_primary)
                                }
                                TextDiffTag::Added => {
                                    (colors_copy.diff_added_bg, "+", colors_copy.text_primary)
                                }
                            };
                            let old_ln = line.old_line.map_or_else(String::new, |n| n.to_string());
                            let new_ln = line.new_line.map_or_else(String::new, |n| n.to_string());
                            div()
                                .id(("tdiff-row", ix))
                                .h(px(Metrics::DIFF_ROW_H))
                                .px(px(Metrics::SPACE_2))
                                .bg(bg)
                                .flex()
                                .items_center()
                                .gap(px(Metrics::SPACE_2))
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .child(
                                    div()
                                        .w(px(38.0))
                                        .flex_none()
                                        .text_right()
                                        .text_color(colors_copy.text_muted)
                                        .child(old_ln),
                                )
                                .child(
                                    div()
                                        .w(px(38.0))
                                        .flex_none()
                                        .text_right()
                                        .text_color(colors_copy.text_muted)
                                        .child(new_ln),
                                )
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex_none()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(fg)
                                        .child(prefix),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(fg)
                                        .child(line.text.clone()),
                                )
                        })
                        .collect()
                })
                .track_scroll(&ui.diff_scroll)
                .size_full(),
            ),
        )
        .into_any_element()
}

fn render_json_diff_body(colors: &SurfaceColors, ui: &HistoryUiState) -> gpui_kit::AnyElement {
    let Some(result) = &ui.diff_json_result else {
        return div().into_any_element();
    };
    if result.is_identical {
        return div()
            .p(px(16.0))
            .text_xs()
            .text_color(colors.text_secondary)
            .child("The two JSON documents are structurally identical.")
            .into_any_element();
    }
    let entries = result.entries.clone();
    let colors_copy = *colors;
    let summary = format!(
        "{} changed   +{} added   -{} removed",
        result.changed_count, result.added_count, result.removed_count
    );

    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(colors.border)
                .text_xs()
                .text_color(colors.text_secondary)
                .child(summary),
        )
        .child(
            div()
                .h(px(30.0))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .bg(colors.panel_header_bg)
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .text_size(px(Metrics::FONT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_secondary)
                .child(div().flex_1().min_w_0().child("Field path"))
                .child(div().w(px(120.0)).flex_none().text_right().child("Before"))
                .child(div().w(px(120.0)).flex_none().text_right().child("After"))
                .child(div().w(px(100.0)).flex_none().text_right().child("Delta"))
                .child(div().w(px(104.0)).flex_none().text_right().child("Change")),
        )
        .child(
            div().flex_1().min_h_0().overflow_hidden().child(
                uniform_list(
                    "json-diff-list",
                    entries.len(),
                    move |range, _window, _cx| {
                        range
                            .map(|ix| render_json_diff_row(ix, &entries[ix], &colors_copy))
                            .collect()
                    },
                )
                .track_scroll(&ui.diff_scroll)
                .size_full(),
            ),
        )
        .into_any_element()
}

fn render_json_diff_row(
    ix: usize,
    entry: &JsonDiffEntry,
    colors: &SurfaceColors,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    // Цвета отражают только тип/направление изменения без оценки «хорошо/плохо»,
    // а символы (`+`, `-`, `~`, `⇄`) гарантируют различимость без цвета.
    let (row_bg, marker, delta_text, change_text, accent) = match &entry.kind {
        JsonDiffKind::Added => (
            colors.diff_added_bg,
            "+",
            "—".to_string(),
            "+ Added".to_string(),
            colors.accent_text,
        ),
        JsonDiffKind::Removed => (
            colors.diff_removed_bg,
            "-",
            "—".to_string(),
            "- Removed".to_string(),
            colors.text_secondary,
        ),
        JsonDiffKind::Changed => (
            hsla(0.0, 0.0, 0.0, 0.0),
            "~",
            "—".to_string(),
            "~ Changed".to_string(),
            colors.text_secondary,
        ),
        JsonDiffKind::TypeChanged {
            before_type,
            after_type,
        } => (
            hsla(0.0, 0.0, 0.0, 0.0),
            "⇄",
            "—".to_string(),
            format!("{before_type} → {after_type}"),
            colors.warning,
        ),
        JsonDiffKind::NumericChanged {
            delta,
            percent,
            is_increase,
        } => {
            let color = match is_increase {
                Some(true) => colors.accent_text,
                Some(false) => colors.warning,
                None => colors.text_secondary,
            };
            let sym = match is_increase {
                Some(true) => "↑",
                Some(false) => "↓",
                None => "~",
            };
            (
                hsla(0.0, 0.0, 0.0, 0.0),
                sym,
                delta.clone().unwrap_or_else(|| "—".to_string()),
                percent.clone().unwrap_or_else(|| "—".to_string()),
                color,
            )
        }
    };

    div()
        .id(("jdiff-row", ix))
        .h(px(Metrics::JSON_DIFF_ROW_H))
        .px(px(Metrics::SPACE_3))
        .bg(row_bg)
        .border_b_1()
        .border_color(colors.separator)
        .flex()
        .items_center()
        .gap(px(Metrics::SPACE_2))
        .text_size(px(Metrics::FONT_SECONDARY))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(14.0))
                        .flex_none()
                        .font_weight(FontWeight::BOLD)
                        .text_color(accent)
                        .child(marker),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.text_primary)
                        .child(entry.path.clone()),
                ),
        )
        .child(
            div()
                .w(px(120.0))
                .flex_none()
                .truncate()
                .text_right()
                .text_color(colors.text_secondary)
                .child(entry.before.clone().unwrap_or_else(|| "—".to_string())),
        )
        .child(
            div()
                .w(px(120.0))
                .flex_none()
                .truncate()
                .text_right()
                .text_color(colors.text_primary)
                .child(entry.after.clone().unwrap_or_else(|| "—".to_string())),
        )
        .child(
            div()
                .w(px(100.0))
                .flex_none()
                .truncate()
                .text_right()
                .text_color(accent)
                .child(delta_text),
        )
        .child(
            div()
                .w(px(104.0))
                .flex_none()
                .truncate()
                .text_right()
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent)
                .child(change_text),
        )
}

fn outcome_icon(outcome: HistoryOutcome) -> Option<LucideIcon> {
    match outcome {
        HistoryOutcome::Success => Some(LucideIcon::Check),
        HistoryOutcome::HttpError => Some(LucideIcon::ShieldAlert),
        HistoryOutcome::NetworkError | HistoryOutcome::Timeout => Some(LucideIcon::Ban),
        HistoryOutcome::Cancelled => Some(LucideIcon::Square),
    }
}

fn outcome_color(outcome: HistoryOutcome, colors: &SurfaceColors) -> gpui_kit::Hsla {
    match outcome {
        HistoryOutcome::Success => colors.success,
        HistoryOutcome::HttpError => colors.warning,
        HistoryOutcome::NetworkError | HistoryOutcome::Timeout => colors.danger,
        HistoryOutcome::Cancelled => colors.text_muted,
    }
}
