//! Главное окно CurlForge: список запросов, интерактивный редактор cURL и панель переменных.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, actions,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, IconName, Sizable,
        button::{Button, ButtonVariants},
        input::{
            Copy, Cut, Editor, EditorState, Input, InputEvent, InputState, Paste, Redo, Search,
            SelectAll, TabSize, Undo,
        },
        resizable::{h_resizable, resizable_panel, v_resizable},
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::model::{
    CancellationHandle, CreateVariableOutcome, ExecutionError, ExecutionErrorKind,
    HistoryDirection, RequestId, VariableType, WorkspaceStore, execute_prepared_request,
    format_duration_display, prepare_request, redact_text, validate_variable_name,
};

use super::highlighter::curl_highlighter_factory;
use super::response_view::{
    PrettyState, RequestResponseSlot, ResponsePanelUi, ResponseRenderInput, ResponseViewMode,
    TreeState, build_pretty_payload, build_tree_state, render_response_panel,
};
use super::theme::{SurfaceColors, apply_dark_theme};

actions!(
    curlforge,
    [
        CreateVariableAction,
        CopyCurrent,
        NewRequestAction,
        ToggleLeftPanel,
        ToggleRightPanel,
        ApplyFind,
        SendRequestAction,
        FormatCurlAction,
    ]
);

/// Состояние одного активного HTTP-запроса (одновременно выполняется не более одного).
struct ActiveExecution {
    request_id: RequestId,
    started: Instant,
    elapsed: Duration,
    cancel: CancellationHandle,
    _poll_task: Task<()>,
    _timer_task: Task<()>,
}

/// Режим отображения центральной панели редактора.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceViewMode {
    Template,
    Resolved,
}

/// Вариант компоновки редактора cURL и панели Response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseLayout {
    Bottom,
    Right,
}

/// Состояние открытой компактной формы (создание, переименование переменной или запроса).
enum ActiveModal {
    CreateVariable {
        selection_range: Option<Range<usize>>,
        selected_text: String,
        name_input: Entity<InputState>,
        var_type: VariableType,
        error: Option<String>,
        _subscription: Subscription,
    },
    RenameVariable {
        old_name: String,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    RenameRequest {
        request_id: RequestId,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
}

/// Основное состояние окна CurlForge.
pub struct CurlForgeApp {
    store: WorkspaceStore,
    template_editor: Entity<EditorState>,
    resolved_editor: Entity<EditorState>,
    view_mode: WorkspaceViewMode,
    response_layout: ResponseLayout,
    left_panel_open: bool,
    right_panel_open: bool,
    /// Отдельные поля ввода на каждую переменную текущего запроса для сохранения фокуса при печати.
    var_inputs: HashMap<String, Entity<InputState>>,
    var_subscriptions: HashMap<String, Subscription>,
    /// Кэш флага секретности, чтобы пересоздавать поле только при смене типа.
    var_input_types: HashMap<String, VariableType>,
    modal: Option<ActiveModal>,
    copied_recently: bool,
    _copy_reset_task: Option<Task<()>>,
    status_notice: Option<String>,
    _status_reset_task: Option<Task<()>>,
    focus_handle: FocusHandle,
    _editor_subscription: Subscription,
    /// Защита от рекурсивного обновления при программной замене текста редактора.
    suppress_editor_sync: bool,
    /// Направление следующего события изменения текста, зафиксированное в capture-фазе Undo/Redo.
    pending_history_direction: Option<HistoryDirection>,
    history_capture_gen: u64,
    /// Последние результаты выполнения HTTP-запросов в памяти (отдельно для каждого запроса).
    pub(super) response_slots: HashMap<RequestId, RequestResponseSlot>,
    response_ui: ResponsePanelUi,
    active_execution: Option<ActiveExecution>,
    _view_build_task: Option<Task<()>>,
}

impl CurlForgeApp {
    /// Создаёт главное окно и инициализирует демонстрационный запрос `Statistics`.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        apply_dark_theme(cx);

        let store = WorkspaceStore::new();
        let initial_template = store.active_request().template.clone();
        let initial_resolved = store.active_request().resolved_curl().text;

        let template_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("curl")
                .line_number(true)
                .folding(false)
                .searchable(true)
                .soft_wrap(true)
                .tab_size(TabSize {
                    tab_size: 2,
                    hard_tabs: false,
                })
                .placeholder("Paste a cURL command here...")
                .default_value(initial_template);
            state.set_highlighter_factory(curl_highlighter_factory(), cx);
            state.set_highlighter("curl", cx);
            state
        });

