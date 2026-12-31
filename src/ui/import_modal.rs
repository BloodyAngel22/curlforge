//! Адаптивное рабочее пространство импорта запроса через внешний адаптер (`90% × 90%` окна).
//!
//! Обеспечивает:
//! - верхнюю панель выбора адаптера, версии, формата и действия `Convert` / `Cancel`;
//! - два больших независимых редактора с перетаскиваемым разделителем (слева — исходные данные,
//!   справа — предпросмотр сгенерированного и автоматически отформатированного cURL);
//! - автоматическое форматирование через существующий `format_curl_command` (без изменения семантики);
//! - нижнюю панель обнаруженных переменных (с маскированием секретов), предупреждений и назначения;
//! - асинхронное сохранение в `StorageWorker::import_request`, принадлежащее `CurlForgeApp`.

use std::sync::mpsc;
use std::time::Duration;

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window,
    assets::IconName as LucideIcon,
    component::{
        Disableable, FocusTrapElement, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        resizable::{ResizableState, h_resizable, resizable_panel, v_resizable},
    },
    div,
    prelude::FluentBuilder,
    px, relative,
};

use crate::model::{
    CollectionId, RequestId, RequestMeta, RequestTemplate, SecretStoreStatus, SecretSyncOutcome,
    StorageError, VariableType,
    adapter_manager::{InstalledAdapter, default_adapters_dir, discover_adapters},
    adapter_protocol::{AdapterConversion, AdapterInput},
    adapter_runner::{AdapterCancellationHandle, AdapterLimits, AdapterRunError, run_adapter},
    apply_secret_sync_to_request,
    curl_parser::format_curl_command,
};

use super::app::{ActiveModal, CurlForgeApp, PendingRequestEntry, WorkspaceViewMode};
use super::commands::build_collection_paths;
use super::components::{
    ToastKind, empty_state, icon_button, primary_action_button, segmented_tab, status_badge,
    toolbar_button,
};
use super::highlighter::curl_highlighter_factory;
use super::theme::{Metrics, SurfaceColors};

/// Порог ширины окна, ниже которого редакторы импорта располагаются вертикально.
const IMPORT_STACK_BREAKPOINT_PX: f32 = 960.0;

/// Форматирует полученный cURL существующим форматтером CurlForge без изменения семантики.
/// Если конкретную команду нельзя безопасно переформатировать, возвращает исходный текст.
pub(super) fn auto_format_imported_curl(raw_curl: &str) -> String {
    format_curl_command(raw_curl).unwrap_or_else(|_| raw_curl.to_string())
}

/// Состояние открытого рабочего пространства `Import request`.
pub(super) struct ImportModalState {
    /// Уникальный идентификатор экземпляра диалога (защищает новый диалог от старых сохранений).
    pub modal_instance_id: u64,
    pub adapters: Vec<InstalledAdapter>,
    pub selected_adapter_idx: usize,
    pub format_hint: String,
    pub input_editor: Entity<EditorState>,
    pub _input_sub: Subscription,
    pub preview_curl_editor: Entity<EditorState>,
    pub split_state_h: Entity<ResizableState>,
    pub split_state_v: Entity<ResizableState>,
    pub name_input: Entity<InputState>,
    pub target_collection_id: Option<CollectionId>,
    pub conversion_gen: u64,
    pub running: bool,
    pub cancel_handle: Option<AdapterCancellationHandle>,
    pub preview: Option<AdapterConversion>,
    pub preview_stale: bool,
    pub error: Option<String>,
    pub error_warnings: Vec<String>,
    pub saving: bool,
    pub saving_request_id: Option<RequestId>,
    pub _convert_task: Option<Task<()>>,
}

impl ImportModalState {
    /// Завершает запущенный процесс адаптера при закрытии окна.
    /// Не отменяет уже отправленную задачу сохранения в `StorageWorker`.
    pub fn cancel_running(&mut self) {
        self.conversion_gen = self.conversion_gen.wrapping_add(1);
        if let Some(handle) = self.cancel_handle.take() {
            handle.cancel();
        }
        self._convert_task = None;
        self.running = false;
    }

    pub fn selected_adapter(&self) -> Option<&InstalledAdapter> {
        self.adapters.get(self.selected_adapter_idx)
    }
}

