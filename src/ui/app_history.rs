//! Обработчики панели истории, сравнения ответов, восстановления снимков и настроек хранения.
//!
//! Все операции с `StorageWorker` в интерактивных обработчиках Stage 4 выполняются асинхронно
//! через GPUI `Task` и `push_poll_task`, без блокирующего `recv_timeout()` в UI-потоке.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, FontWeight, InteractiveElement, ParentElement,
    StatefulInteractiveElement, Styled, Window,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
    },
    div, hsla,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::model::{
    CollectionId, RequestId, RequestSavePayload,
    diff::{DiffMode, compute_json_diff, compute_text_diff},
    format_byte_size,
    history::{
        CompletedHistoryRun, ExecutionSnapshot, HistoryCount, HistoryFilter, HistoryRunDetail,
        HistorySettings, HistoryStorageStats, SnapshotRestoreCompatibility,
        apply_snapshot_to_active_profile, check_snapshot_compatibility, now_unix_ms,
    },
    ids::HistoryRunId,
    unique_copy_name,
};

use super::app::{ActiveModal, CurlForgeApp};
use super::history_view::{HistoryDetailTab, ResponsePaneMode};
use super::response_view::{
    PrettyState, ResponseViewMode, TreeState, build_pretty_payload, build_tree_state,
};
use super::theme::SurfaceColors;

/// Сколько строк истории запрашивать за один раз для виртуального списка.
const HISTORY_PAGE_LIMIT: usize = 500;

/// Внутренняя модель окна подтверждения очистки истории.
pub(super) enum ClearHistoryScope {
    Request { request_id: RequestId, name: String },
    All,
}

impl CurlForgeApp {
    /// Переключает область ответа между `Response` и `History`, лениво загружая список записей.
    /// Повторный клик по вкладке `History (N)` возвращает из просмотра записи или сравнения к списку,
    /// сохраняя фильтры, выбранный профиль и позицию прокрутки.
    pub(super) fn set_response_pane_mode(
        &mut self,
        mode: ResponsePaneMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let already_history = self.history_ui.pane_mode == ResponsePaneMode::History;
        self.history_ui.pane_mode = mode;
        if mode == ResponsePaneMode::History {
            if already_history
                && (self.history_ui.selected_run_id.is_some() || self.history_ui.compare_active)
            {
                self.back_to_history_list(cx);
                return;
            }
            if !already_history {
                self.ensure_history_loaded_for_active(cx);
            }
        }
        cx.notify();
    }

    /// Возвращает пользователя из просмотра записи или режима сравнения к списку истории,
    /// не сбрасывая фильтры, профиль, список выполнений и позицию прокрутки.
    pub(super) fn back_to_history_list(&mut self, cx: &mut Context<Self>) {
        // Увеличиваем поколения, чтобы запоздавшие ответы не открыли снова закрытый снимок/diff.
        self.history_ui.detail_gen = self.history_ui.detail_gen.wrapping_add(1);
        self.history_ui.diff_gen = self.history_ui.diff_gen.wrapping_add(1);
        self.history_ui.selected_run_id = None;
        self.history_ui.selected_detail = None;
        self.history_ui.loading_detail = false;
        self.history_ui.detail_error = None;
        self.history_ui.detail_slot = Default::default();
        self.history_ui.compare_active = false;
        self.history_ui.diff_loading = false;
        self.history_ui.diff_error = None;
        cx.notify();
    }

    /// Перезагружает список истории, если открыт другой запрос или список ещё не загружался.
    pub(super) fn ensure_history_loaded_for_active(&mut self, cx: &mut Context<Self>) {
        let active_id = self.store.active_request_id().cloned();
        if self.history_ui.loaded_for_request != active_id {
            self.history_ui.reset_for_request(active_id.clone());
        }
        if let Some(req_id) = active_id {
            self.reload_history_list(req_id, cx);
        }
    }