        let resolved_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("curl")
                .line_number(true)
                .folding(false)
                .searchable(true)
                .soft_wrap(true)
                .default_value(initial_resolved);
            state.set_highlighter_factory(curl_highlighter_factory(), cx);
            state.set_highlighter("curl", cx);
            state
        });

        let editor_subscription = cx.subscribe_in(
            &template_editor,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && !this.suppress_editor_sync {
                    let direction = this
                        .pending_history_direction
                        .take()
                        .unwrap_or(HistoryDirection::Edit);
                    let text = state.read(cx).value().to_string();
                    this.store
                        .active_request_mut()
                        .sync_template_with_history(text, direction);
                    this.refresh_resolved_editor(window, cx);
                    this.sync_variable_inputs(window, cx);
                    cx.notify();
                }
            },
        );

        let response_ui = ResponsePanelUi::new(window, cx);

        let mut app = Self {
            store,
            template_editor,
            resolved_editor,
            view_mode: WorkspaceViewMode::Template,
            response_layout: ResponseLayout::Bottom,
            left_panel_open: true,
            right_panel_open: true,
            var_inputs: HashMap::new(),
            var_subscriptions: HashMap::new(),
            var_input_types: HashMap::new(),
            modal: None,
            copied_recently: false,
            _copy_reset_task: None,
            status_notice: None,
            _status_reset_task: None,
            focus_handle: cx.focus_handle(),
            _editor_subscription: editor_subscription,
            suppress_editor_sync: false,
            pending_history_direction: None,
            history_capture_gen: 0,
            response_slots: HashMap::new(),
            response_ui,
            active_execution: None,
            _view_build_task: None,
        };
        app.sync_variable_inputs(window, cx);
        app.template_editor
            .update(cx, |state, cx| state.focus(window, cx));
        app
    }

    /// Обновляет текст read-only редактора Resolved без затрагивания истории Undo шаблона.
    fn refresh_resolved_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resolved = self.store.active_request().resolved_curl().text;
        self.resolved_editor.update(cx, |state, cx| {
            state.set_value(resolved, window, cx);
        });
    }

    /// Переключает активный запрос, сохраняя текст текущего и сбрасывая поля переменных.
    fn select_request(&mut self, id: RequestId, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.active_request_id() == id {
            return;
        }
        let current_text = self.template_editor.read(cx).value().to_string();
        self.store.active_request_mut().sync_template(current_text);

        if self.store.select_request(id).is_err() {
            return;
        }

        self.modal = None;
        self.pending_history_direction = None;
        self.var_inputs.clear();
        self.var_subscriptions.clear();
        self.var_input_types.clear();

        let next_text = self.store.active_request().template.clone();
        self.suppress_editor_sync = true;
        self.template_editor.update(cx, |state, cx| {
            state.set_value(next_text, window, cx);
        });
        self.suppress_editor_sync = false;

        self.response_ui.invalidate_sync();
        self.refresh_resolved_editor(window, cx);
        self.sync_variable_inputs(window, cx);
        self.sync_active_response_editors(window, cx);
        self.ensure_response_view_prepared(cx);
        cx.notify();
    }

    /// Создаёт новый пустой запрос и фокусирует редактор для вставки cURL.
    fn create_new_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_text = self.template_editor.read(cx).value().to_string();
        self.store.active_request_mut().sync_template(current_text);

        let _new_id = self.store.create_request();
        self.view_mode = WorkspaceViewMode::Template;
        self.modal = None;
        self.pending_history_direction = None;
        self.var_inputs.clear();
        self.var_subscriptions.clear();
        self.var_input_types.clear();

        self.suppress_editor_sync = true;
        self.template_editor.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        self.suppress_editor_sync = false;

        self.response_ui.invalidate_sync();
        self.refresh_resolved_editor(window, cx);
        self.sync_active_response_editors(window, cx);
        self.set_status("Created a new request. Paste a cURL command to start.", cx);
        cx.notify();
    }

    /// Создаёт недостающие поля ввода для активных переменных и синхронизирует их значения.
    fn sync_variable_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_defs: Vec<(String, VariableType, String)> = self
            .store
            .active_request()
            .active_variables()
            .into_iter()
            .map(|(def, val)| (def.name.clone(), def.var_type, val.as_str().to_string()))
            .collect();

        for (name, var_type, value) in active_defs {
            let needs_create = !self.var_inputs.contains_key(&name)
                || self.var_input_types.get(&name) != Some(&var_type);
            if needs_create {
                let is_secret = var_type == VariableType::Secret;
                let placeholder = var_type.placeholder();
                let initial = value.clone();
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .masked(is_secret)
                        .default_value(initial)
                });
                let var_name = name.clone();
                let sub = cx.subscribe_in(
                    &input,
                    window,
                    move |this, state, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            let new_val = state.read(cx).value().to_string();
                            let _ = this
                                .store
                                .active_request_mut()
                                .set_variable_value(&var_name, new_val);
                            this.refresh_resolved_editor(window, cx);
                            cx.notify();
                        }
                    },
                );
                self.var_inputs.insert(name.clone(), input);
                self.var_subscriptions.insert(name.clone(), sub);
                self.var_input_types.insert(name, var_type);
            } else if let Some(input) = self.var_inputs.get(&name)
                && input.read(cx).value().as_ref() != value
            {
                input.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                });
            }
        }
    }

    /// Показывает временное сообщение в строке состояния внизу окна.
    pub(super) fn set_status(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_notice = Some(message.into());
        self._status_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |app, cx| {
                app.status_notice = None;
                cx.notify();
            });
        }));
    }

    /// Запоминает направление истории до того, как `EditorState` выполнит Undo / Redo.
    fn capture_history_direction(
        &mut self,
        direction: HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history_capture_gen = self.history_capture_gen.wrapping_add(1);
        let capture_gen = self.history_capture_gen;
        self.pending_history_direction = Some(direction);
        // Если стек Undo/Redo редактора пуст, событие Change не придёт — сбрасываем флаг на следующем кадре.
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = entity.update(cx, |app, _| {
                if app.history_capture_gen == capture_gen {
                    app.pending_history_direction = None;
                }
            });
        });
    }

    /// Копирует текущее представление (Template или Resolved) в системный буфер обмена.
    /// Для Template копирование всегда разрешено; для Resolved проверяются все условия валидности.
    fn copy_current_view(&mut self, cx: &mut Context<Self>) {
        let (text, label) = match self.view_mode {
            WorkspaceViewMode::Template => (
                self.store.active_request().template.clone(),
                "Template copied to clipboard.",
            ),
            WorkspaceViewMode::Resolved => {
                let validation = self.store.active_request().validate_resolved();
                if !validation.can_copy() {
                    let reason = validation
                        .issues
                        .first()
                        .map_or("Resolved command is not valid.".to_string(), |i| {
                            i.message()
                        });
                    self.set_status(format!("Cannot copy Resolved: {reason}"), cx);
                    cx.notify();
                    return;
                }
                let text = self.store.active_request().resolved_curl().text;
                let label = if validation.contains_secrets() {
                    "Resolved cURL copied (contains real secret values)."
                } else {
                    "Resolved cURL copied to clipboard."
                };
                (text, label)
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_recently = true;
        self.set_status(label, cx);
        self._copy_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |app, cx| {
                app.copied_recently = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Форматирует текущий cURL-шаблон в многострочный вид одним шагом Undo.
    /// Если команда не разбирается, исходный текст редактора не изменяется.
    pub(super) fn format_active_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.template_editor.read(cx).value().to_string();
        self.store
            .active_request_mut()
            .sync_template(current.clone());
        match self.store.active_request().formatted_template() {
            Ok(formatted) => {
                if formatted == current {
                    self.set_status("Command is already formatted.", cx);
                    cx.notify();
                    return;
                }
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(0..current.len(), formatted.clone())], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;
                self.store.active_request_mut().sync_template(formatted);
                self.refresh_resolved_editor(window, cx);
                self.sync_variable_inputs(window, cx);
                self.set_status("Formatted cURL command (Ctrl+Z to undo).", cx);
                cx.notify();
            }
            Err(err) => {
                self.set_status(format!("Cannot format: {}", err.message()), cx);
                cx.notify();
            }
        }
    }

    /// Запускает HTTP-запрос для неизменяемого снимка текущего активного запроса.
    pub(super) fn send_active_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_execution.is_some() {
            self.set_status("A request is already running. Cancel it first.", cx);
            cx.notify();
            return;
        }

        let current_text = self.template_editor.read(cx).value().to_string();
        self.store.active_request_mut().sync_template(current_text);

        let request_id = self.store.active_request_id();
        let snapshot = self.store.active_request().snapshot();
        let secret_hints: Vec<String> = snapshot
            .definitions
            .iter()
            .filter(|d| d.var_type == VariableType::Secret)
            .filter_map(|d| snapshot.values.get(&d.name))
            .map(|v| v.as_str().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let prepared =
            match prepare_request(&snapshot.template, &snapshot.definitions, &snapshot.values) {
                Ok(p) => p,
                Err(issues) => {
                    let raw_msg = issues
                        .iter()
                        .map(|i| i.message.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let safe_msg = redact_text(&raw_msg, &secret_hints);
                    self.response_slots
                        .entry(request_id)
                        .or_default()
                        .set_error(ExecutionError {
                            kind: ExecutionErrorKind::InvalidRequest,
                            message: safe_msg,
                            elapsed: Duration::ZERO,
                            curl_exit_code: None,
                            diagnostics: Vec::new(),
                        });
                    self.set_status("Cannot send: fix template or variable issues.", cx);
                    cx.notify();
                    return;
                }
            };

        self.response_slots
            .entry(request_id)
            .or_default()
            .clear_error();
        let started = Instant::now();
        let cancel = CancellationHandle::new();
        let cancel_bg = cancel.clone();
        let (tx, rx) = mpsc::channel();

        // Выполняем блокирующий вызов `curl` в отдельном OS-потоке, чтобы не занимать пул GPUI.
        std::thread::spawn(move || {
            let result = execute_prepared_request(&prepared, &cancel_bg);
            let _ = tx.send(result);
        });

        let poll_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(result) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.finish_execution(request_id, result, window, cx);
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.finish_execution(
                                request_id,
                                Err(ExecutionError {
                                    kind: ExecutionErrorKind::CurlError,
                                    message: "Execution worker exited unexpectedly.".to_string(),
                                    elapsed: started.elapsed(),
                                    curl_exit_code: None,
                                    diagnostics: Vec::new(),
                                }),
                                window,
                                cx,
                            );
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await;
                    }
                }
            }
        });

        let timer_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_going = this
                    .update(cx, |app, cx| {
                        if let Some(exec) = &mut app.active_execution
                            && exec.request_id == request_id
                        {
                            exec.elapsed = exec.started.elapsed();
                            cx.notify();
                            return true;
                        }
                        false
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });

        self.active_execution = Some(ActiveExecution {
            request_id,
            started,
            elapsed: Duration::ZERO,
            cancel,
            _poll_task: poll_task,
            _timer_task: timer_task,
        });
        self.set_status("Sending request…", cx);
        cx.notify();
    }

    /// Завершает текущее выполнение и привязывает результат строго к исходному `request_id`.
    fn finish_execution(
        &mut self,
        source_request_id: RequestId,
        result: Result<crate::model::HttpResponse, ExecutionError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .active_execution
            .as_ref()
            .is_some_and(|e| e.request_id == source_request_id)
        {
            self.active_execution = None;
        }

        let slot = self.response_slots.entry(source_request_id).or_default();
        match result {
            Ok(resp) => {
                let status = resp.status_label();
                let time = format_duration_display(resp.elapsed);
                slot.set_response(resp);
                if source_request_id == self.store.active_request_id() {
                    self.sync_active_response_editors(window, cx);
                    self.ensure_response_view_prepared(cx);
                    self.set_status(format!("Response received: {status} in {time}."), cx);
                } else {
                    self.set_status(
                        format!("Background request finished: {status} ({time})."),
                        cx,
                    );
                }
            }
            Err(err) => {
                let title = err.kind.title().to_string();
                slot.set_error(err);
                if source_request_id == self.store.active_request_id() {
                    self.set_status(title, cx);
                } else {
                    self.set_status(format!("Background request failed: {title}."), cx);
                }
            }
        }
        cx.notify();
    }

    /// Отменяет текущее выполнение HTTP-запроса.
    pub(super) fn cancel_active_request(&mut self, cx: &mut Context<Self>) {
        if let Some(exec) = &self.active_execution {
            exec.cancel.cancel();
            self.set_status("Cancelling request…", cx);
            cx.notify();
        }
    }

    /// Переключает режим просмотра панели Response и лениво запускает фоновую подготовку данных.
    pub(super) fn set_response_view_mode(
        &mut self,
        mode: ResponseViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.response_ui.mode = mode;
        self.sync_active_response_editors(window, cx);
        self.ensure_response_view_prepared(cx);
        cx.notify();
    }

    /// Синхронизирует `Pretty` и `Raw` редакторы с активным запросом только при изменении данных.
    fn sync_active_response_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let req_id = self.store.active_request_id();
        let Some(slot) = self.response_slots.get(&req_id) else {
            return;
        };
        let resp_gen = slot.response_gen;
        if let Some(resp) = &slot.response
            && self.response_ui.mode == ResponseViewMode::Raw
            && let Some(raw_text) = resp.body_as_utf8()
        {
            self.response_ui
                .sync_raw_editor(req_id, resp_gen, raw_text, window, cx);
        }
        if self.response_ui.mode == ResponseViewMode::Pretty
            && let PrettyState::Ready(payload) = &slot.pretty
        {
            self.response_ui
                .sync_pretty_editor(req_id, resp_gen, payload, window, cx);
        }
    }

    /// Запускает фоновое форматирование JSON/XML или построение дерева только для активной вкладки.
    fn ensure_response_view_prepared(&mut self, cx: &mut Context<Self>) {
        let req_id = self.store.active_request_id();
        let mode = self.response_ui.mode;
        let Some(slot) = self.response_slots.get_mut(&req_id) else {
            return;
        };
        let Some(resp) = slot.response.clone() else {
            return;
        };
        let resp_gen = slot.response_gen;

        match mode {
            ResponseViewMode::Pretty if matches!(slot.pretty, PrettyState::NotBuilt) => {
                slot.pretty = PrettyState::Building;
                let bg_resp = resp.clone();
                self._view_build_task = Some(cx.spawn(async move |this, cx| {
                    let payload = cx
                        .background_executor()
                        .spawn(async move { build_pretty_payload(&bg_resp) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if let Some(s) = app.response_slots.get_mut(&req_id)
                            && s.response_gen == resp_gen
                        {
                            s.pretty = PrettyState::Ready(payload);
                            cx.notify();
                        }
                    });
                }));
            }
            ResponseViewMode::Tree if matches!(slot.tree, TreeState::NotBuilt) => {
                slot.tree = TreeState::Building;
                let bg_resp = resp.clone();
                self._view_build_task = Some(cx.spawn(async move |this, cx| {
                    let tree_state = cx
                        .background_executor()
                        .spawn(async move { build_tree_state(&bg_resp) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if let Some(s) = app.response_slots.get_mut(&req_id)
                            && s.response_gen == resp_gen
                        {
                            s.tree = tree_state;
                            cx.notify();
                        }
                    });
                }));
            }
            _ => {}
        }
    }

    pub(super) fn toggle_response_tree_node(
        &mut self,
        request_id: RequestId,
        node_id: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(slot) = self.response_slots.get_mut(&request_id)
            && let TreeState::Ready(tree) = &mut slot.tree
        {
            tree.toggle(node_id);
            cx.notify();
        }
    }

    pub(super) fn collapse_response_tree(&mut self, request_id: RequestId, cx: &mut Context<Self>) {
        if let Some(slot) = self.response_slots.get_mut(&request_id)
            && let TreeState::Ready(tree) = &mut slot.tree
        {
            tree.collapse_all();
            cx.notify();
        }
    }

    pub(super) fn copy_response_tree_value(
        &mut self,
        request_id: RequestId,
        node_id: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = self
            .response_slots
            .get(&request_id)
            .and_then(|s| match &s.tree {
                TreeState::Ready(tree) => Some(tree.copy_value_for(node_id)),
                _ => None,
            })
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.set_status("Tree value copied to clipboard.", cx);
        cx.notify();
    }

    pub(super) fn copy_active_response(&mut self, cx: &mut Context<Self>) {
        let req_id = self.store.active_request_id();
        let Some(slot) = self.response_slots.get(&req_id) else {
            return;
        };
        let Some(resp) = &slot.response else {
            return;
        };
        let (text, label) = match self.response_ui.mode {
            ResponseViewMode::Headers => {
                let all = resp
                    .headers
                    .iter()
                    .map(|h| format!("{}: {}", h.name, h.value))
                    .collect::<Vec<_>>()
                    .join("\n");
                (all, "All response headers copied.")
            }
            ResponseViewMode::Pretty => {
                if let PrettyState::Ready(payload) = &slot.pretty {
                    (payload.text.clone(), "Pretty response copied.")
                } else if let Some(raw) = resp.body_as_utf8() {
                    (raw.to_string(), "Response body copied.")
                } else {
                    return;
                }
            }
            ResponseViewMode::Raw | ResponseViewMode::Tree => {
                let Some(raw) = resp.body_as_utf8() else {
                    return;
                };
                (raw.to_string(), "Raw response copied.")
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status(label, cx);
        cx.notify();
    }

    pub(super) fn open_response_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.response_ui.mode {
            ResponseViewMode::Pretty => {
                self.response_ui.pretty_editor.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.open_search(false, cx);
                });
            }
            ResponseViewMode::Raw => {
                self.response_ui.raw_editor.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.open_search(false, cx);
                });
            }
            _ => {}
        }
    }

    /// Открывает форму создания переменной из текущего выделения в редакторе шаблона.
    fn open_create_variable_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_mode != WorkspaceViewMode::Template {
            self.set_status("Switch to Template view to create a variable.", cx);
            cx.notify();
            return;
        }

        // Перед чтением выделения синхронизируем текст, чтобы смещения байт гарантированно совпадали.
        let current_text = self.template_editor.read(cx).value().to_string();
        self.store.active_request_mut().sync_template(current_text);

        let range = self.template_editor.read(cx).selected_range();
        let Ok(selected) = self
            .store
            .active_request()
            .slice_checked(&range)
            .map(ToString::to_string)
        else {
            self.set_status("Select a non-empty value in the editor first.", cx);
            cx.notify();
            return;
        };

        let suggested_type = guess_variable_type(&selected);
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. token, feed_id, date_from"));
        let sub = cx.subscribe(&name_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::CreateVariable { error, .. }) = &mut this.modal
            {
                let value = state.read(cx).value();
                *error = if value.is_empty() {
                    None
                } else {
                    validate_variable_name(&value).err().map(|e| e.message())
                };
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| state.focus(window, cx));

        self.modal = Some(ActiveModal::CreateVariable {
            selection_range: Some(range),
            selected_text: selected,
            name_input,
            var_type: suggested_type,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    /// Открывает форму создания переменной для уже написанного в тексте `{{name}}`.
    fn open_define_placeholder(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Variable name")
                .default_value(name)
        });
        let sub = cx.subscribe(&name_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::CreateVariable { error, .. }) = &mut this.modal
            {
                let value = state.read(cx).value();
                *error = validate_variable_name(&value).err().map(|e| e.message());
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| state.focus(window, cx));

        self.modal = Some(ActiveModal::CreateVariable {
            selection_range: None,
            selected_text: String::new(),
            name_input,
            var_type: VariableType::Text,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    /// Подтверждает создание переменной и заменяет выделенный фрагмент одним шагом Undo.
    fn submit_create_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::CreateVariable {
            selection_range,
            name_input,
            var_type,
            ..
        }) = &self.modal
        else {
            return;
        };
        let selection_range = selection_range.clone();
        let var_type = *var_type;
        let name = name_input.read(cx).value().to_string();

        if let Err(err) = validate_variable_name(&name) {
            if let Some(ActiveModal::CreateVariable { error, .. }) = &mut self.modal {
                *error = Some(err.message());
            }
            cx.notify();
            return;
        }

        // Вариант 1: пользователь определяет уже введённый вручную плейсхолдер `{{name}}`.
        let Some(range) = selection_range else {
            match self
                .store
                .active_request_mut()
                .define_variable(&name, var_type, "")
            {
                Ok(()) => {
                    self.modal = None;
                    self.right_panel_open = true;
                    self.sync_variable_inputs(window, cx);
                    self.refresh_resolved_editor(window, cx);
                    self.set_status(format!("Defined variable '{{{{{name}}}}}'."), cx);
                    self.template_editor
                        .update(cx, |state, cx| state.focus(window, cx));
                    cx.notify();
                }
                Err(err) => {
                    if let Some(ActiveModal::CreateVariable { error, .. }) = &mut self.modal {
                        *error = Some(err.to_string());
                    }
                    cx.notify();
                }
            }
            return;
        };

        // Вариант 2: основной сценарий — выделенный текст заменяется на `{{name}}`.
        let result = self
            .store
            .active_request_mut()
            .create_variable(range, &name, var_type);

        match result {
            Ok(CreateVariableOutcome::Created { name, edit }) => {
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(edit.range, edit.replacement)], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;

                self.modal = None;
                self.right_panel_open = true;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.set_status(format!("Created {var_type} variable '{{{{{name}}}}}'."), cx);
                cx.notify();
            }
            Ok(CreateVariableOutcome::AlreadyExists {
                name,
                existing_type,
            }) => {
                if let Some(ActiveModal::CreateVariable { error, .. }) = &mut self.modal {
                    *error = Some(format!(
                        "Variable '{name}' already exists ({existing_type}). Click \"Use existing\" to reuse it."
                    ));
                }
                cx.notify();
            }
            Err(err) => {
                if let Some(ActiveModal::CreateVariable { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    /// Подставляет ссылку на уже существующую переменную вместо выделенного текста.
    fn submit_reuse_existing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::CreateVariable {
            selection_range: Some(range),
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let range = range.clone();
        let name = name_input.read(cx).value().to_string();

        match self.store.active_request_mut().reuse_variable(range, &name) {
            Ok(edit) => {
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(edit.range, edit.replacement)], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;

                self.modal = None;
                self.right_panel_open = true;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.set_status(format!("Reused existing variable '{{{{{name}}}}}'."), cx);
                cx.notify();
            }
            Err(err) => {
                if let Some(ActiveModal::CreateVariable { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    /// Открывает форму переименования переменной.
    fn open_rename_variable(
        &mut self,
        old_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = old_name.clone();
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("New variable name")
                .default_value(initial)
        });
        let sub = cx.subscribe(&name_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::RenameVariable { error, .. }) = &mut this.modal
            {
                let value = state.read(cx).value();
                *error = validate_variable_name(&value).err().map(|e| e.message());
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });

        self.modal = Some(ActiveModal::RenameVariable {
            old_name,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    /// Применяет переименование переменной ко всем её вхождениям одним шагом Undo.
    fn submit_rename_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::RenameVariable {
            old_name,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let old_name = old_name.clone();
        let new_name = name_input.read(cx).value().to_string();

        match self
            .store
            .active_request_mut()
            .rename_variable(&old_name, &new_name)
        {
            Ok(edits) => {
                if !edits.is_empty() {
                    self.suppress_editor_sync = true;
                    self.template_editor.update(cx, |state, cx| {
                        state.replace_ranges(edits, window, cx);
                        state.focus(window, cx);
                    });
                    self.suppress_editor_sync = false;
                }
                self.var_inputs.remove(&old_name);
                self.var_subscriptions.remove(&old_name);
                self.var_input_types.remove(&old_name);

                self.modal = None;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.set_status(
                    format!("Renamed '{{{{{old_name}}}}}' to '{{{{{new_name}}}}}'."),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                if let Some(ActiveModal::RenameVariable { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    /// Открывает компактную форму переименования запроса.
    fn open_rename_request(
        &mut self,
        request_id: RequestId,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Request name")
                .default_value(current_name)
        });
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::RenameRequest { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });

        self.modal = Some(ActiveModal::RenameRequest {
            request_id,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    /// Сохраняет новое имя запроса.
    fn submit_rename_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::RenameRequest {
            request_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let request_id = *request_id;
        let new_name = name_input.read(cx).value().to_string();

        match self.store.rename_request(request_id, &new_name) {
            Ok(()) => {
                self.modal = None;
                self.template_editor
                    .update(cx, |state, cx| state.focus(window, cx));
                cx.notify();
            }
            Err(err) => {
                if let Some(ActiveModal::RenameRequest { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    /// Закрывает модальную форму и возвращает фокус в активный редактор.
    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        match self.view_mode {
            WorkspaceViewMode::Template => self
                .template_editor
                .update(cx, |state, cx| state.focus(window, cx)),
            WorkspaceViewMode::Resolved => self
                .resolved_editor
                .update(cx, |state, cx| state.focus(window, cx)),
        }
        cx.notify();
    }

    /// Рендерит верхнюю панель приложения с названием запроса и действиями.
    fn render_top_bar(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.store.active_request();
        let active_id = active.id;
        let active_name = active.name.clone();
        let active_name_for_rename = active_name.clone();

        div()
            .h(px(42.0))
            .flex_none()
            .w_full()
            .bg(colors.sidebar_bg)
            .border_b_1()
            .border_color(colors.border)
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Button::new("toggle-left-panel")
                            .ghost()
                            .xsmall()
                            .icon(if self.left_panel_open {
                                IconName::PanelLeftClose
                            } else {
                                IconName::PanelLeft
                            })
                            .tooltip(if self.left_panel_open {
                                "Hide Requests panel (Ctrl+B)"
                            } else {
                                "Show Requests panel (Ctrl+B)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.left_panel_open = !this.left_panel_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(colors.accent_soft)
                            .child(
                                Icon::new(IconName::SquareTerminal)
                                    .size(px(13.0))
                                    .text_color(colors.accent),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(colors.accent)
                                    .child("CurlForge"),
                            ),
                    )
                    .child(div().text_xs().text_color(colors.text_muted).child("/"))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(colors.text_primary)
                            .child(active_name),
                    )
                    .child(
                        Button::new("rename-request")
                            .ghost()
                            .xsmall()
                            .icon(LucideIcon::Pencil)
                            .tooltip("Rename request")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_rename_request(
                                    active_id,
                                    active_name_for_rename.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when_some(
                        self.active_execution.as_ref().map(|e| e.elapsed),
                        |el, elapsed| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(colors.accent_soft)
                                    .text_xs()
                                    .text_color(colors.accent)
                                    .child(format_duration_display(elapsed)),
                            )
                        },
                    )
                    .child(if self.active_execution.is_some() {
                        Button::new("cancel-request")
                            .danger()
                            .xsmall()
                            .icon(LucideIcon::Square)
                            .label("Cancel")
                            .tooltip("Cancel active request")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_active_request(cx);
                            }))
                    } else {
                        Button::new("send-request")
                            .primary()
                            .xsmall()
                            .icon(LucideIcon::Send)
                            .label("Send")
                            .tooltip("Send HTTP request via system curl (Ctrl+Enter)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_active_request(window, cx);
                            }))
                    })
                    .child(div().w(px(1.0)).h(px(18.0)).bg(colors.border).mx(px(2.0)))
                    .child(
                        Button::new("toggle-layout")
                            .ghost()
                            .xsmall()
                            .icon(match self.response_layout {
                                ResponseLayout::Bottom => IconName::PanelRight,
                                ResponseLayout::Right => IconName::PanelBottom,
                            })
                            .tooltip(match self.response_layout {
                                ResponseLayout::Bottom => "Switch to side-by-side layout",
                                ResponseLayout::Right => "Switch to stacked layout",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.response_layout = match this.response_layout {
                                    ResponseLayout::Bottom => ResponseLayout::Right,
                                    ResponseLayout::Right => ResponseLayout::Bottom,
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("toggle-right-panel")
                            .ghost()
                            .xsmall()
                            .icon(if self.right_panel_open {
                                IconName::PanelRightClose
                            } else {
                                IconName::PanelRight
                            })
                            .tooltip(if self.right_panel_open {
                                "Hide Variables panel (Ctrl+Shift+B)"
                            } else {
                                "Show Variables panel (Ctrl+Shift+B)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.right_panel_open = !this.right_panel_open;
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Рендерит левую панель списка запросов.
    fn render_requests_panel(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_id = self.store.active_request_id();
        let rows: Vec<_> = self
            .store
            .requests()
            .iter()
            .map(|req| (req.id, req.name.clone(), req.active_variables().len()))
            .collect();

        div()
            .size_full()
            .bg(colors.sidebar_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.0))
                    .flex_none()
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child("REQUESTS"),
                    )
                    .child(
                        Button::new("new-request-btn")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("New request (Ctrl+N)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_new_request(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("requests-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .p(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(rows.into_iter().map(|(id, name, var_count)| {
                        let is_active = id == active_id;
                        div()
                            .id(("req-row", id.0 as usize))
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .when(is_active, |el| {
                                el.bg(colors.active_row)
                                    .border_l_2()
                                    .border_color(colors.accent)
                            })
                            .when(!is_active, |el| el.hover(|s| s.bg(colors.hover_row)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_request(id, window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::BOLD)
                                            .text_color(if is_active {
                                                colors.accent
                                            } else {
                                                colors.text_muted
                                            })
                                            .child("cURL"),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .truncate()
                                            .text_color(if is_active {
                                                colors.text_primary
                                            } else {
                                                colors.text_secondary
                                            })
                                            .child(name),
                                    ),
                            )
                            .when(var_count > 0, |el| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(colors.accent_soft)
                                        .text_xs()
                                        .text_color(colors.accent)
                                        .child(var_count.to_string()),
                                )
                            })
                    })),
            )
            .child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(colors.border)
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child("Stored in memory · Stage 2"),
            )
    }

    /// Рендерит центральную область: панель переключения Template/Resolved, редактор и Response.
    fn render_workspace(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let editor_section = self.render_editor_pane(colors, cx);
        let active_req_id = self.store.active_request_id();
        let is_running_this = self
            .active_execution
            .as_ref()
            .is_some_and(|e| e.request_id == active_req_id);
        let running_elapsed = self
            .active_execution
            .as_ref()
            .filter(|e| e.request_id == active_req_id)
            .map(|e| e.elapsed);
        let response_section = render_response_panel(
            ResponseRenderInput {
                colors,
                active_request_id: active_req_id,
                is_running_this_request: is_running_this,
                running_elapsed,
                slot: self.response_slots.get(&active_req_id),
                ui: &self.response_ui,
            },
            cx,
        );

        div()
            .size_full()
            .bg(colors.app_bg)
            .child(match self.response_layout {
                ResponseLayout::Bottom => v_resizable("workspace-split-vertical")
                    .child(
                        resizable_panel()
                            .size(px(440.0))
                            .size_range(px(180.0)..px(1200.0))
                            .child(editor_section),
                    )
                    .child(
                        resizable_panel()
                            .size(px(170.0))
                            .size_range(px(90.0)..px(600.0))
                            .child(response_section),
                    ),
                ResponseLayout::Right => h_resizable("workspace-split-horizontal")
                    .child(
                        resizable_panel()
                            .size(px(560.0))
                            .size_range(px(260.0)..px(1400.0))
                            .child(editor_section),
                    )
                    .child(
                        resizable_panel()
                            .size(px(280.0))
                            .size_range(px(180.0)..px(900.0))
                            .child(response_section),
                    ),
            })
    }

    /// Рендерит область редактора cURL с тулбаром и контекстным меню.
    fn render_editor_pane(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_template = self.view_mode == WorkspaceViewMode::Template;
        let validation = self.store.active_request().validate_resolved();
        let copy_blocked = !is_template && !validation.can_copy();
        let copy_tooltip: SharedString = if is_template {
            "Copy template cURL (Ctrl+Shift+C)".into()
        } else if copy_blocked {
            let reason = validation
                .issues
                .first()
                .map_or("Resolve errors before copying.".to_string(), |i| {
                    i.message()
                });
            format!("Copy disabled: {reason}").into()
        } else if validation.contains_secrets() {
            "Copy resolved cURL (contains real secret values)".into()
        } else {
            "Copy resolved cURL (Ctrl+Shift+C)".into()
        };
        let template_state_for_menu = self.template_editor.clone();
        let active_editor = if is_template {
            self.template_editor.clone()
        } else {
            self.resolved_editor.clone()
        };

        div()
            .size_full()
            .bg(colors.editor_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.0))
                    .flex_none()
                    .px(px(10.0))
                    .bg(colors.panel_header_bg)
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        // Переключатель Template / Resolved.
                        div()
                            .flex()
                            .items_center()
                            .p(px(2.0))
                            .rounded(px(6.0))
                            .bg(colors.editor_bg)
                            .border_1()
                            .border_color(colors.border)
                            .gap(px(2.0))
                            .child(
                                Button::new("mode-template")
                                    .xsmall()
                                    .when(is_template, |b| b.secondary())
                                    .when(!is_template, |b| b.ghost())
                                    .icon(IconName::FileText)
                                    .label("Template")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.view_mode = WorkspaceViewMode::Template;
                                        this.template_editor
                                            .update(cx, |s, cx| s.focus(window, cx));
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mode-resolved")
                                    .xsmall()
                                    .when(!is_template, |b| b.secondary())
                                    .when(is_template, |b| b.ghost())
                                    .icon(LucideIcon::Braces)
                                    .label("Resolved")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.view_mode = WorkspaceViewMode::Resolved;
                                        this.refresh_resolved_editor(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when(is_template, |el| {
                                el.child(
                                    Button::new("create-var-toolbar")
                                        .ghost()
                                        .xsmall()
                                        .icon(LucideIcon::Braces)
                                        .label("Variable")
                                        .tooltip("Create variable from selection (Ctrl+Shift+E)")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_create_variable_from_selection(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("format-curl-btn")
                                        .ghost()
                                        .xsmall()
                                        .icon(LucideIcon::WandSparkles)
                                        .label("Format")
                                        .tooltip("Format cURL command into multiple lines (Ctrl+Shift+F)")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.format_active_template(window, cx);
                                        })),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).bg(colors.border).mx(px(2.0)))
                                .child(
                                    Button::new("undo-btn")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Undo2)
                                        .tooltip("Undo (Ctrl+Z)")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let handle = this.template_editor.focus_handle(cx);
                                            handle.focus(window, cx);
                                            window.dispatch_action(Box::new(Undo), cx);
                                        })),
                                )
                                .child(
                                    Button::new("redo-btn")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Redo2)
                                        .tooltip("Redo (Ctrl+Shift+Z / Ctrl+Y)")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let handle = this.template_editor.focus_handle(cx);
                                            handle.focus(window, cx);
                                            window.dispatch_action(Box::new(Redo), cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("find-btn")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Search)
                                    .tooltip("Find in editor (Ctrl+F)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let target = match this.view_mode {
                                            WorkspaceViewMode::Template => &this.template_editor,
                                            WorkspaceViewMode::Resolved => &this.resolved_editor,
                                        };
                                        target.update(cx, |state, cx| {
                                            state.focus(window, cx);
                                            state.open_search(false, cx);
                                        });
                                    })),
                            )
                            .child(
                                Button::new("copy-btn")
                                    .secondary()
                                    .xsmall()
                                    .disabled(copy_blocked)
                                    .icon(if self.copied_recently {
                                        IconName::Check
                                    } else {
                                        IconName::Copy
                                    })
                                    .label(if self.copied_recently {
                                        "Copied"
                                    } else {
                                        "Copy"
                                    })
                                    .tooltip(copy_tooltip)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_current_view(cx);
                                    })),
                            ),
                    ),
            )
            .when(!is_template && !validation.issues.is_empty(), |el| {
                el.child(
                    div()
                        .id("resolved-issues-banner")
                        .px(px(12.0))
                        .py(px(6.0))
                        .bg(rgb(0x2d1618))
                        .border_b_1()
                        .border_color(rgb(0x5c272c))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(validation.issues.iter().map(|issue| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(13.0))
                                        .text_color(colors.danger),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(colors.danger)
                                        .child(issue.message()),
                                )
                        })),
                )
            })
            .when(
                !is_template && validation.can_copy() && validation.contains_secrets(),
                |el| {
                    el.child(
                        div()
                            .id("resolved-secrets-notice")
                            .px(px(12.0))
                            .py(px(5.0))
                            .bg(rgb(0x1f1c14))
                            .border_b_1()
                            .border_color(rgb(0x3f3620))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Icon::new(LucideIcon::Lock)
                                    .size(px(12.0))
                                    .text_color(colors.warning),
                            )
                            .child(div().text_xs().text_color(colors.warning).child(
                                "Contains real secret values — avoid sharing the copied command.",
                            )),
                    )
                },
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .capture_action(cx.listener(|this, _: &Undo, window, cx| {
                        this.capture_history_direction(HistoryDirection::Undo, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Redo, window, cx| {
                        this.capture_history_direction(HistoryDirection::Redo, window, cx);
                    }))
                    .child(
                        Editor::new(&active_editor)
                            .size_full()
                            .bordered(false)
                            .readonly(!is_template)
                            .aria_label(if is_template {
                                "cURL template editor"
                            } else {
                                "Resolved cURL preview"
                            })
                            .when(is_template, |editor| {
                                editor.context_menu(move |menu, _, cx| {
                                    let state = template_state_for_menu.read(cx);
                                    let caps = state.context_menu_capabilities();
                                    let has_selection = !state.selected_range().is_empty();
                                    let editable = !caps.is_disabled() && !caps.is_readonly();
                                    menu.menu_with_icon_and_disabled(
                                        "Create variable…",
                                        LucideIcon::Braces,
                                        Box::new(CreateVariableAction),
                                        !has_selection,
                                    )
                                    .separator()
                                    .menu_with_disabled("Undo", !editable, Box::new(Undo))
                                    .menu_with_disabled("Redo", !editable, Box::new(Redo))
                                    .separator()
                                    .menu_with_disabled(
                                        "Cut",
                                        !(editable && caps.is_copyable()),
                                        Box::new(Cut),
                                    )
                                    .menu_with_disabled("Copy", !caps.is_copyable(), Box::new(Copy))
                                    .menu_with_disabled("Paste", !editable, Box::new(Paste))
                                    .separator()
                                    .menu("Select All", Box::new(SelectAll))
                                    .menu_with_icon(
                                        "Find…",
                                        IconName::Search,
                                        Box::new(Search),
                                    )
                                })
                            }),
                    ),
            )
    }

    /// Рендерит правую панель переменных текущего запроса.
    fn render_variables_panel(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let req = self.store.active_request();
        let active_vars: Vec<(String, VariableType, String)> = req
            .active_variables()
            .into_iter()
            .map(|(def, val)| (def.name.clone(), def.var_type, val.as_str().to_string()))
            .collect();
        let unused_vars: Vec<(String, VariableType)> = req
            .unused_variables()
            .into_iter()
            .map(|(def, _)| (def.name.clone(), def.var_type))
            .collect();
        let undefined_vars = req.undefined_placeholders();
        let active_count = active_vars.len();

        div()
            .size_full()
            .bg(colors.sidebar_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.0))
                    .flex_none()
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(colors.text_muted)
                                    .child("VARIABLES"),
                            )
                            .when(active_count > 0, |el| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(colors.accent_soft)
                                        .text_xs()
                                        .text_color(colors.accent)
                                        .child(active_count.to_string()),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .id("variables-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .when(
                        active_vars.is_empty()
                            && unused_vars.is_empty()
                            && undefined_vars.is_empty(),
                        |el| {
                            el.child(
                                div()
                                    .p(px(12.0))
                                    .rounded(px(8.0))
                                    .bg(colors.editor_bg)
                                    .border_1()
                                    .border_color(colors.border)
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(colors.text_secondary)
                                            .child("No variables yet"),
                                    )
                                    .child(div().text_xs().text_color(colors.text_muted).child(
                                        "1. Select a token, ID, or date in the cURL editor.",
                                    ))
                                    .child(
                                        div().text_xs().text_color(colors.text_muted).child(
                                            "2. Right-click and choose \"Create variable…\".",
                                        ),
                                    )
                                    .child(div().text_xs().text_color(colors.text_muted).child(
                                        "3. Edit values here without changing the template.",
                                    )),
                            )
                        },
                    )
                    .children(active_vars.into_iter().enumerate().map(
                        |(idx, (name, var_type, value))| {
                            let validation_err = var_type.validate_value(&value).err();
                            let name_for_rename = name.clone();
                            let input_entity = self.var_inputs.get(&name).cloned();
                            div()
                                .id(("var-card", idx))
                                .p(px(10.0))
                                .rounded(px(7.0))
                                .bg(colors.editor_bg)
                                .border_1()
                                .border_color(if validation_err.is_some() {
                                    colors.danger
                                } else {
                                    colors.border
                                })
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .min_w_0()
                                                .child(
                                                    Icon::new(icon_for_type(var_type))
                                                        .size(px(12.0))
                                                        .text_color(colors.text_muted),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                        .text_color(rgb(0x5eead4))
                                                        .truncate()
                                                        .child(format!("{{{{{name}}}}}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(colors.elevated_bg)
                                                        .text_xs()
                                                        .text_color(colors.text_muted)
                                                        .child(var_type.label()),
                                                )
                                                .child(
                                                    Button::new(("rename-var", idx))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(LucideIcon::Pencil)
                                                        .tooltip("Rename variable")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.open_rename_variable(
                                                                    name_for_rename.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .when_some(input_entity, |el, input| {
                                    el.child(
                                        Input::new(&input)
                                            .small()
                                            .when(var_type == VariableType::Secret, |inp| {
                                                inp.mask_toggle()
                                            })
                                            .when(var_type != VariableType::Secret, |inp| {
                                                inp.cleanable(true)
                                            }),
                                    )
                                })
                                .when_some(validation_err, |el, msg| {
                                    el.child(div().text_xs().text_color(colors.danger).child(msg))
                                })
                        },
                    ))
                    .when(!undefined_vars.is_empty(), |el| {
                        el.child(
                            div()
                                .mt(px(4.0))
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(colors.warning)
                                .child("UNDEFINED IN TEMPLATE"),
                        )
                        .children(
                            undefined_vars.into_iter().enumerate().map(|(idx, name)| {
                                let name_for_define = name.clone();
                                div()
                                    .id(("undef-var", idx))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(rgb(0x2a2114))
                                    .border_1()
                                    .border_color(rgb(0x4b3818))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(colors.warning)
                                            .child(format!("{{{{{name}}}}}")),
                                    )
                                    .child(
                                        Button::new(("define-var", idx))
                                            .secondary()
                                            .xsmall()
                                            .label("Define")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_define_placeholder(
                                                    name_for_define.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                            }),
                        )
                    })
                    .when(!unused_vars.is_empty(), |el| {
                        el.child(
                            div()
                                .mt(px(4.0))
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(colors.text_muted)
                                .child("UNUSED (KEPT FOR REDO)"),
                        )
                        .children(unused_vars.into_iter().enumerate().map(
                            |(idx, (name, var_type))| {
                                let name_for_remove = name.clone();
                                div()
                                    .id(("unused-var", idx))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(colors.editor_bg)
                                    .border_1()
                                    .border_color(colors.border)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(colors.text_muted)
                                                    .child(name),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(colors.text_muted)
                                                    .child(format!("({})", var_type.label())),
                                            ),
                                    )
                                    .child(
                                        Button::new(("remove-unused", idx))
                                            .ghost()
                                            .xsmall()
                                            .icon(LucideIcon::Trash)
                                            .tooltip("Remove unused variable")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this
                                                    .store
                                                    .active_request_mut()
                                                    .remove_unused_variable(&name_for_remove);
                                                this.var_inputs.remove(&name_for_remove);
                                                this.var_subscriptions.remove(&name_for_remove);
                                                this.var_input_types.remove(&name_for_remove);
                                                cx.notify();
                                            })),
                                    )
                            },
                        ))
                    }),
            )
    }

    /// Рендерит компактную строку состояния внизу окна.
    fn render_status_bar(
        &self,
        colors: &SurfaceColors,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mode_label = match self.view_mode {
            WorkspaceViewMode::Template => "Template (editable)",
            WorkspaceViewMode::Resolved => "Resolved (read-only)",
        };
        let active_vars = self.store.active_request().active_variables().len();
        let cursor = match self.view_mode {
            WorkspaceViewMode::Template => self.template_editor.read(cx).cursor_position(),
            WorkspaceViewMode::Resolved => self.resolved_editor.read(cx).cursor_position(),
        };

        div()
            .h(px(24.0))
            .flex_none()
            .w_full()
            .px(px(12.0))
            .bg(colors.sidebar_bg)
            .border_t_1()
            .border_color(colors.border)
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(colors.text_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(mode_label)
                    .child(format!("Variables: {active_vars}"))
                    .child(format!(
                        "Ln {}, Col {}",
                        cursor.line + 1,
                        cursor.character + 1
                    )),
            )
            .child(
                div()
                    .text_color(if self.status_notice.is_some() {
                        colors.accent
                    } else {
                        colors.text_muted
                    })
                    .child(self.status_notice.clone().unwrap_or_else(|| {
                        "Select text & right-click to create a variable".to_string()
                    })),
            )
    }

    /// Рендерит компактную модальную форму поверх редактора.
    fn render_modal(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let modal = self.modal.as_ref()?;
        let body = match modal {
            ActiveModal::CreateVariable {
                selection_range,
                selected_text,
                name_input,
                var_type,
                error,
                ..
            } => {
                let current_name = name_input.read(cx).value().to_string();
                let existing_type = self
                    .store
                    .active_request()
                    .definition(&current_name)
                    .map(|d| d.var_type);
                let can_reuse = selection_range.is_some() && existing_type.is_some();
                let preview = if *var_type == VariableType::Secret {
                    let count = selected_text.chars().count();
                    format!("•••••• ({count} chars — hidden as Secret)")
                } else if selected_text.chars().count() > 48 {
                    let truncated: String = selected_text.chars().take(48).collect();
                    format!("{truncated}…")
                } else {
                    selected_text.clone()
                };
                let selected_var_type = *var_type;
                let has_selection = selection_range.is_some();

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
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(LucideIcon::Braces)
                                            .size(px(15.0))
                                            .text_color(colors.accent),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(colors.text_primary)
                                            .child(if has_selection {
                                                "Create variable"
                                            } else {
                                                "Define variable"
                                            }),
                                    ),
                            )
                            .child(
                                Button::new("modal-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_modal(window, cx);
                                    })),
                            ),
                    )
                    .when(has_selection, |el| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(colors.editor_bg)
                                .border_1()
                                .border_color(colors.border)
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(colors.text_muted)
                                        .child("Selected value"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(colors.text_primary)
                                        .child(preview),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(colors.text_secondary)
                                    .child("Variable name"),
                            )
                            .child(Input::new(name_input).small()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .text_color(colors.text_secondary)
                                    .child("Type"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children(VariableType::ALL.into_iter().enumerate().map(
                                        |(idx, vt)| {
                                            let active = vt == selected_var_type;
                                            Button::new(("type-pill", idx))
                                                .xsmall()
                                                .when(active, |b| b.primary())
                                                .when(!active, |b| b.secondary())
                                                .icon(icon_for_type(vt))
                                                .label(vt.label())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(ActiveModal::CreateVariable {
                                                        var_type,
                                                        ..
                                                    }) = &mut this.modal
                                                    {
                                                        *var_type = vt;
                                                        cx.notify();
                                                    }
                                                }))
                                        },
                                    )),
                            ),
                    )
                    .when_some(existing_type, |el, existing| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(0x2a2114))
                                .border_1()
                                .border_color(rgb(0x4b3818))
                                .text_xs()
                                .text_color(colors.warning)
                                .child(format!(
                                    "Variable '{current_name}' already exists ({existing}). Reuse it instead of creating a duplicate."
                                )),
                        )
                    })
                    .when_some(error.clone(), |el, msg| {
                        el.child(div().text_xs().text_color(colors.danger).child(msg))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                Button::new("create-var-cancel")
                                    .ghost()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_modal(window, cx);
                                    })),
                            )
                            .when(can_reuse, |el| {
                                el.child(
                                    Button::new("create-var-reuse")
                                        .secondary()
                                        .small()
                                        .label(format!("Use existing '{current_name}'"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_reuse_existing(window, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("create-var-submit")
                                    .primary()
                                    .small()
                                    .disabled(existing_type.is_some())
                                    .label(if has_selection { "Create" } else { "Define" })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_create_variable(window, cx);
                                    })),
                            ),
                    )
            }
            ActiveModal::RenameVariable {
                old_name,
                name_input,
                error,
                ..
            } => div()
                .w(px(360.0))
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
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(colors.text_primary)
                        .child(format!("Rename variable '{{{{{old_name}}}}}'")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.text_muted)
                        .child("Updates every matching occurrence in the template."),
                )
                .child(Input::new(name_input).small())
                .when_some(error.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(colors.danger).child(msg))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            Button::new("rename-var-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("rename-var-submit")
                                .primary()
                                .small()
                                .label("Rename")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_rename_variable(window, cx);
                                })),
                        ),
                ),
            ActiveModal::RenameRequest {
                name_input, error, ..
            } => div()
                .w(px(340.0))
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
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(colors.text_primary)
                        .child("Rename request"),
                )
                .child(Input::new(name_input).small())
                .when_some(error.clone(), |el, msg| {
                    el.child(div().text_xs().text_color(colors.danger).child(msg))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            Button::new("rename-req-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("rename-req-submit")
                                .primary()
                                .small()
                                .label("Save")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_rename_request(window, cx);
                                })),
                        ),
                ),
        };

        Some(
            div()
                .id("modal-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui_kit::hsla(0.0, 0.0, 0.0, 0.55))
                .flex()
                .items_start()
                .justify_center()
                .pt(px(88.0))
                .on_key_down(
                    cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => this.close_modal(window, cx),
                            "enter" => match &this.modal {
                                Some(ActiveModal::CreateVariable { .. }) => {
                                    this.submit_create_variable(window, cx)
                                }
                                Some(ActiveModal::RenameVariable { .. }) => {
                                    this.submit_rename_variable(window, cx)
                                }
                                Some(ActiveModal::RenameRequest { .. }) => {
                                    this.submit_rename_request(window, cx)
                                }
                                None => {}
                            },
                            _ => {}
                        }
                    }),
                )
                .child(body)
                .into_any_element(),
        )
    }
}