impl CurlForgeApp {
    /// Открывает большое адаптивное пространство импорта с опциональной коллекцией и адаптером.
    pub(super) fn open_import_modal(
        &mut self,
        collection_id: Option<CollectionId>,
        preferred_adapter_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        self.import_modal_seq = self.import_modal_seq.wrapping_add(1);
        let modal_instance_id = self.import_modal_seq;

        let adapters: Vec<InstalledAdapter> = default_adapters_dir()
            .map(|dir| {
                discover_adapters(&dir)
                    .into_iter()
                    .filter(InstalledAdapter::is_ready)
                    .collect()
            })
            .unwrap_or_default();

        let selected_adapter_idx = preferred_adapter_id
            .as_deref()
            .and_then(|pid| adapters.iter().position(|a| a.id == pid))
            .unwrap_or(0);

        let initial_format = adapters
            .get(selected_adapter_idx)
            .and_then(|a| a.manifest.as_ref())
            .and_then(|m| m.input_formats.first().cloned())
            .unwrap_or_else(|| "text".to_string());

        let input_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .folding(false)
                .soft_wrap(true)
                .placeholder("Paste source configuration or text for the selected adapter…")
        });
        let input_sub = cx.subscribe(&input_editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.mark_import_preview_stale(cx);
            }
        });

        let preview_curl_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("curl")
                .line_number(true)
                .folding(false)
                .soft_wrap(true);
            state.set_highlighter_factory(curl_highlighter_factory(), cx);
            state.set_highlighter("curl", cx);
            state
        });

        let split_state_h = cx.new(|_| ResizableState::default());
        let split_state_v = cx.new(|_| ResizableState::default());

        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Request name"));

        input_editor.update(cx, |s, cx| s.focus(window, cx));

        self.modal = Some(ActiveModal::ImportRequest(Box::new(ImportModalState {
            modal_instance_id,
            adapters,
            selected_adapter_idx,
            format_hint: initial_format,
            input_editor,
            _input_sub: input_sub,
            preview_curl_editor,
            split_state_h,
            split_state_v,
            name_input,
            target_collection_id: collection_id,
            conversion_gen: 0,
            running: false,
            cancel_handle: None,
            preview: None,
            preview_stale: false,
            error: None,
            error_warnings: Vec::new(),
            saving: false,
            saving_request_id: None,
            _convert_task: None,
        })));
        cx.notify();
    }

    fn mark_import_preview_stale(&mut self, cx: &mut Context<Self>) {
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal {
            state.conversion_gen = state.conversion_gen.wrapping_add(1);
            if state.preview.is_some() {
                state.preview_stale = true;
            }
            if state.error.is_some() {
                state.error = None;
                state.error_warnings.clear();
            }
            cx.notify();
        }
    }

    /// Переключает выбранный адаптер и помечает предыдущий предпросмотр устаревшим.
    pub(super) fn select_import_adapter(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal
            && idx < state.adapters.len()
            && state.selected_adapter_idx != idx
        {
            if state.running {
                state.cancel_running();
            }
            state.selected_adapter_idx = idx;
            state.format_hint = state.adapters[idx]
                .manifest
                .as_ref()
                .and_then(|m| m.input_formats.first().cloned())
                .unwrap_or_else(|| "text".to_string());
            state.conversion_gen = state.conversion_gen.wrapping_add(1);
            if state.preview.is_some() {
                state.preview_stale = true;
            }
            state.error = None;
            state.error_warnings.clear();
            cx.notify();
        }
    }

    /// Переключает подсказку формата входных данных (`text`, `json`, `xml`, `yaml`, ...).
    pub(super) fn set_import_format(&mut self, format: String, cx: &mut Context<Self>) {
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal
            && state.format_hint != format
        {
            state.format_hint = format;
            state.conversion_gen = state.conversion_gen.wrapping_add(1);
            if state.preview.is_some() {
                state.preview_stale = true;
            }
            cx.notify();
        }
    }

    /// Выбирает целевую коллекцию для импортируемого запроса.
    pub(super) fn set_import_collection(
        &mut self,
        collection_id: Option<CollectionId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal {
            state.target_collection_id = collection_id;
            cx.notify();
        }
    }

    /// Отменяет выполняющееся преобразование адаптером.
    pub(super) fn cancel_import_conversion(&mut self, cx: &mut Context<Self>) {
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal
            && state.running
        {
            state.cancel_running();
            state.error = Some("Conversion was cancelled.".to_string());
            state.error_warnings.clear();
            cx.notify();
        }
    }

    /// Асинхронно запускает выбранный адаптер, форматирует cURL и проверяет актуальность ответа.
    pub(super) fn run_import_conversion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (adapter_dir, manifest, input, current_gen, origin_modal_id, cancel) =
            match &mut self.modal {
                Some(ActiveModal::ImportRequest(state)) => {
                    if state.running || state.saving {
                        return;
                    }
                    let (adapter_dir, manifest) = match state.selected_adapter() {
                        Some(adapter) => match adapter.manifest.clone() {
                            Some(m) => (adapter.dir_path.clone(), m),
                            None => return,
                        },
                        None => return,
                    };
                    let content = state.input_editor.read(cx).value().to_string();
                    if content.trim().is_empty() {
                        state.error = Some("Paste source data before converting.".to_string());
                        state.error_warnings.clear();
                        cx.notify();
                        return;
                    }
                    state.conversion_gen = state.conversion_gen.wrapping_add(1);
                    let run_gen = state.conversion_gen;
                    let cancel = AdapterCancellationHandle::new();
                    state.running = true;
                    state.cancel_handle = Some(cancel.clone());
                    state.error = None;
                    state.error_warnings.clear();
                    (
                        adapter_dir,
                        manifest,
                        AdapterInput::new(state.format_hint.clone(), content),
                        run_gen,
                        state.modal_instance_id,
                        cancel,
                    )
                }
                _ => return,
            };
        cx.notify();

        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("curlforge-adapter-run".into())
            .spawn(move || {
                let res = run_adapter(
                    &adapter_dir,
                    &manifest,
                    &input,
                    AdapterLimits::default(),
                    &cancel,
                );
                let _ = tx.send(res);
            })
            .expect("spawn adapter run thread");

        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok(mut conversion)) => {
                        // Переиспользуем существующий форматтер команды Format до показа предпросмотра и сохранения.
                        conversion.curl = auto_format_imported_curl(&conversion.curl);
                        let _ = this.update_in(cx, |app, window, cx| {
                            let Some(ActiveModal::ImportRequest(state)) = &mut app.modal else {
                                return;
                            };
                            if state.modal_instance_id != origin_modal_id
                                || state.conversion_gen != current_gen
                            {
                                return;
                            }
                            state.running = false;
                            state.cancel_handle = None;
                            state.preview_stale = false;
                            state.error = None;
                            state.error_warnings.clear();
                            let curl_text = conversion.curl.clone();
                            let proposed_name = conversion.name.clone();
                            state
                                .preview_curl_editor
                                .update(cx, |ed, cx| ed.set_value(curl_text, window, cx));
                            state
                                .name_input
                                .update(cx, |inp, cx| inp.set_value(proposed_name, window, cx));
                            state.preview = Some(conversion);
                            cx.notify();
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update_in(cx, |app, _, cx| {
                            let Some(ActiveModal::ImportRequest(state)) = &mut app.modal else {
                                return;
                            };
                            if state.modal_instance_id != origin_modal_id
                                || state.conversion_gen != current_gen
                            {
                                return;
                            }
                            state.running = false;
                            state.cancel_handle = None;
                            state.preview = None;
                            state.preview_stale = false;
                            match &err {
                                AdapterRunError::DomainError { warnings, .. } => {
                                    state.error_warnings = warnings.clone();
                                }
                                _ => {
                                    state.error_warnings.clear();
                                }
                            }
                            state.error = Some(err.user_message());
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update_in(cx, |app, _, cx| {
                            let Some(ActiveModal::ImportRequest(state)) = &mut app.modal else {
                                return;
                            };
                            if state.modal_instance_id != origin_modal_id
                                || state.conversion_gen != current_gen
                            {
                                return;
                            }
                            state.running = false;
                            state.cancel_handle = None;
                            state.error = Some("Adapter runner stopped unexpectedly.".to_string());
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(15))
                            .await;
                    }
                }
            }
        });
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal {
            state._convert_task = Some(task);
        }
    }

    /// Асинхронно импортирует проверенный результат преобразования как обычный запрос CurlForge.
    ///
    /// Задача ожидания ответа `StorageWorker` сохраняется на уровне `CurlForgeApp`, поэтому
    /// закрытие диалога через `Escape` или открытие нового диалога не теряет результат записи.
    pub(super) fn confirm_import_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_editor_text_to_active(cx);

        let (origin_modal_id, req_name, col_id, conversion) = match &mut self.modal {
            Some(ActiveModal::ImportRequest(state)) => {
                if state.running || state.saving || state.saving_request_id.is_some() {
                    return;
                }
                if state.preview_stale {
                    state.error = Some(
                        "Source data changed after conversion. Run Convert again before importing."
                            .to_string(),
                    );
                    cx.notify();
                    return;
                }
                let Some(conversion) = state.preview.clone() else {
                    return;
                };
                let name = state.name_input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    state.error = Some("Request name cannot be empty.".to_string());
                    cx.notify();
                    return;
                }
                state.saving = true;
                state.error = None;
                (
                    state.modal_instance_id,
                    name,
                    state.target_collection_id.clone(),
                    conversion,
                )
            }
            _ => return,
        };

        let req = RequestTemplate::from_adapter_conversion(col_id, req_name, &conversion);
        if self.storage.is_none() {
            self.apply_import_save_result(origin_modal_id, req, Ok(None), window, cx);
            return;
        }

        if let Some(active_id) = self.store.active_request_id().cloned()
            && self.pending_saves.contains_key(&active_id)
        {
            self.flush_active_request_save(cx);
        }

        let req_id = req.id.clone();
        self.in_flight_import_saves.insert(req_id.clone());
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal
            && state.modal_instance_id == origin_modal_id
        {
            state.saving_request_id = Some(req_id);
        }
        self.recompute_save_state();

        let Some(worker) = &self.storage else {
            return;
        };

        let rx = worker.import_request(req.clone());
        cx.notify();

        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(res) => {
                        let mapped = res.map(Some);
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.apply_import_save_result(origin_modal_id, req, mapped, window, cx);
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.apply_import_save_result(
                                origin_modal_id,
                                req,
                                Err(StorageError::Io(
                                    "Storage worker disconnected while saving imported request."
                                        .to_string(),
                                )),
                                window,
                                cx,
                            );
                        });
                        break;
                    }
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

    /// Применяет результат фонового сохранения импортированного запроса.
    pub(super) fn apply_import_save_result(
        &mut self,
        origin_modal_id: u64,
        mut req: RequestTemplate,
        result: Result<Option<SecretSyncOutcome>, StorageError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.in_flight_import_saves.remove(&req.id);
        let same_modal_open = matches!(
            &self.modal,
            Some(ActiveModal::ImportRequest(state)) if state.modal_instance_id == origin_modal_id
        );

        match result {
            Ok(sync_opt) => {
                if let Some(sync) = &sync_opt {
                    apply_secret_sync_to_request(&mut req, sync);
                    if let Some(warn) = sync.warnings.first()
                        && warn.unavailable
                    {
                        self.secret_status = SecretStoreStatus::Unavailable(warn.message.clone());
                    }
                }

                if self.deleted_request_ids.contains(&req.id) {
                    self.recompute_save_state();
                    self.handle_close_progress(cx);
                    cx.notify();
                    return;
                }

                if let Some(col_id) = &req.collection_id
                    && let Some(col) = self
                        .store
                        .collections_mut()
                        .iter_mut()
                        .find(|c| &c.id == col_id)
                    && !col.is_expanded
                {
                    col.is_expanded = true;
                    if let Some(worker) = &self.storage {
                        worker.set_collection_expanded(col_id.clone(), true);
                    }
                }

                let already_present = self.store.requests_meta().iter().any(|m| m.id == req.id);
                if !already_present {
                    let meta = RequestMeta {
                        id: req.id.clone(),
                        collection_id: req.collection_id.clone(),
                        name: req.name.clone(),
                        sort_order: self.store.requests_meta().len() as i64,
                        active_profile_id: Some(req.active_profile_id().clone()),
                    };
                    self.store.requests_meta_mut().push(meta);
                }

                let req_name = req.name.clone();
                let has_mem_secrets = req.has_unsaved_secrets();
                let warning_msg = sync_opt
                    .as_ref()
                    .and_then(|s| s.warnings.first())
                    .map(|w| w.message.clone());

                if same_modal_open {
                    self.view_mode = WorkspaceViewMode::Template;
                    self.modal = None;
                    self.apply_active_request_to_ui(Some(req), true, window, cx);
                } else if has_mem_secrets {
                    let req_id = req.id.clone();
                    self.pending_saves
                        .entry(req_id)
                        .or_insert_with(|| PendingRequestEntry {
                            template: req,
                            revision: 0,
                            saved_revision: 0,
                            in_flight: false,
                            in_flight_revision: None,
                            last_error: None,
                            has_unsaved_secrets: true,
                        });
                }

                self.recompute_save_state();
                if has_mem_secrets || warning_msg.is_some() {
                    let msg = warning_msg.unwrap_or_else(|| {
                        "Request imported, but secret values are kept in memory only and will not persist after restart.".to_string()
                    });
                    self.show_toast(ToastKind::Warning, msg.clone(), cx);
                    self.set_status(msg, cx);
                } else {
                    let msg = format!("Imported request '{req_name}'.");
                    self.show_toast(ToastKind::Success, msg.clone(), cx);
                    self.set_status(msg, cx);
                }
                self.handle_close_progress(cx);
                cx.notify();
            }
            Err(err) => {
                let msg = format!("Failed to save imported request: {err}");
                if same_modal_open {
                    if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal {
                        state.saving = false;
                        state.saving_request_id = None;
                        state.error = Some(msg.clone());
                    }
                } else {
                    self.show_toast(ToastKind::Error, msg.clone(), cx);
                }
                self.set_status(msg, cx);
                self.recompute_save_state();
                self.handle_close_progress(cx);
                cx.notify();
            }
        }
    }
}