    /// Асинхронно сохраняет завершённое выполнение в историю по `RequestId` из снимка.
    /// Ошибки записи истории не уничтожают полученный HTTP-ответ и не считаются HTTP-ошибкой.
    pub(super) fn record_history_run(&mut self, run: CompletedHistoryRun, cx: &mut Context<Self>) {
        let Some(worker) = &self.storage else {
            return;
        };
        let run_req_id = run.snapshot.request_id.clone();
        let rx = worker.save_history_run(run);
        let task = cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok(res)) => {
                        let _ = this.update(cx, |app, cx| {
                            if let Some(warn) = res.warning {
                                app.set_status(warn, cx);
                            }
                            if res.saved
                                && app.store.active_request_id() == Some(&run_req_id)
                                && app.history_ui.pane_mode == ResponsePaneMode::History
                            {
                                app.reload_history_list(run_req_id.clone(), cx);
                            }
                            cx.notify();
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update(cx, |app, cx| {
                            app.set_status(
                                format!(
                                    "Could not save execution to history ({err}). HTTP response is still shown."
                                ),
                                cx,
                            );
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(15))
                            .await;
                    }
                }
            }
        });
        self.push_poll_task(task);
    }

    /// Загружает метаданные истории (без тел ответов) для указанного запроса.
    pub(super) fn reload_history_list(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        let Some(worker) = &self.storage else {
            self.history_ui.list_error = Some("Local storage is not available.".to_string());
            return;
        };
        self.history_ui.loaded_for_request = Some(request_id.clone());
        self.history_ui.list_gen = self.history_ui.list_gen.wrapping_add(1);
        let expected_gen = self.history_ui.list_gen;
        self.history_ui.loading_list = true;
        self.history_ui.list_error = None;

        let filter = self.history_ui.filter;
        let profile_filter = self.history_ui.profile_filter.clone();
        let rx_runs = worker.list_history_runs(
            request_id.clone(),
            filter,
            profile_filter,
            HISTORY_PAGE_LIMIT,
            0,
        );
        let rx_profs = worker.list_history_profiles(request_id.clone());

        let task =
            cx.spawn(async move |this, cx| {
                let runs_res = loop {
                    match rx_runs.try_recv() {
                        Ok(r) => break Some(r),
                        Err(mpsc::TryRecvError::Disconnected) => break None,
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                };
                let profs_res = loop {
                    match rx_profs.try_recv() {
                        Ok(r) => break Some(r),
                        Err(mpsc::TryRecvError::Disconnected) => break None,
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                };
                let _ =
                    this.update(cx, |app, cx| {
                        if app.history_ui.list_gen != expected_gen
                            || app.history_ui.loaded_for_request.as_ref() != Some(&request_id)
                        {
                            return;
                        }
                        app.history_ui.loading_list = false;
                        if let Some(Ok(profs)) = profs_res {
                            app.history_ui.available_profiles = profs;
                        }
                        match runs_res {
                            Some(Ok(runs)) => {
                                app.history_ui.runs = runs;
                                if app.history_ui.compare_left.as_ref().is_some_and(|id| {
                                    !app.history_ui.runs.iter().any(|r| &r.id == id)
                                }) {
                                    app.history_ui.compare_left = None;
                                }
                                if app.history_ui.compare_right.as_ref().is_some_and(|id| {
                                    !app.history_ui.runs.iter().any(|r| &r.id == id)
                                }) {
                                    app.history_ui.compare_right = None;
                                }
                                if app.history_ui.selected_run_id.as_ref().is_some_and(|id| {
                                    !app.history_ui.runs.iter().any(|r| &r.id == id)
                                }) {
                                    app.history_ui.selected_run_id = None;
                                    app.history_ui.selected_detail = None;
                                }
                            }
                            Some(Err(err)) => {
                                app.history_ui.list_error =
                                    Some(format!("Failed to load history: {err}"));
                            }
                            None => {
                                app.history_ui.list_error =
                                    Some("Storage worker disconnected.".to_string());
                            }
                        }
                        cx.notify();
                    });
            });
        self.push_poll_task(task);
    }

    pub(super) fn set_history_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        if self.history_ui.filter == filter {
            return;
        }
        self.history_ui.filter = filter;
        if let Some(req_id) = self.store.active_request_id().cloned() {
            self.reload_history_list(req_id, cx);
        }
        cx.notify();
    }

    pub(super) fn cycle_history_profile_filter(&mut self, cx: &mut Context<Self>) {
        let profs = &self.history_ui.available_profiles;
        if profs.is_empty() {
            return;
        }
        self.history_ui.profile_filter = match &self.history_ui.profile_filter {
            None => Some(profs[0].0.clone()),
            Some(cur) => {
                let idx = profs.iter().position(|(id, _)| id == cur);
                match idx {
                    Some(i) if i + 1 < profs.len() => Some(profs[i + 1].0.clone()),
                    _ => None,
                }
            }
        };
        if let Some(req_id) = self.store.active_request_id().cloned() {
            self.reload_history_list(req_id, cx);
        }
        cx.notify();
    }

    /// Загружает тело и снимок одного выбранного выполнения (не трогая текущий редактор или профиль).
    pub(super) fn select_history_run(&mut self, run_id: HistoryRunId, cx: &mut Context<Self>) {
        let Some(worker) = &self.storage else {
            return;
        };
        self.history_ui.selected_run_id = Some(run_id.clone());
        self.history_ui.selected_detail = None;
        self.history_ui.loading_detail = true;
        self.history_ui.detail_error = None;
        self.history_ui.detail_slot = Default::default();
        self.history_ui.detail_gen = self.history_ui.detail_gen.wrapping_add(1);
        let expected_gen = self.history_ui.detail_gen;

        let rx = worker.load_history_run_detail(run_id);
        let task = cx.spawn(async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |app, cx| {
                if app.history_ui.detail_gen != expected_gen {
                    return;
                }
                app.history_ui.loading_detail = false;
                match res {
                    Some(Ok(detail)) => {
                        if let Some(resp) = detail.to_http_response() {
                            app.history_ui.detail_slot.set_response(resp);
                        }
                        app.history_ui.selected_detail = Some(detail);
                        app.ensure_history_detail_view_prepared(cx);
                    }
                    Some(Err(err)) => {
                        app.history_ui.detail_error =
                            Some(format!("Failed to load saved execution: {err}"));
                    }
                    None => {
                        app.history_ui.detail_error =
                            Some("Storage worker disconnected.".to_string());
                    }
                }
                cx.notify();
            });
        });
        self.push_poll_task(task);
        cx.notify();
    }

    pub(super) fn set_history_detail_tab(&mut self, tab: HistoryDetailTab, cx: &mut Context<Self>) {
        self.history_ui.detail_sub_tab = tab;
        cx.notify();
    }

    pub(super) fn set_history_detail_view_mode(
        &mut self,
        mode: ResponseViewMode,
        cx: &mut Context<Self>,
    ) {
        self.history_ui.detail_view_mode = mode;
        self.ensure_history_detail_view_prepared(cx);
        cx.notify();
    }

    fn ensure_history_detail_view_prepared(&mut self, cx: &mut Context<Self>) {
        let mode = self.history_ui.detail_view_mode;
        let expected_gen = self.history_ui.detail_gen;
        let Some(resp) = self.history_ui.detail_slot.response.clone() else {
            return;
        };
        let resp_gen = self.history_ui.detail_slot.response_gen;
        match mode {
            ResponseViewMode::Pretty
                if matches!(self.history_ui.detail_slot.pretty, PrettyState::NotBuilt) =>
            {
                self.history_ui.detail_slot.pretty = PrettyState::Building;
                let task = cx.spawn(async move |this, cx| {
                    let payload = cx
                        .background_executor()
                        .spawn(async move { build_pretty_payload(&resp) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if app.history_ui.detail_gen == expected_gen
                            && app.history_ui.detail_slot.response_gen == resp_gen
                        {
                            app.history_ui.detail_slot.pretty = PrettyState::Ready(payload);
                            cx.notify();
                        }
                    });
                });
                self.push_poll_task(task);
            }
            ResponseViewMode::Tree
                if matches!(self.history_ui.detail_slot.tree, TreeState::NotBuilt) =>
            {
                self.history_ui.detail_slot.tree = TreeState::Building;
                let task = cx.spawn(async move |this, cx| {
                    let tree = cx
                        .background_executor()
                        .spawn(async move { build_tree_state(&resp) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if app.history_ui.detail_gen == expected_gen
                            && app.history_ui.detail_slot.response_gen == resp_gen
                        {
                            app.history_ui.detail_slot.tree = tree;
                            cx.notify();
                        }
                    });
                });
                self.push_poll_task(task);
            }
            _ => {}
        }
    }

    pub(super) fn toggle_history_tree_node(&mut self, node_id: usize, cx: &mut Context<Self>) {
        if let TreeState::Ready(tree) = &mut self.history_ui.detail_slot.tree {
            tree.toggle(node_id);
            cx.notify();
        }
    }

    pub(super) fn copy_text_value(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status("Copied value to clipboard.", cx);
        cx.notify();
    }

    pub(super) fn copy_selected_history_body(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.history_ui.selected_detail else {
            return;
        };
        let content = if self.history_ui.detail_view_mode == ResponseViewMode::Headers {
            detail
                .headers
                .iter()
                .map(|h| format!("{}: {}", h.name, h.value))
                .collect::<Vec<_>>()
                .join("\n")
        } else if let Some(bytes) = &detail.body {
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        self.set_status("Copied saved response to clipboard.", cx);
        cx.notify();
    }

    pub(super) fn set_history_run_pinned(
        &mut self,
        run_id: HistoryRunId,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(worker) = &self.storage else {
            return;
        };
        let rx = worker.set_history_pinned(run_id.clone(), pinned);
        let req_id = self.store.active_request_id().cloned();
        let task = cx.spawn(async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |app, cx| {
                match res {
                    Some(Ok((pruned, warning))) => {
                        if let Some(detail) = &mut app.history_ui.selected_detail
                            && detail.meta.id == run_id
                        {
                            detail.meta.pinned = pinned;
                        }
                        if let Some(warn) = warning {
                            app.set_status(warn, cx);
                        } else if pruned > 0 {
                            app.set_status(
                                format!(
                                    "{}. Pruned {pruned} old unpinned run(s).",
                                    if pinned { "Run pinned" } else { "Run unpinned" }
                                ),
                                cx,
                            );
                        } else {
                            app.set_status(
                                if pinned {
                                    "Run pinned."
                                } else {
                                    "Run unpinned."
                                },
                                cx,
                            );
                        }
                        if let Some(rid) = req_id
                            && app.store.active_request_id() == Some(&rid)
                        {
                            app.reload_history_list(rid, cx);
                        }
                    }
                    Some(Err(err)) => {
                        app.set_status(format!("Failed to update pin: {err}"), cx);
                    }
                    None => {}
                }
                cx.notify();
            });
        });
        self.push_poll_task(task);
    }

    pub(super) fn delete_history_run(&mut self, run_id: HistoryRunId, cx: &mut Context<Self>) {
        let Some(worker) = &self.storage else {
            return;
        };
        let rx = worker.delete_history_run(run_id.clone());
        let req_id = self.store.active_request_id().cloned();
        let task = cx.spawn(async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |app, cx| {
                match res {
                    Some(Ok(())) => {
                        if app.history_ui.selected_run_id.as_ref() == Some(&run_id) {
                            app.history_ui.selected_run_id = None;
                            app.history_ui.selected_detail = None;
                        }
                        app.set_status("History run deleted.", cx);
                        if let Some(rid) = req_id
                            && app.store.active_request_id() == Some(&rid)
                        {
                            app.reload_history_list(rid, cx);
                        }
                    }
                    Some(Err(err)) => {
                        app.set_status(format!("Failed to delete history run: {err}"), cx);
                    }
                    None => {}
                }
                cx.notify();
            });
        });
        self.push_poll_task(task);
    }

    pub(super) fn toggle_history_compare_run(
        &mut self,
        run_id: HistoryRunId,
        cx: &mut Context<Self>,
    ) {
        self.history_ui.toggle_compare_run(run_id);
        cx.notify();
    }

    /// Загружает ТОЛЬКО два выбранных ответа и вычисляет diff вне UI-потока.
    pub(super) fn start_history_compare(&mut self, cx: &mut Context<Self>) {
        let (Some(id_a), Some(id_b)) = (
            self.history_ui.compare_left.clone(),
            self.history_ui.compare_right.clone(),
        ) else {
            return;
        };
        let time_a = self
            .history_ui
            .runs
            .iter()
            .find(|r| r.id == id_a)
            .map_or(0, |r| r.started_at_ms);
        let time_b = self
            .history_ui
            .runs
            .iter()
            .find(|r| r.id == id_b)
            .map_or(0, |r| r.started_at_ms);
        let (before_id, after_id) = if time_a <= time_b {
            (id_a, id_b)
        } else {
            (id_b, id_a)
        };
        self.history_ui.compare_active = true;
        self.run_history_diff(before_id, after_id, cx);
    }

    fn run_history_diff(
        &mut self,
        before_id: HistoryRunId,
        after_id: HistoryRunId,
        cx: &mut Context<Self>,
    ) {
        let Some(worker) = &self.storage else {
            return;
        };
        self.history_ui.diff_gen = self.history_ui.diff_gen.wrapping_add(1);
        let expected_gen = self.history_ui.diff_gen;
        self.history_ui.diff_loading = true;
        self.history_ui.diff_error = None;
        self.history_ui.diff_text_result = None;
        self.history_ui.diff_json_result = None;
        let mode = self.history_ui.diff_mode;
        let formatted = self.history_ui.diff_formatted;
        let rx = worker.load_history_pair(before_id, after_id);

        let task = cx.spawn(async move |this, cx| {
            let pair_res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            match pair_res {
                Some(Ok((left, right))) => {
                    let left_meta = left.meta.clone();
                    let right_meta = right.meta.clone();
                    let left_missing = left.body_missing || !left.meta.has_body;
                    let right_missing = right.body_missing || !right.meta.has_body;
                    let computed = cx
                        .background_executor()
                        .spawn(async move {
                            if left_missing || right_missing {
                                return Err(
                                    "One or both selected runs do not have a saved response body on disk."
                                        .to_string(),
                                );
                            }
                            let lb = left.body.unwrap_or_default();
                            let rb = right.body.unwrap_or_default();
                            match mode {
                                DiffMode::Text => compute_text_diff(
                                    &lb,
                                    left.content_type.as_deref(),
                                    &rb,
                                    right.content_type.as_deref(),
                                    formatted,
                                )
                                .map(|r| (Some(Arc::new(r)), None))
                                .map_err(|e| e.to_string()),
                                DiffMode::Json => compute_json_diff(&lb, &rb)
                                    .map(|r| (None, Some(Arc::new(r))))
                                    .map_err(|e| e.to_string()),
                            }
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if app.history_ui.diff_gen != expected_gen {
                            return;
                        }
                        app.history_ui.diff_loading = false;
                        app.history_ui.diff_pair_meta = Some((left_meta, right_meta));
                        match computed {
                            Ok((text_res, json_res)) => {
                                app.history_ui.diff_text_result = text_res;
                                app.history_ui.diff_json_result = json_res;
                            }
                            Err(err) => {
                                app.history_ui.diff_error = Some(err);
                            }
                        }
                        cx.notify();
                    });
                }
                Some(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.history_ui.diff_gen != expected_gen {
                            return;
                        }
                        app.history_ui.diff_loading = false;
                        app.history_ui.diff_error =
                            Some(format!("Failed to load selected runs: {err}"));
                        cx.notify();
                    });
                }
                None => {}
            }
        });
        self.push_poll_task(task);
        cx.notify();
    }

    pub(super) fn set_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        if self.history_ui.diff_mode == mode {
            return;
        }
        self.history_ui.diff_mode = mode;
        if self.history_ui.compare_active
            && let Some((left, right)) = &self.history_ui.diff_pair_meta
        {
            let lid = left.id.clone();
            let rid = right.id.clone();
            self.run_history_diff(lid, rid, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_diff_formatted(&mut self, cx: &mut Context<Self>) {
        self.history_ui.diff_formatted = !self.history_ui.diff_formatted;
        if self.history_ui.compare_active
            && self.history_ui.diff_mode == DiffMode::Text
            && let Some((left, right)) = &self.history_ui.diff_pair_meta
        {
            let lid = left.id.clone();
            let rid = right.id.clone();
            self.run_history_diff(lid, rid, cx);
        }
        cx.notify();
    }

    pub(super) fn close_history_compare(&mut self, cx: &mut Context<Self>) {
        self.history_ui.compare_active = false;
        self.history_ui.diff_gen = self.history_ui.diff_gen.wrapping_add(1);
        self.history_ui.diff_loading = false;
        cx.notify();
    }

    pub(super) fn copy_active_diff(&mut self, cx: &mut Context<Self>) {
        let text = match self.history_ui.diff_mode {
            DiffMode::Text => self
                .history_ui
                .diff_text_result
                .as_ref()
                .map(|r| r.unified.clone()),
            DiffMode::Json => self.history_ui.diff_json_result.as_ref().map(|r| {
                r.entries
                    .iter()
                    .map(|e| {
                        format!(
                            "{}\t{}\t{}\t{:?}",
                            e.path,
                            e.before.as_deref().unwrap_or("—"),
                            e.after.as_deref().unwrap_or("—"),
                            e.kind
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }),
        };
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.set_status("Copied diff to clipboard.", cx);
            cx.notify();
        }
    }

    /// Явное восстановление параметров исторического снимка (без автоматического запуска HTTP).
    /// Если в снимке есть секреты, спрашиваем пользователя: сохранить текущие (по умолчанию),
    /// очистить их или отменить восстановление.
    pub(super) fn restore_selected_history_snapshot(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.history_ui.selected_detail.clone() else {
            return;
        };
        let Some(active) = self.store.active_request() else {
            return;
        };
        match check_snapshot_compatibility(&detail, active) {
            SnapshotRestoreCompatibility::Compatible => {
                if detail.has_omitted_secrets() {
                    self.modal = Some(ActiveModal::ConfirmRestoreSecrets {
                        detail: Box::new(detail),
                    });
                    cx.notify();
                } else {
                    self.apply_restore_to_active_profile(&detail, false, window, cx);
                }
            }
            SnapshotRestoreCompatibility::Incompatible { reason } => {
                self.modal = Some(ActiveModal::ConfirmRestoreNewRequest {
                    detail: Box::new(detail),
                    reason,
                });
                cx.notify();
            }
        }
    }

    /// Применяет совместимый исторический снимок к активному профилю запроса.
    pub(super) fn apply_restore_to_active_profile(
        &mut self,
        detail: &HistoryRunDetail,
        clear_secrets: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(req) = self.store.active_request_mut() {
            apply_snapshot_to_active_profile(req, detail, clear_secrets);
        }
        self.modal = None;
        self.sync_variable_inputs(window, cx);
        self.refresh_resolved_editor(window, cx);
        self.schedule_request_autosave(cx);
        let msg = if detail.has_omitted_secrets() && clear_secrets {
            "Restored snapshot values and cleared active-profile secrets. Re-enter secrets before sending."
        } else if detail.has_omitted_secrets() {
            "Restored non-secret values and kept current secrets. Historical secret values were not saved."
        } else {
            "Restored snapshot values into the active profile. Request was not sent automatically."
        };
        self.set_status(msg, cx);
        cx.notify();
    }

    /// Асинхронно создаёт новый запрос из несовместимого исторического снимка
    /// (секреты всегда остаются пустыми и никогда не копируются из текущего запроса).
    pub(super) fn execute_restore_as_new_request(
        &mut self,
        detail: HistoryRunDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.history_ui.action_in_flight {
            return;
        }
        let existing: Vec<String> = self
            .store
            .requests_meta()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        let name = unique_copy_name(
            &format!("{} (restored)", detail.meta.request_name),
            &existing,
        );
        let new_req = detail.to_new_request_template(RequestId::new(), name);
        let has_secrets = detail.has_omitted_secrets();

        if let Some(worker) = &self.storage {
            self.history_ui.action_in_flight = true;
            self.history_ui.action_gen = self.history_ui.action_gen.wrapping_add(1);
            let expected_gen = self.history_ui.action_gen;
            let req_to_save = new_req.clone();
            let rx = worker.create_request(new_req.clone());
            self.modal = None;
            self.set_status("Creating restored request…", cx);
            let task = cx.spawn_in(window, async move |this, cx| {
                let res = loop {
                    match rx.try_recv() {
                        Ok(r) => break Some(r),
                        Err(mpsc::TryRecvError::Disconnected) => break None,
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                };
                let _ = this.update_in(cx, |app, window, cx| {
                    if app.history_ui.action_gen != expected_gen {
                        return;
                    }
                    app.history_ui.action_in_flight = false;
                    match res {
                        Some(Ok(())) => {
                            if let Some(w) = &app.storage {
                                let _ = w.save_request(RequestSavePayload::from_request(
                                    &req_to_save,
                                ));
                            }
                            let sort_order = app.store.requests_meta().len() as i64;
                            app.store
                                .requests_meta_mut()
                                .push(crate::model::RequestMeta {
                                    id: req_to_save.id.clone(),
                                    collection_id: None,
                                    name: req_to_save.name.clone(),
                                    sort_order,
                                    active_profile_id: Some(
                                        req_to_save.active_profile_id().clone(),
                                    ),
                                });
                            app.apply_active_request_to_ui(Some(req_to_save), false, window, cx);
                            app.set_status(
                                if has_secrets {
                                    "Restored snapshot into a new request. Re-enter Secret variables before sending."
                                } else {
                                    "Restored snapshot into a new request. Not sent automatically."
                                },
                                cx,
                            );
                        }
                        Some(Err(err)) => {
                            app.set_status(format!("Failed to restore snapshot: {err}"), cx);
                        }
                        None => {
                            app.set_status("Storage worker disconnected.".to_string(), cx);
                        }
                    }
                    cx.notify();
                });
            });
            self.push_poll_task(task);
            cx.notify();
            return;
        }

        let sort_order = self.store.requests_meta().len() as i64;
        self.store
            .requests_meta_mut()
            .push(crate::model::RequestMeta {
                id: new_req.id.clone(),
                collection_id: None,
                name: new_req.name.clone(),
                sort_order,
                active_profile_id: Some(new_req.active_profile_id().clone()),
            });
        self.apply_active_request_to_ui(Some(new_req), false, window, cx);
        self.set_status(
            if has_secrets {
                "Restored snapshot into a new request. Re-enter Secret variables before sending."
            } else {
                "Restored snapshot into a new request. Not sent automatically."
            },
            cx,
        );
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Подтверждение удаления запроса/коллекции и очистки истории (асинхронно)
    // -------------------------------------------------------------------------

    /// Асинхронно запрашивает количество записей истории перед удалением запроса.
    pub(super) fn request_delete_request(
        &mut self,
        id: RequestId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(worker) = &self.storage else {
            self.delete_request(id, window, cx);
            return;
        };
        if self.history_ui.action_in_flight {
            return;
        }
        self.history_ui.action_in_flight = true;
        self.history_ui.action_gen = self.history_ui.action_gen.wrapping_add(1);
        let expected_gen = self.history_ui.action_gen;
        let rx = worker.get_request_history_count(id.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update_in(cx, |app, window, cx| {
                if app.history_ui.action_gen != expected_gen {
                    return;
                }
                app.history_ui.action_in_flight = false;
                if app.deleted_request_ids.contains(&id)
                    || !app.store.requests_meta().iter().any(|r| r.id == id)
                {
                    return;
                }
                let count = match res {
                    Some(Ok(c)) => c,
                    _ => HistoryCount::default(),
                };
                if count.total == 0 {
                    app.delete_request(id, window, cx);
                    return;
                }
                let name = app
                    .store
                    .requests_meta()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| "request".to_string());
                app.modal = Some(ActiveModal::ConfirmDeleteRequest {
                    request_id: id,
                    name,
                    history_count: count,
                });
                cx.notify();
            });
        });
        self.push_poll_task(task);
    }

    /// Асинхронно запрашивает количество записей истории перед удалением непустой коллекции.
    pub(super) fn request_delete_collection_async(
        &mut self,
        id: CollectionId,
        name: String,
        subfolder_count: usize,
        request_count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(worker) = &self.storage else {
            self.modal = Some(ActiveModal::ConfirmDeleteCollection {
                collection_id: id,
                name,
                subfolder_count,
                request_count,
                history_count: HistoryCount::default(),
            });
            cx.notify();
            return;
        };
        if self.history_ui.action_in_flight {
            return;
        }
        self.history_ui.action_in_flight = true;
        self.history_ui.action_gen = self.history_ui.action_gen.wrapping_add(1);
        let expected_gen = self.history_ui.action_gen;
        let rx = worker.get_collection_history_count(id.clone());
        let task = cx.spawn(async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |app, cx| {
                if app.history_ui.action_gen != expected_gen {
                    return;
                }
                app.history_ui.action_in_flight = false;
                if app.store.collection(&id).is_none() {
                    return;
                }
                let history_count = match res {
                    Some(Ok(c)) => c,
                    _ => HistoryCount::default(),
                };
                app.modal = Some(ActiveModal::ConfirmDeleteCollection {
                    collection_id: id,
                    name,
                    subfolder_count,
                    request_count,
                    history_count,
                });
                cx.notify();
            });
        });
        self.push_poll_task(task);
    }

    pub(super) fn open_clear_request_history_modal(&mut self, cx: &mut Context<Self>) {
        let Some(req) = self.store.active_request() else {
            return;
        };
        self.modal = Some(ActiveModal::ConfirmClearHistory {
            scope: ClearHistoryScope::Request {
                request_id: req.id.clone(),
                name: req.name.clone(),
            },
            include_pinned: false,
        });
        cx.notify();
    }

    pub(super) fn open_clear_all_history_modal(&mut self, cx: &mut Context<Self>) {
        self.modal = Some(ActiveModal::ConfirmClearHistory {
            scope: ClearHistoryScope::All,
            include_pinned: false,
        });
        cx.notify();
    }

    /// Асинхронно очищает историю одного запроса или всю историю без блокировки UI.
    pub(super) fn execute_clear_history(
        &mut self,
        scope: ClearHistoryScope,
        include_pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(worker) = &self.storage else {
            self.close_modal(window, cx);
            return;
        };
        if self.history_ui.action_in_flight {
            return;
        }
        self.history_ui.action_in_flight = true;
        self.history_ui.action_gen = self.history_ui.action_gen.wrapping_add(1);
        let expected_gen = self.history_ui.action_gen;
        let scope_req_id = match &scope {
            ClearHistoryScope::Request { request_id, .. } => Some(request_id.clone()),
            ClearHistoryScope::All => None,
        };
        let rx = match &scope {
            ClearHistoryScope::Request { request_id, .. } => {
                worker.clear_request_history(request_id.clone(), include_pinned)
            }
            ClearHistoryScope::All => worker.clear_all_history(include_pinned),
        };
        self.close_modal(window, cx);
        self.set_status("Clearing history…", cx);
        let task = cx.spawn(async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update(cx, |app, cx| {
                if app.history_ui.action_gen != expected_gen {
                    return;
                }
                app.history_ui.action_in_flight = false;
                match res {
                    Some(Ok(deleted)) => {
                        let affected_active = scope_req_id.is_none()
                            || app.store.active_request_id() == scope_req_id.as_ref();
                        if affected_active {
                            app.history_ui.selected_run_id = None;
                            app.history_ui.selected_detail = None;
                            app.history_ui.compare_active = false;
                            if let Some(rid) = app.store.active_request_id().cloned() {
                                app.reload_history_list(rid, cx);
                            }
                        }
                        app.set_status(format!("Deleted {deleted} history run(s)."), cx);
                    }
                    Some(Err(err)) => {
                        app.set_status(format!("Failed to clear history: {err}"), cx);
                    }
                    None => {
                        app.set_status("Storage worker disconnected.".to_string(), cx);
                    }
                }
                cx.notify();
            });
        });
        self.push_poll_task(task);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Настройки History & Storage (асинхронная загрузка и сохранение)
    // -------------------------------------------------------------------------

    pub(super) fn open_history_settings_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.history_ui.settings_loading {
            return;
        }
        let Some(worker) = &self.storage else {
            self.show_history_settings_modal(
                HistorySettings::default(),
                HistoryStorageStats::default(),
                window,
                cx,
            );
            return;
        };
        self.history_ui.settings_loading = true;
        let rx = worker.load_history_settings();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update_in(cx, |app, window, cx| {
                app.history_ui.settings_loading = false;
                match res {
                    Some(Ok((settings, stats))) => {
                        app.show_history_settings_modal(settings, stats, window, cx);
                    }
                    Some(Err(err)) => {
                        app.set_status(format!("Failed to load history settings: {err}"), cx);
                        cx.notify();
                    }
                    None => {
                        app.set_status("Storage worker disconnected.".to_string(), cx);
                        cx.notify();
                    }
                }
            });
        });
        self.push_poll_task(task);
    }

    fn show_history_settings_modal(
        &mut self,
        settings: HistorySettings,
        stats: HistoryStorageStats,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let days_str = settings
            .max_age_days
            .map(|v| v.to_string())
            .unwrap_or_default();
        let runs_str = settings
            .max_runs_per_request
            .map(|v| v.to_string())
            .unwrap_or_default();
        let mib_str = settings
            .max_total_bytes
            .map(|b| (b / (1024 * 1024)).max(1).to_string())
            .unwrap_or_default();

        let max_age_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Disabled");
            s.set_value(days_str, window, cx);
            s
        });
        let max_runs_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Disabled");
            s.set_value(runs_str, window, cx);
            s
        });
        let max_mib_input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Disabled");
            s.set_value(mib_str, window, cx);
            s
        });

        self.modal = Some(ActiveModal::HistorySettings {
            enabled: settings.enabled,
            save_bodies: settings.save_bodies,
            max_age_input,
            max_runs_input,
            max_mib_input,
            stats,
            error: None,
            saving: false,
        });
        cx.notify();
    }

    pub(super) fn submit_history_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_ui.settings_saving {
            return;
        }
        let parse_opt_u32 = |raw: &str, label: &str| -> Result<Option<u32>, String> {
            let t = raw.trim();
            if t.is_empty() {
                return Ok(None);
            }
            let v = t
                .parse::<u32>()
                .map_err(|_| format!("{label} must be a positive integer or empty to disable."))?;
            if v == 0 {
                return Err(format!("{label} must be at least 1 or empty to disable."));
            }
            Ok(Some(v))
        };

        let parsed = match &self.modal {
            Some(ActiveModal::HistorySettings {
                enabled,
                save_bodies,
                max_age_input,
                max_runs_input,
                max_mib_input,
                ..
            }) => {
                let d_raw = max_age_input.read(cx).value().to_string();
                let r_raw = max_runs_input.read(cx).value().to_string();
                let m_raw = max_mib_input.read(cx).value().to_string();
                (
                    *enabled,
                    *save_bodies,
                    parse_opt_u32(&d_raw, "Max age (days)"),
                    parse_opt_u32(&r_raw, "Max runs per request"),
                    parse_opt_u32(&m_raw, "Max total size (MiB)"),
                )
            }
            _ => return,
        };

        let (enabled, save_bodies, days_res, runs_res, mib_res) = parsed;
        let max_age_days = match days_res {
            Ok(v) => v,
            Err(e) => return self.set_history_settings_error(e, cx),
        };
        let max_runs_per_request = match runs_res {
            Ok(v) => v,
            Err(e) => return self.set_history_settings_error(e, cx),
        };
        let max_total_bytes = match mib_res {
            Ok(v) => v.map(|m| u64::from(m) * 1024 * 1024),
            Err(e) => return self.set_history_settings_error(e, cx),
        };

        let new_settings = HistorySettings {
            enabled,
            save_bodies,
            max_age_days,
            max_runs_per_request,
            max_total_bytes,
        };

        let Some(worker) = &self.storage else {
            self.close_modal(window, cx);
            return;
        };

        self.history_ui.settings_saving = true;
        if let Some(ActiveModal::HistorySettings { saving, error, .. }) = &mut self.modal {
            *saving = true;
            *error = None;
        }
        let rx = worker.save_history_settings(new_settings);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = loop {
                match rx.try_recv() {
                    Ok(r) => break Some(r),
                    Err(mpsc::TryRecvError::Disconnected) => break None,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            };
            let _ = this.update_in(cx, |app, window, cx| {
                app.history_ui.settings_saving = false;
                if let Some(ActiveModal::HistorySettings { saving, .. }) = &mut app.modal {
                    *saving = false;
                }
                match res {
                    Some(Ok((pruned, warning, _stats))) => {
                        if let Some(w) = warning {
                            app.set_status(w, cx);
                        } else if pruned > 0 {
                            app.set_status(
                                format!(
                                    "History settings saved. Pruned {pruned} old unpinned run(s)."
                                ),
                                cx,
                            );
                        } else {
                            app.set_status("History settings saved.", cx);
                        }
                        if matches!(app.modal, Some(ActiveModal::HistorySettings { .. })) {
                            app.close_modal(window, cx);
                        }
                        if let Some(rid) = app.store.active_request_id().cloned()
                            && app.history_ui.pane_mode == ResponsePaneMode::History
                        {
                            app.reload_history_list(rid, cx);
                        }
                    }
                    Some(Err(err)) => {
                        app.set_history_settings_error(format!("Save failed: {err}"), cx);
                    }
                    None => {
                        app.set_history_settings_error(
                            "Storage worker disconnected.".to_string(),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self.push_poll_task(task);
        cx.notify();
    }

    fn set_history_settings_error(&mut self, msg: String, cx: &mut Context<Self>) {
        if let Some(ActiveModal::HistorySettings { error, .. }) = &mut self.modal {
            *error = Some(msg);
        }
        cx.notify();
    }

    /// Вспомогательный конструктор снимка для `send_active_request`.
    pub(super) fn capture_execution_snapshot(&self) -> Option<ExecutionSnapshot> {
        self.store
            .active_request()
            .map(|req| ExecutionSnapshot::from_request(req, now_unix_ms()))
    }
}

/// Рендерит компактное модальное окно `History & Storage` настроек.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_history_settings_modal(
    colors: &SurfaceColors,
    enabled: bool,
    save_bodies: bool,
    max_age_input: &gpui_kit::Entity<InputState>,
    max_runs_input: &gpui_kit::Entity<InputState>,
    max_mib_input: &gpui_kit::Entity<InputState>,
    stats: HistoryStorageStats,
    error: Option<String>,
    saving: bool,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Div {
    type ToggleAction = Box<dyn Fn(&mut CurlForgeApp, &mut Context<CurlForgeApp>)>;
    let toggle_row =
        |id: &'static str, label: &'static str, active: bool, on_toggle: ToggleAction| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_toggle(this, cx);
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(if active { colors.accent } else { colors.border })
                        .bg(if active {
                            colors.accent_soft
                        } else {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(active, |el| {
                            el.child(
                                Icon::new(gpui_kit::component::IconName::Check)
                                    .size(px(10.0))
                                    .text_color(colors.accent),
                            )
                        }),
                )
                .child(div().text_xs().text_color(colors.text_primary).child(label))
        };

    div()
        .w(px(440.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child("History & Storage"),
        )
        .child(toggle_row(
            "hs-toggle-enabled",
            "Save execution history locally",
            enabled,
            Box::new(|app, cx| {
                if let Some(ActiveModal::HistorySettings {
                    enabled: cur_enabled,
                    ..
                }) = &mut app.modal
                {
                    *cur_enabled = !*cur_enabled;
                }
                cx.notify();
            }),
        ))
        .child(toggle_row(
            "hs-toggle-bodies",
            "Save response bodies to disk (raw bytes)",
            save_bodies,
            Box::new(|app, cx| {
                if let Some(ActiveModal::HistorySettings {
                    save_bodies: cur_save_bodies,
                    ..
                }) = &mut app.modal
                {
                    *cur_save_bodies = !*cur_save_bodies;
                }
                cx.notify();
            }),
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(field_row(colors, "Max age (days, empty = off)", max_age_input))
                .child(field_row(
                    colors,
                    "Max runs / request (empty = off)",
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
                .p(px(8.0))
                .rounded(px(5.0))
                .bg(colors.editor_bg)
                .border_1()
                .border_color(colors.border)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div().text_xs().text_color(colors.text_secondary).child(format!(
                        "Logical usage: {} across {} run(s) ({} pinned). Does not measure SQLite file overhead.",
                        format_byte_size(stats.logical_bytes as usize),
                        stats.total_runs,
                        stats.pinned_runs
                    )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.warning)
                        .child("Privacy note: History files are stored locally unencrypted (mode 0600). Secret variable values and known secret tokens in metadata/URLs are excluded, while raw response bodies, templates, and plain variables are saved as-is."),
                ),
        )
        .when_some(error, |el, msg| {
            el.child(div().text_xs().text_color(colors.danger).child(msg))
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    Button::new("hs-clear-all")
                        .danger()
                        .ghost()
                        .xsmall()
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
                        .gap(px(6.0))
                        .child(
                            Button::new("hs-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("hs-save")
                                .primary()
                                .small()
                                .disabled(saving)
                                .label(if saving { "Saving…" } else { "Save" })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_history_settings(window, cx);
                                })),
                        ),
                ),
        )
}

fn field_row(
    colors: &SurfaceColors,
    label: &'static str,
    input: &gpui_kit::Entity<InputState>,
) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .text_xs()
                .text_color(colors.text_secondary)
                .child(label),
        )
        .child(div().w(px(110.0)).child(Input::new(input).small()))
}

/// Рендерит окно выбора судьбы секретов при восстановлении совместимого снимка.
pub(super) fn render_confirm_restore_secrets_modal(
    colors: &SurfaceColors,
    detail: HistoryRunDetail,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Div {
    let detail_keep = detail.clone();
    let detail_clear = detail;
    div()
        .w(px(430.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child("Restore snapshot with Secret variables"),
        )
        .child(
            div()
                .text_xs()
                .text_color(colors.text_secondary)
                .child("Historical Secret values are not stored in history. Non-secret parameters will be restored into the active profile. Choose how to handle current Secret variables:"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("restore-sec-cancel")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                )
                .child(
                    Button::new("restore-sec-clear")
                        .danger()
                        .small()
                        .label("Clear secrets")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_restore_to_active_profile(&detail_clear, true, window, cx);
                        })),
                )
                .child(
                    Button::new("restore-sec-keep")
                        .primary()
                        .small()
                        .label("Keep current secrets")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_restore_to_active_profile(&detail_keep, false, window, cx);
                        })),
                ),
        )
}