impl Focusable for CurlForgeApp {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CurlForgeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Синхронизируем редакторы ответа, если фоновая задача только что завершила форматирование.
        self.sync_active_response_editors(window, cx);
        let colors = SurfaceColors::dark();
        let top_bar = self.render_top_bar(&colors, cx);
        let workspace = self.render_workspace(&colors, cx);

        let mut main_split = h_resizable("main-layout-split");
        if self.left_panel_open {
            main_split = main_split.child(
                resizable_panel()
                    .size(px(210.0))
                    .size_range(px(160.0)..px(360.0))
                    .child(self.render_requests_panel(&colors, cx)),
            );
        }
        main_split = main_split.child(
            resizable_panel()
                .size(px(740.0))
                .size_range(px(360.0)..px(2400.0))
                .child(workspace),
        );
        if self.right_panel_open {
            main_split = main_split.child(
                resizable_panel()
                    .size(px(290.0))
                    .size_range(px(220.0)..px(460.0))
                    .child(self.render_variables_panel(&colors, cx)),
            );
        }

        let modal = self.render_modal(&colors, cx);
        let status_bar = self.render_status_bar(&colors, cx);

        div()
            .id("curlforge-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(colors.app_bg)
            .text_color(colors.text_primary)
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &CreateVariableAction, window, cx| {
                this.open_create_variable_from_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyCurrent, _, cx| {
                this.copy_current_view(cx);
            }))
            .on_action(cx.listener(|this, _: &NewRequestAction, window, cx| {
                this.create_new_request(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLeftPanel, _, cx| {
                this.left_panel_open = !this.left_panel_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, _, cx| {
                this.right_panel_open = !this.right_panel_open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ApplyFind, window, cx| {
                let target = match this.view_mode {
                    WorkspaceViewMode::Template => &this.template_editor,
                    WorkspaceViewMode::Resolved => &this.resolved_editor,
                };
                target.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.open_search(false, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &SendRequestAction, window, cx| {
                this.send_active_request(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatCurlAction, window, cx| {
                this.format_active_template(window, cx);
            }))
            .child(top_bar)
            .child(div().flex_1().min_h_0().w_full().child(main_split))
            .child(status_bar)
            .when_some(modal, |el, modal_el| el.child(modal_el))
    }
}

/// Подбирает подходящую иконку для типа переменной.
fn icon_for_type(var_type: VariableType) -> LucideIcon {
    match var_type {
        VariableType::Text => LucideIcon::Type,
        VariableType::Number => LucideIcon::Hash,
        VariableType::Date => LucideIcon::Calendar,
        VariableType::Secret => LucideIcon::Lock,
    }
}

/// Предлагает начальный тип переменной по выделенному тексту (пользователь может его изменить).
fn guess_variable_type(selected: &str) -> VariableType {
    if VariableType::Date.validate_value(selected).is_ok()
        && selected.len() == 10
        && selected.contains('-')
    {
        VariableType::Date
    } else if VariableType::Number.validate_value(selected).is_ok()
        && selected
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        && !selected.is_empty()
    {
        VariableType::Number
    } else {
        VariableType::Text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn create_rename_and_undo_redo_stay_synced_in_real_editor(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new);

        // Выделяем `12345` в редакторе и создаём переменную feed_id (Number).
        app.update_in(cx, |this, window, cx| {
            let text = this.template_editor.read(cx).value().to_string();
            let start = text.find("12345").expect("demo curl contains feed id");
            let end = start + "12345".len();
            this.template_editor.update(cx, |editor, cx| {
                editor.set_selected_range(start..end, cx);
                editor.focus(window, cx);
            });
            this.open_create_variable_from_selection(window, cx);
            if let Some(ActiveModal::CreateVariable {
                name_input,
                var_type,
                ..
            }) = &mut this.modal
            {
                *var_type = VariableType::Number;
                name_input.update(cx, |input, cx| input.set_value("feed_id", window, cx));
            }
            this.submit_create_variable(window, cx);

            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{feed_id}}")
            );
            assert_eq!(
                this.store.active_request().active_variables()[0].0.name,
                "feed_id"
            );

            // Переименовываем feed_id -> source_id и меняем значение на 99999.
            this.open_rename_variable("feed_id".to_string(), window, cx);
            if let Some(ActiveModal::RenameVariable { name_input, .. }) = &mut this.modal {
                name_input.update(cx, |input, cx| input.set_value("source_id", window, cx));
            }
            this.submit_rename_variable(window, cx);
            this.var_inputs["source_id"].update(cx, |input, cx| {
                input.set_value("99999", window, cx);
            });
            let _ = this
                .store
                .active_request_mut()
                .set_variable_value("source_id", "99999");

            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{source_id}}")
            );
            assert_eq!(
                this.store.active_request().active_variables()[0].0.name,
                "source_id"
            );
            assert_eq!(
                this.store.active_request().active_variables()[0].1.as_str(),
                "99999"
            );
        });

        cx.run_until_parked();

        // Undo переименования через настоящий dispatch действия Undo.
        cx.dispatch_action(Undo);
        cx.run_until_parked();
        app.read_with(cx, |this, cx| {
            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{feed_id}}")
            );
            let active = this.store.active_request().active_variables();
            assert_eq!(active.len(), 1);
            assert_eq!(active[0].0.name, "feed_id");
            assert_eq!(active[0].0.var_type, VariableType::Number);
            assert_eq!(active[0].1.as_str(), "99999");
        });

        // Undo создания переменной.
        cx.dispatch_action(Undo);
        cx.run_until_parked();
        app.read_with(cx, |this, cx| {
            assert!(this.template_editor.read(cx).value().contains("12345"));
            assert!(this.store.active_request().active_variables().is_empty());
            assert_eq!(this.store.active_request().unused_variables().len(), 1);
        });

        // Redo создания и Redo переименования.
        cx.dispatch_action(Redo);
        cx.dispatch_action(Redo);
        cx.run_until_parked();
        app.read_with(cx, |this, cx| {
            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{source_id}}")
            );
            let active = this.store.active_request().active_variables();
            assert_eq!(active.len(), 1);
            assert_eq!(active[0].0.name, "source_id");
            assert_eq!(active[0].1.as_str(), "99999");
        });
    }

    #[gpui_kit::test]
    fn resolved_copy_respects_validation_and_marks_secrets(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new);

        app.update_in(cx, |this, window, cx| {
            // Добавляем неопределённую переменную в шаблон.
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(
                    "curl 'https://api.example.com' -d 'x={{missing}}'",
                    window,
                    cx,
                );
            });
            this.store
                .active_request_mut()
                .sync_template("curl 'https://api.example.com' -d 'x={{missing}}'".into());

            // Template копируется даже с ошибками.
            cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into()));
            this.view_mode = WorkspaceViewMode::Template;
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some("curl 'https://api.example.com' -d 'x={{missing}}'".to_string())
            );

            // Resolved НЕ должен перезаписывать буфер обмена при ошибке.
            cx.write_to_clipboard(ClipboardItem::new_string("keep_me".into()));
            this.view_mode = WorkspaceViewMode::Resolved;
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some("keep_me".to_string())
            );
            assert!(
                this.status_notice
                    .as_deref()
                    .is_some_and(|s| s.contains("Cannot copy Resolved"))
            );

            // Определяем секрет — теперь Resolved копируется и предупреждает в статусе.
            this.store
                .active_request_mut()
                .define_variable("missing", VariableType::Secret, "real_secret_42")
                .unwrap();
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some(
                    "curl -q \\\n  --globoff \\\n  --proto '=http,https' \\\n  --proto-redir '=http,https' \\\n  'https://api.example.com' \\\n  -d 'x=real_secret_42' \\\n  --connect-timeout '10' \\\n  -m '60'"
                        .to_string()
                )
            );
            assert!(
                this.status_notice
                    .as_deref()
                    .is_some_and(|s| s.contains("real secret values"))
            );
        });
    }

    #[gpui_kit::test]
    fn supports_all_variable_types_reuse_request_switch_layout_and_search(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new);

        app.update_in(cx, |this, window, cx| {
            // Создаём переменные всех 4 типов на демо-запросе Statistics.
            let specs = [
                ("abc123xyz", "token", VariableType::Secret),
                ("12345", "feed_id", VariableType::Number),
                ("2026-12-25", "date_from", VariableType::Date),
                ("stats", "endpoint", VariableType::Text),
            ];
            for (needle, name, var_type) in specs {
                let text = this.template_editor.read(cx).value().to_string();
                let start = text.find(needle).expect("needle present in demo curl");
                let end = start + needle.len();
                this.template_editor.update(cx, |editor, cx| {
                    editor.set_selected_range(start..end, cx);
                    editor.focus(window, cx);
                });
                this.open_create_variable_from_selection(window, cx);
                if let Some(ActiveModal::CreateVariable {
                    name_input,
                    var_type: modal_type,
                    ..
                }) = &mut this.modal
                {
                    *modal_type = var_type;
                    name_input.update(cx, |input, cx| input.set_value(name, window, cx));
                }
                this.submit_create_variable(window, cx);
            }
            assert_eq!(this.store.active_request().active_variables().len(), 4);

            // Проверяем повторное использование существующей переменной (без перезаписи значения).
            let current = this.template_editor.read(cx).value().to_string();
            let extra = format!("{current} -d 'copy=999'");
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(extra.clone(), window, cx);
            });
            let start = extra.find("999").unwrap();
            let end = start + 3;
            this.template_editor.update(cx, |editor, cx| {
                editor.set_selected_range(start..end, cx);
            });
            this.open_create_variable_from_selection(window, cx);
            if let Some(ActiveModal::CreateVariable { name_input, .. }) = &mut this.modal {
                name_input.update(cx, |input, cx| input.set_value("feed_id", window, cx));
            }
            this.submit_reuse_existing(window, cx);
            assert_eq!(
                this.store
                    .active_request()
                    .active_variables()
                    .iter()
                    .find(|(d, _)| d.name == "feed_id")
                    .unwrap()
                    .1
                    .as_str(),
                "12345"
            );

            // Проверяем переключение запросов, панелей, компоновки и поиска.
            let first_id = this.store.active_request_id();
            this.create_new_request(window, cx);
            let second_id = this.store.active_request_id();
            assert_ne!(first_id, second_id);
            assert!(this.store.active_request().active_variables().is_empty());

            this.select_request(first_id, window, cx);
            assert_eq!(this.store.active_request().active_variables().len(), 4);

            this.left_panel_open = false;
            this.right_panel_open = false;
            this.response_layout = ResponseLayout::Right;
            assert!(!this.left_panel_open);
            assert!(!this.right_panel_open);
            assert_eq!(this.response_layout, ResponseLayout::Right);

            this.template_editor.update(cx, |editor, cx| {
                editor.open_search(false, cx);
                assert!(editor.search_session().is_active());
            });
        });
    }

    #[gpui_kit::test]
    fn format_command_supports_undo_and_preserves_invalid_template(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new);

        let one_line =
            "curl -s -G 'https://api.example.com/stats' -H 'X-A: 1' --data-urlencode 'feed=42'";

        app.update_in(cx, |this, window, cx| {
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(one_line, window, cx);
                editor.focus(window, cx);
            });
            this.store
                .active_request_mut()
                .sync_template(one_line.to_string());

            this.format_active_template(window, cx);
            let formatted = this.template_editor.read(cx).value().to_string();
            assert!(formatted.contains("\\\n  -H 'X-A: 1'"));
            assert!(formatted.contains("\\\n  --data-urlencode 'feed=42'"));
        });

        cx.run_until_parked();
        cx.dispatch_action(Undo);
        cx.run_until_parked();

        app.update_in(cx, |this, window, cx| {
            assert_eq!(this.template_editor.read(cx).value().as_ref(), one_line);

            // Невалидная команда не должна изменяться при Format.
            let broken = "curl 'https://api.example.com";
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(broken, window, cx);
            });
            this.store
                .active_request_mut()
                .sync_template(broken.to_string());
            this.format_active_template(window, cx);
            assert_eq!(this.template_editor.read(cx).value().as_ref(), broken);
            assert!(
                this.status_notice
                    .as_deref()
                    .is_some_and(|s| s.contains("Cannot format"))
            );
        });
    }

    #[gpui_kit::test]
    fn response_tabs_tree_toggle_and_error_preserves_previous_response(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new);

        app.update_in(cx, |this, window, cx| {
            let req_id = this.store.active_request_id();
            let resp = crate::model::HttpResponse {
                status_code: 200,
                status_text: Some("OK".to_string()),
                elapsed: Duration::from_millis(12),
                body: br#"{"user":{"name":"Ada"},"ok":true}"#.to_vec(),
                body_size: 33,
                content_type: Some("application/json".to_string()),
                final_url: "http://127.0.0.1:8080/ok".to_string(),
                headers: vec![crate::model::response::ResponseHeader {
                    name: "Content-Type".to_string(),
                    value: "application/json".to_string(),
                }],
                curl_exit_code: 0,
                num_redirects: 0,
                format: crate::model::BodyFormat::Json,
                diagnostics: Vec::new(),
            };
            this.finish_execution(req_id, Ok(resp), window, cx);
            // Переключаемся на Tree и Raw.
            this.set_response_view_mode(ResponseViewMode::Tree, window, cx);
            let slot = this.response_slots.get_mut(&req_id).unwrap();
            let tree_state = build_tree_state(slot.response.as_ref().unwrap());
            slot.tree = tree_state;
            let initial_rows = match &slot.tree {
                TreeState::Ready(t) => t.visible_rows().len(),
                _ => panic!("expected ready tree"),
            };
            let user_node_id = match &slot.tree {
                TreeState::Ready(t) => t.visible_rows()[1].node_id,
                _ => panic!("expected ready tree"),
            };
            this.toggle_response_tree_node(req_id, user_node_id, cx);
            let expanded_rows = match &this.response_slots[&req_id].tree {
                TreeState::Ready(t) => t.visible_rows().len(),
                _ => panic!("expected ready tree"),
            };
            assert!(expanded_rows > initial_rows);

            // Ошибка нового выполнения не должна стирать предыдущий ответ.
            this.finish_execution(
                req_id,
                Err(ExecutionError {
                    kind: ExecutionErrorKind::Connection,
                    message: "Connection refused".to_string(),
                    elapsed: Duration::from_millis(5),
                    curl_exit_code: Some(7),
                    diagnostics: Vec::new(),
                }),
                window,
                cx,
            );
            let slot_after = &this.response_slots[&req_id];
            assert!(slot_after.response.is_some());
            assert_eq!(
                slot_after.last_error.as_ref().unwrap().kind,
                ExecutionErrorKind::Connection
            );

            // Переключение на новый запрос изолирует ответ.
            let second_id = this.store.create_request();
            assert_ne!(second_id, req_id);
            assert!(!this.response_slots.contains_key(&second_id));
            this.select_request(req_id, window, cx);
            assert!(this.response_slots[&req_id].response.is_some());
        });
    }
}
