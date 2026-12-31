//! Навигация, палитра команд, быстрый поиск, управление фокусом, стек `Escape`
//! и временные уведомления (Toast).

use std::time::Duration;

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, Focusable, Subscription, Window,
    component::input::{InputEvent, InputState},
};

use crate::model::{RequestId, ResponseLayoutMode};

use super::app::{ActiveModal, CurlForgeApp, WorkspaceViewMode};
use super::commands::{
    CommandCandidate, CommandContext, CommandId, QuickSearchItem, filter_commands, filter_requests,
};
use super::components::ToastKind;
use super::history_view::ResponsePaneMode;
use super::settings_view::SettingsTab;

/// Верхний временный оверлей навигации (`Ctrl+P` или `Ctrl+Shift+P`).
pub(super) enum ActiveOverlay {
    QuickSearch {
        input: Entity<InputState>,
        selected_idx: usize,
        _sub: Subscription,
    },
    CommandPalette {
        input: Entity<InputState>,
        selected_idx: usize,
        _sub: Subscription,
    },
}

/// Уведомление Toast с явным признаком автоскрытия (ошибки не исчезают сами).
#[derive(Debug, Clone)]
pub(super) struct ToastNotice {
    pub kind: ToastKind,
    pub message: String,
}

impl CurlForgeApp {
    /// Сохраняет текущий фокус перед открытием диалога или оверлея, чтобы вернуть его при закрытии.
    pub(super) fn capture_focus_before_overlay(&mut self, window: &Window, cx: &gpui_kit::App) {
        if self.modal.is_none() && self.overlay.is_none() {
            self.last_focus_before_overlay = window.focused(cx);
        }
    }