/// Рендерит окно подтверждения удаления запроса с предупреждением об истории.
pub(super) fn render_confirm_delete_request_modal(
    colors: &SurfaceColors,
    request_id: RequestId,
    name: &str,
    history_count: HistoryCount,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Div {
    let pin_note = if history_count.pinned > 0 {
        format!(" (including {} pinned)", history_count.pinned)
    } else {
        String::new()
    };
    div()
        .w(px(400.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child(format!("Delete request '{name}'?")),
        )
        .child(
            div()
                .text_xs()
                .text_color(colors.text_secondary)
                .child(format!(
                    "This will permanently delete the request, its profiles, secrets, and {} saved execution history run(s){pin_note}.",
                    history_count.total
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("del-req-cancel")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                )
                .child(
                    Button::new("del-req-confirm")
                        .danger()
                        .small()
                        .label("Delete")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_request(request_id.clone(), window, cx);
                        })),
                ),
        )
}

/// Рендерит окно подтверждения массовой очистки истории с флагом `Include pinned`.
pub(super) fn render_confirm_clear_history_modal(
    colors: &SurfaceColors,
    scope_title: String,
    include_pinned: bool,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Div {
    div()
        .w(px(400.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child(scope_title),
        )
        .child(
            div()
                .text_xs()
                .text_color(colors.text_secondary)
                .child("Pinned runs are kept by default unless you enable the option below."),
        )
        .child(
            div()
                .id("clear-hist-include-pinned")
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(ActiveModal::ConfirmClearHistory { include_pinned, .. }) =
                        &mut this.modal
                    {
                        *include_pinned = !*include_pinned;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(if include_pinned {
                            colors.danger
                        } else {
                            colors.border
                        })
                        .bg(if include_pinned {
                            rgb(0x3a1c20).into()
                        } else {
                            hsla(0.0, 0.0, 0.0, 0.0)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(include_pinned, |el| {
                            el.child(
                                Icon::new(gpui_kit::component::IconName::Check)
                                    .size(px(10.0))
                                    .text_color(colors.danger),
                            )
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.text_primary)
                        .child("Also delete pinned runs"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("clear-hist-cancel")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                )
                .child(
                    Button::new("clear-hist-confirm")
                        .danger()
                        .small()
                        .label("Clear history")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(ActiveModal::ConfirmClearHistory {
                                scope,
                                include_pinned,
                            }) = this.modal.take()
                            {
                                this.execute_clear_history(scope, include_pinned, window, cx);
                            }
                        })),
                ),
        )
}

/// Рендерит окно предложения создать новый запрос из несовместимого исторического снимка.
pub(super) fn render_confirm_restore_new_request_modal(
    colors: &SurfaceColors,
    detail: HistoryRunDetail,
    reason: String,
    cx: &mut Context<CurlForgeApp>,
) -> gpui_kit::Div {
    div()
        .w(px(420.0))
        .p(px(16.0))
        .rounded(px(10.0))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child("Snapshot is incompatible with current request"),
        )
        .child(
            div()
                .text_xs()
                .text_color(colors.text_secondary)
                .child(format!(
                    "{reason} You can restore it into a new request instead. Secret values will stay empty and it will not run automatically."
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .child(
                    Button::new("restore-new-cancel")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                )
                .child(
                    Button::new("restore-new-confirm")
                        .primary()
                        .small()
                        .label("Restore as new request")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.execute_restore_as_new_request(detail.clone(), window, cx);
                        })),
                ),
        )
}