/// Рендерит большое адаптивное рабочее пространство импорта (`90% × 90%` окна приложения).
pub(super) fn render_import_modal(
    state: &ImportModalState,
    focus_handle: &FocusHandle,
    collections: &[crate::model::CollectionMeta],
    requests_meta: &[RequestMeta],
    window_width_px: f32,
    colors: &SurfaceColors,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let has_adapters = !state.adapters.is_empty();
    let selected = state.selected_adapter();
    let is_wide = window_width_px >= IMPORT_STACK_BREAKPOINT_PX;

    let mut format_choices: Vec<String> = Vec::new();
    if let Some(m) = selected.and_then(|a| a.manifest.as_ref()) {
        for f in &m.input_formats {
            if !format_choices.contains(f) {
                format_choices.push(f.clone());
            }
        }
    }
    for base in ["text", "json", "xml", "yaml"] {
        if !format_choices.iter().any(|f| f == base) {
            format_choices.push(base.to_string());
        }
    }

    let collection_paths = build_collection_paths(collections);
    let typed_name = state.name_input.read(cx).value().trim().to_string();
    let duplicate_name = !typed_name.is_empty()
        && requests_meta.iter().any(|r| {
            r.collection_id == state.target_collection_id
                && r.name.eq_ignore_ascii_case(&typed_name)
        });

    let can_import = state.preview.is_some()
        && !state.preview_stale
        && !state.running
        && !state.saving
        && state.saving_request_id.is_none()
        && !typed_name.is_empty();

    let header = div()
        .flex_none()
        .w_full()
        .min_w_0()
        .px(px(Metrics::SPACE_4))
        .py(px(Metrics::SPACE_3))
        .border_b_1()
        .border_color(colors.separator)
        .bg(colors.panel_header_bg)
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
                    Icon::new(LucideIcon::Download)
                        .size(px(Metrics::ICON_MD))
                        .flex_none()
                        .text_color(colors.accent_text),
                )
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.text_primary)
                        .truncate()
                        .child("Import request"),
                ),
        )
        .child(
            icon_button("import-modal-close-btn", IconName::Close, "Close (Esc)").on_click(
                cx.listener(|this, _, window, cx| {
                    this.close_modal(window, cx);
                }),
            ),
        );

    let main_area: AnyElement = if !has_adapters {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(Metrics::SPACE_6))
            .child(
                empty_state(
                    LucideIcon::Puzzle,
                    "No ready adapters installed",
                    "Install an adapter first to convert external configs into cURL templates. You can still use the normal cURL editor anytime.",
                    colors,
                )
                .child(
                    div()
                        .pt(px(Metrics::SPACE_2))
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            primary_action_button(
                                "import-empty-install-adapter",
                                IconName::Plus,
                                "Install adapter",
                                "Open adapter installer",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_install_adapter_modal(window, cx);
                            })),
                        )
                        .child(
                            toolbar_button(
                                "import-empty-manage-adapters",
                                LucideIcon::Puzzle,
                                "Manage adapters",
                                "Open Adapters manager",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_adapters_modal(window, cx);
                            })),
                        ),
                ),
            )
            .into_any_element()
    } else {
        let mut adapter_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(Metrics::SPACE_1));
        for (idx, ad) in state.adapters.iter().enumerate() {
            let active = idx == state.selected_adapter_idx;
            adapter_row = adapter_row.child(
                segmented_tab(
                    SharedString::from(format!("import-adapter-{idx}")),
                    ad.display_name().to_string(),
                    active,
                    colors,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_import_adapter(idx, cx);
                })),
            );
        }

        let selected_version = selected
            .and_then(|a| a.manifest.as_ref())
            .map(|m| format!("v{}", m.version))
            .unwrap_or_default();

        let mut format_row = div().flex().flex_wrap().items_center().gap(px(4.0));
        for fmt in &format_choices {
            let f_click = fmt.clone();
            let active = state.format_hint == *fmt;
            format_row = format_row.child(
                segmented_tab(
                    SharedString::from(format!("import-fmt-{fmt}")),
                    fmt.clone(),
                    active,
                    colors,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_import_format(f_click.clone(), cx);
                })),
            );
        }

        let controls_bar = div()
            .flex_none()
            .w_full()
            .min_w_0()
            .px(px(Metrics::SPACE_4))
            .py(px(Metrics::SPACE_2))
            .border_b_1()
            .border_color(colors.separator)
            .bg(colors.sidebar_bg)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(Metrics::SPACE_2))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(Metrics::SPACE_2))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child("ADAPTER"),
                    )
                    .child(adapter_row)
                    .when(!selected_version.is_empty(), |el| {
                        el.child(status_badge(selected_version, colors.text_secondary, None))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(Metrics::SPACE_2))
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child("FORMAT"),
                    )
                    .child(format_row)
                    .child(if state.running {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(colors.accent_text)
                                    .child("Converting…"),
                            )
                            .child(
                                Button::new("import-cancel-convert-btn")
                                    .danger()
                                    .h(px(Metrics::PRIMARY_BTN_H))
                                    .px(px(14.0))
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_import_conversion(cx);
                                    })),
                            )
                            .into_any_element()
                    } else {
                        primary_action_button(
                            "import-convert-btn",
                            LucideIcon::WandSparkles,
                            "Convert",
                            "Run adapter and format generated cURL preview",
                        )
                        .disabled(state.saving)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_import_conversion(window, cx);
                        }))
                        .into_any_element()
                    }),
            );

        // Левая панель: полноразмерный редактор исходных данных.
        let source_pane = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(colors.editor_bg)
            .child(
                div()
                    .flex_none()
                    .h(px(34.0))
                    .px(px(Metrics::SPACE_3))
                    .bg(colors.panel_header_bg)
                    .border_b_1()
                    .border_color(colors.separator)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(Metrics::SPACE_2))
                    .child(step_label("SOURCE DATA", colors))
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_muted)
                            .truncate()
                            .child("Never saved to disk or logs"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(Editor::new(&state.input_editor).size_full().bordered(false)),
            );

        // Правая панель: пустое состояние до преобразования или полноразмерный предпросмотр cURL.
        let preview_pane = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(colors.editor_bg)
            .child(
                div()
                    .flex_none()
                    .h(px(34.0))
                    .px(px(Metrics::SPACE_3))
                    .bg(colors.panel_header_bg)
                    .border_b_1()
                    .border_color(colors.separator)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(Metrics::SPACE_2))
                    .child(step_label("GENERATED CURL PREVIEW", colors))
                    .when(state.preview.is_some() && !state.preview_stale, |el| {
                        el.child(status_badge(
                            "Formatted",
                            colors.success,
                            Some(LucideIcon::Check),
                        ))
                    })
                    .when(state.preview_stale, |el| {
                        el.child(status_badge(
                            "Outdated",
                            colors.warning,
                            Some(LucideIcon::ShieldAlert),
                        ))
                    }),
            )
            .child(if state.preview.is_some() {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(
                        Editor::new(&state.preview_curl_editor)
                            .size_full()
                            .bordered(false)
                            .readonly(true),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(Metrics::SPACE_6))
                    .child(empty_state(
                        LucideIcon::WandSparkles,
                        "No preview yet",
                        "Paste source data on the left and click Convert to inspect the formatted cURL template and detected variables.",
                        colors,
                    ))
                    .into_any_element()
            });

        let split_editors: AnyElement = if is_wide {
            h_resizable("import-editors-split-h")
                .with_state(&state.split_state_h)
                .child(
                    resizable_panel()
                        .size(px(520.0))
                        .size_range(px(260.0)..px(1800.0))
                        .child(source_pane),
                )
                .child(
                    resizable_panel()
                        .size(px(520.0))
                        .size_range(px(260.0)..px(1800.0))
                        .child(preview_pane),
                )
                .into_any_element()
        } else {
            v_resizable("import-editors-split-v")
                .with_state(&state.split_state_v)
                .child(
                    resizable_panel()
                        .size(px(220.0))
                        .size_range(px(120.0)..px(900.0))
                        .child(source_pane),
                )
                .child(
                    resizable_panel()
                        .size(px(220.0))
                        .size_range(px(120.0)..px(900.0))
                        .child(preview_pane),
                )
                .into_any_element()
        };

        // Нижняя секция: ошибки/предупреждения и обнаруженные переменные.
        let has_bottom_info = state.error.is_some()
            || state.preview.as_ref().is_some_and(|p| {
                state.preview_stale || !p.warnings.is_empty() || !p.variables.is_empty()
            });

        let bottom_info = has_bottom_info.then(|| {
            let mut info = div()
                .id("import-bottom-info")
                .flex_none()
                .w_full()
                .min_w_0()
                .max_h(px(160.0))
                .overflow_y_scroll()
                .px(px(Metrics::SPACE_4))
                .py(px(Metrics::SPACE_2))
                .border_t_1()
                .border_color(colors.separator)
                .bg(colors.sidebar_bg)
                .flex()
                .flex_col()
                .gap(px(Metrics::SPACE_2));

            if let Some(err) = &state.error {
                info = info.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p(px(Metrics::SPACE_2))
                        .rounded(px(Metrics::RADIUS_MD))
                        .bg(colors.danger_bg)
                        .border_1()
                        .border_color(colors.danger_border)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .text_color(colors.danger)
                                .child(err.clone()),
                        )
                        .children(state.error_warnings.iter().map(|w| {
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.warning)
                                .child(format!("Warning: {w}"))
                        })),
                );
            }

            if let Some(preview) = &state.preview {
                if state.preview_stale {
                    info = info.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(Metrics::SPACE_2))
                            .rounded(px(Metrics::RADIUS_MD))
                            .bg(colors.warning_bg)
                            .border_1()
                            .border_color(colors.warning_border)
                            .flex()
                            .items_start()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                Icon::new(LucideIcon::ShieldAlert)
                                    .size(px(15.0))
                                    .mt(px(1.0))
                                    .flex_none()
                                    .text_color(colors.warning),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .line_height(px(16.0))
                                    .text_color(colors.warning)
                                    .child("Preview is outdated because input or adapter changed. Click Convert again before importing."),
                            ),
                    );
                }

                if !preview.warnings.is_empty() {
                    info = info.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(Metrics::SPACE_2))
                            .rounded(px(Metrics::RADIUS_MD))
                            .bg(colors.warning_bg)
                            .border_1()
                            .border_color(colors.warning_border)
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(preview.warnings.iter().map(|w| {
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .line_height(px(16.0))
                                    .text_color(colors.warning)
                                    .child(format!("Warning: {w}"))
                            })),
                    );
                }

                if !preview.variables.is_empty() {
                    let mut chips = div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0));
                    for var in &preview.variables {
                        let (val_display, val_color) = match (&var.var_type, &var.value) {
                            (VariableType::Secret, Some(_)) => {
                                ("••••••••".to_string(), colors.warning)
                            }
                            (_, Some(v)) => (v.as_str().to_string(), colors.text_primary),
                            (_, None) => ("(empty)".to_string(), colors.text_muted),
                        };
                        chips = chips.child(
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(Metrics::RADIUS_MD))
                                .bg(colors.app_bg)
                                .border_1()
                                .border_color(colors.separator)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(colors.text_primary)
                                        .child(var.name.clone()),
                                )
                                .child(status_badge(
                                    var.var_type.label(),
                                    if var.var_type == VariableType::Secret {
                                        colors.warning
                                    } else {
                                        colors.accent_text
                                    },
                                    None,
                                ))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(val_color)
                                        .child(val_display),
                                ),
                        );
                    }
                    info = info.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(step_label(
                                if preview.variables.len() == 1 {
                                    "DETECTED VARIABLE (1)"
                                } else {
                                    "DETECTED VARIABLES (secrets masked)"
                                },
                                colors,
                            ))
                            .child(chips),
                    );
                }
            }
            info
        });

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(controls_bar)
            .child(div().flex_1().min_h_0().w_full().child(split_editors))
            .when_some(bottom_info, |el, info| el.child(info))
            .into_any_element()
    };

    // Нижняя строка назначения и кнопок действия.
    let footer = div()
        .flex_none()
        .w_full()
        .min_w_0()
        .px(px(Metrics::SPACE_4))
        .py(px(Metrics::SPACE_3))
        .border_t_1()
        .border_color(colors.separator)
        .bg(colors.panel_header_bg)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .when(has_adapters, |el| {
                    el.child(
                        div()
                            .w(px(240.0))
                            .max_w_full()
                            .child(Input::new(&state.name_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                segmented_tab(
                                    "import-col-root",
                                    "Root",
                                    state.target_collection_id.is_none(),
                                    colors,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.set_import_collection(None, cx);
                                    },
                                )),
                            )
                            .children(collections.iter().map(|col| {
                                let cid = col.id.clone();
                                let label = collection_paths
                                    .get(&col.id)
                                    .cloned()
                                    .unwrap_or_else(|| col.name.clone());
                                let active = state.target_collection_id.as_ref() == Some(&col.id);
                                segmented_tab(
                                    SharedString::from(format!("import-col-{}", col.id)),
                                    label,
                                    active,
                                    colors,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.set_import_collection(Some(cid.clone()), cx);
                                    },
                                ))
                            })),
                    )
                    .when(duplicate_name, |inner| {
                        inner.child(
                            div()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.warning)
                                .child("Same name exists (will create a separate request)."),
                        )
                    })
                })
                .when(!has_adapters, |el| {
                    el.child(
                        toolbar_button(
                            "import-manage-adapters-btn",
                            LucideIcon::Puzzle,
                            "Manage adapters",
                            "Open installed adapters list",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_adapters_modal(window, cx);
                        })),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .when(has_adapters, |el| {
                    el.child(
                        toolbar_button(
                            "import-manage-adapters-btn",
                            LucideIcon::Puzzle,
                            "Adapters",
                            "Open installed adapters list",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_adapters_modal(window, cx);
                        })),
                    )
                })
                .child(
                    Button::new("import-cancel-btn")
                        .ghost()
                        .h(px(Metrics::PRIMARY_BTN_H))
                        .px(px(14.0))
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                )
                .child(
                    primary_action_button(
                        "import-confirm-btn",
                        LucideIcon::Download,
                        if state.saving {
                            "Importing…"
                        } else {
                            "Import request"
                        },
                        "Save converted request as a new CurlForge request",
                    )
                    .disabled(!can_import)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_import_request(window, cx);
                    })),
                ),
        );

    div()
        .w(relative(0.9))
        .h(relative(0.9))
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .rounded(px(Metrics::RADIUS_DIALOG))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .child(header)
        .child(main_area)
        .child(footer)
        .focus_trap("import-request-modal", focus_handle)
        .into_any_element()
}

fn step_label(text: &'static str, colors: &SurfaceColors) -> gpui_kit::Div {
    div()
        .text_size(px(Metrics::FONT_CAPTION))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colors.text_secondary)
        .child(text)
}