    /// Возвращает фокус на элемент, открывший диалог/оверлей (или в активный редактор).
    pub(super) fn restore_focus_after_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.last_focus_before_overlay.take() {
            prev.focus(window, cx);
            return;
        }
        self.focus_active_editor(window, cx);
    }

    /// Устанавливает фокус в текущий редактор (Template или Resolved).
    pub(super) fn focus_active_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.active_request().is_none() {
            self.focus_handle.focus(window, cx);
            return;
        }
        match self.view_mode {
            WorkspaceViewMode::Template => self
                .template_editor
                .update(cx, |state, cx| state.focus(window, cx)),
            WorkspaceViewMode::Resolved => self
                .resolved_editor
                .update(cx, |state, cx| state.focus(window, cx)),
        }
    }

    /// Возвращает `true`, если открыт модальный диалог или верхний оверлей поиска/команд.
    pub(super) fn has_blocking_layer(&self) -> bool {
        self.modal.is_some() || self.overlay.is_some()
    }

    /// Показывает уведомление в углу экрана. Ошибки остаются видимыми до закрытия пользователем.
    pub(super) fn show_toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let msg = message.into();
        self.toast = Some(ToastNotice {
            kind,
            message: msg.clone(),
        });
        if matches!(kind, ToastKind::Error) {
            self._toast_reset_task = None;
            return;
        }
        let duration = match kind {
            ToastKind::Warning => Duration::from_secs(6),
            _ => Duration::from_millis(3200),
        };
        self._toast_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast.as_ref().is_some_and(|t| t.message == msg) {
                    app.toast = None;
                    cx.notify();
                }
            });
        }));
    }

    /// Скрывает текущее уведомление Toast.
    pub(super) fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        self._toast_reset_task = None;
        cx.notify();
    }

    /// Последовательно закрывает ТОЛЬКО самый верхний временный элемент на `Escape`.
    /// Никогда не закрывает главное окно, не подтверждает удаление и не отменяет HTTP-запрос.
    pub(super) fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // 0. Активное перетаскивание в дереве запросов.
        if self.cancel_tree_drag(window, cx) {
            return true;
        }
        // 1. Оверлей быстрого поиска / палитры команд.
        if self.overlay.is_some() {
            self.close_overlay(window, cx);
            return true;
        }
        // 2. Модальный диалог / настройки.
        if self.modal.is_some() {
            if matches!(self.modal, Some(ActiveModal::ConfirmUnsavedClose { .. })) {
                self.cancel_close(window, cx);
            } else {
                self.close_modal(window, cx);
            }
            return true;
        }
        // 3. Панель поиска внутри активного редактора запроса или ответа.
        if self.close_active_editor_search(cx) {
            return true;
        }
        // 4. Вложенные экраны истории (Comparison / Detail) -> возврат к списку с сохранением фильтров.
        if self.history_ui.pane_mode == ResponsePaneMode::History
            && (self.history_ui.compare_active || self.history_ui.selected_run_id.is_some())
        {
            self.back_to_history_list(cx);
            return true;
        }
        false
    }

    /// Закрывает открытую строку поиска в любом из редакторов, возвращая `true`, если она была открыта.
    fn close_active_editor_search(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        for editor in [
            &self.template_editor,
            &self.resolved_editor,
            &self.response_ui.pretty_editor,
            &self.response_ui.raw_editor,
        ] {
            if editor.read(cx).search_session().is_active() {
                editor.update(cx, |s, cx| s.close_search(cx));
                closed = true;
            }
        }
        if closed {
            cx.notify();
        }
        closed
    }

    // -------------------------------------------------------------------------
    // Быстрый поиск запросов (Ctrl+P) и палитра команд (Ctrl+Shift+P)
    // -------------------------------------------------------------------------

    pub(super) fn open_quick_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.capture_focus_before_overlay(window, cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search requests by name or collection…")
        });
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveOverlay::QuickSearch { selected_idx, .. }) = &mut this.overlay
            {
                *selected_idx = 0;
                cx.notify();
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.overlay = Some(ActiveOverlay::QuickSearch {
            input,
            selected_idx: 0,
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.capture_focus_before_overlay(window, cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Type a command…"));
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveOverlay::CommandPalette { selected_idx, .. }) = &mut this.overlay
            {
                *selected_idx = 0;
                cx.notify();
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.overlay = Some(ActiveOverlay::CommandPalette {
            input,
            selected_idx: 0,
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.restore_focus_after_overlay(window, cx);
        cx.notify();
    }

    pub(super) fn current_quick_search_items(&self, cx: &gpui_kit::App) -> Vec<QuickSearchItem> {
        let query = match &self.overlay {
            Some(ActiveOverlay::QuickSearch { input, .. }) => input.read(cx).value().to_string(),
            _ => return Vec::new(),
        };
        filter_requests(&query, self.store.collections(), self.store.requests_meta())
    }

    pub(super) fn current_command_context(&self, cx: &gpui_kit::App) -> CommandContext {
        let active = self.store.active_request();
        let has_selection = !self.template_editor.read(cx).selected_range().is_empty();
        let can_copy_resolved = active.is_some_and(|r| r.validate_resolved().can_copy());
        let secrets_loading =
            active.is_some_and(|r| r.active_profile_has_unloaded_referenced_secrets());
        CommandContext {
            has_active_request: active.is_some(),
            is_request_running: self.active_execution.is_some(),
            is_template_mode: self.view_mode == WorkspaceViewMode::Template,
            has_selection,
            can_copy_resolved,
            secrets_loading,
        }
    }

    pub(super) fn current_command_candidates(&self, cx: &gpui_kit::App) -> Vec<CommandCandidate> {
        let query = match &self.overlay {
            Some(ActiveOverlay::CommandPalette { input, .. }) => input.read(cx).value().to_string(),
            _ => return Vec::new(),
        };
        filter_commands(&query, self.current_command_context(cx))
    }

    pub(super) fn move_overlay_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = match &self.overlay {
            Some(ActiveOverlay::QuickSearch { .. }) => self.current_quick_search_items(cx).len(),
            Some(ActiveOverlay::CommandPalette { .. }) => self.current_command_candidates(cx).len(),
            None => 0,
        };
        if len == 0 {
            return;
        }
        if let Some(
            ActiveOverlay::QuickSearch { selected_idx, .. }
            | ActiveOverlay::CommandPalette { selected_idx, .. },
        ) = &mut self.overlay
        {
            let next = (*selected_idx as isize + delta).rem_euclid(len as isize) as usize;
            *selected_idx = next;
            cx.notify();
        }
    }

    pub(super) fn confirm_overlay_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.overlay {
            Some(ActiveOverlay::QuickSearch { selected_idx, .. }) => {
                let idx = *selected_idx;
                let items = self.current_quick_search_items(cx);
                if let Some(item) = items.get(idx) {
                    let req_id = item.request_id.clone();
                    self.execute_quick_search_item(req_id, window, cx);
                }
            }
            Some(ActiveOverlay::CommandPalette { selected_idx, .. }) => {
                let idx = *selected_idx;
                let items = self.current_command_candidates(cx);
                if let Some(cand) = items.get(idx)
                    && cand.enabled
                {
                    let cmd = cand.descriptor.id;
                    self.execute_command(cmd, window, cx);
                }
            }
            None => {}
        }
    }

    pub(super) fn execute_quick_search_item(
        &mut self,
        request_id: RequestId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = None;
        self.select_request(request_id, window, cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    /// Единая точка выполнения всех команд из палитры, меню и горячих клавиш.
    pub(super) fn execute_command(
        &mut self,
        id: CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Сначала закрываем оверлей, чтобы команда никогда не запускалась повторно и не теряла фокус.
        self.overlay = None;
        match id {
            CommandId::SendRequest => self.send_active_request(window, cx),
            CommandId::CancelRequest => self.cancel_active_request(cx),
            CommandId::NewRequest => self.create_new_request_in(None, window, cx),
            CommandId::NewCollection => self.open_create_collection(None, window, cx),
            CommandId::FindRequest => self.open_quick_search(window, cx),
            CommandId::RenameRequest => self.rename_active_request(window, cx),
            CommandId::FormatCurl => self.format_active_template(window, cx),
            CommandId::CreateVariable => self.open_create_variable_from_selection(window, cx),
            CommandId::CopyTemplate => self.copy_template_only(cx),
            CommandId::CopyResolved => self.copy_resolved_only(cx),
            CommandId::SaveChanges => self.save_now(cx),
            CommandId::FindInActive => self.focus_find_in_active_editor(window, cx),
            CommandId::ShowResponse => {
                self.set_response_pane_mode(ResponsePaneMode::Response, window, cx)
            }
            CommandId::ShowHistory => {
                self.set_response_pane_mode(ResponsePaneMode::History, window, cx)
            }
            CommandId::ToggleCollections => self.toggle_left_panel(cx),
            CommandId::ToggleVariables => self.toggle_right_panel(cx),
            CommandId::SwitchLayout => self.toggle_response_layout(cx),
            CommandId::OpenSettings => {
                self.open_settings_modal(SettingsTab::HistoryStorage, window, cx);
            }
            CommandId::ShowShortcuts => {
                self.open_settings_modal(SettingsTab::Shortcuts, window, cx);
            }
            CommandId::ImportRequest => {
                self.open_import_modal(None, None, window, cx);
            }
            CommandId::ManageAdapters => {
                self.open_adapters_modal(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn rename_active_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.store.active_request() {
            let id = active.id.clone();
            let name = active.name.clone();
            self.open_rename_request(id, name, window, cx);
        }
    }

    pub(super) fn copy_template_only(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.store.active_request() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(active.template.clone()));
        self.show_toast(ToastKind::Success, "Template copied to clipboard.", cx);
        self.set_status("Template copied to clipboard.", cx);
        cx.notify();
    }

    pub(super) fn copy_resolved_only(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.store.active_request() else {
            return;
        };
        let validation = active.validate_resolved();
        if !validation.can_copy() {
            let reason = validation
                .issues
                .first()
                .map_or("Resolved command is not valid.".to_string(), |i| {
                    i.message()
                });
            self.show_toast(
                ToastKind::Error,
                format!("Cannot copy Resolved: {reason}"),
                cx,
            );
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(active.resolved_curl().text));
        let msg = if validation.contains_secrets() {
            "Resolved cURL copied (contains real secret values)."
        } else {
            "Resolved cURL copied to clipboard."
        };
        self.show_toast(ToastKind::Success, msg, cx);
        self.set_status(msg, cx);
        cx.notify();
    }

    pub(super) fn focus_find_in_active_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match self.view_mode {
            WorkspaceViewMode::Template => &self.template_editor,
            WorkspaceViewMode::Resolved => &self.resolved_editor,
        };
        target.update(cx, |state, cx| {
            state.focus(window, cx);
            state.open_search(false, cx);
        });
    }

    pub(super) fn toggle_left_panel(&mut self, cx: &mut Context<Self>) {
        let ws = self.store.workspace_state_mut();
        ws.left_panel_open = !ws.left_panel_open;
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    pub(super) fn toggle_right_panel(&mut self, cx: &mut Context<Self>) {
        let ws = self.store.workspace_state_mut();
        ws.right_panel_open = !ws.right_panel_open;
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    pub(super) fn set_response_layout(
        &mut self,
        layout: ResponseLayoutMode,
        cx: &mut Context<Self>,
    ) {
        let ws = self.store.workspace_state_mut();
        if ws.response_layout != layout {
            ws.response_layout = layout;
            self.save_workspace_state_now(cx);
            cx.notify();
        }
    }

    pub(super) fn set_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if let Some(ActiveModal::HistorySettings { tab: cur_tab, .. }) = &mut self.modal {
            *cur_tab = tab;
            cx.notify();
        }
    }

    /// Переключает фокус между основными панелями рабочего пространства (`F6`).
    pub(super) fn cycle_pane_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_blocking_layer() {
            return;
        }
        let mut handles = Vec::new();
        if self.store.workspace_state().left_panel_open {
            handles.push(self.search_input.focus_handle(cx));
        }
        if self.store.active_request().is_some() {
            let editor_handle = match self.view_mode {
                WorkspaceViewMode::Template => self.template_editor.focus_handle(cx),
                WorkspaceViewMode::Resolved => self.resolved_editor.focus_handle(cx),
            };
            handles.push(editor_handle);
        }
        if self.store.workspace_state().right_panel_open
            && let Some(first_var) = self.store.active_request().and_then(|req| {
                req.active_variables()
                    .first()
                    .and_then(|(def, _)| self.var_inputs.get(&def.name))
            })
        {
            handles.push(first_var.focus_handle(cx));
        }
        if self.store.active_request().is_some()
            && self.history_ui.pane_mode == ResponsePaneMode::Response
        {
            match self.response_ui.mode {
                super::response_view::ResponseViewMode::Pretty => {
                    handles.push(self.response_ui.pretty_editor.focus_handle(cx));
                }
                super::response_view::ResponseViewMode::Raw => {
                    handles.push(self.response_ui.raw_editor.focus_handle(cx));
                }
                _ => {}
            }
        }
        if handles.is_empty() {
            return;
        }
        let current_idx = handles
            .iter()
            .position(|h| h.is_focused(window))
            .map_or(0, |idx| (idx + 1) % handles.len());
        handles[current_idx].focus(window, cx);
        cx.notify();
    }
}
