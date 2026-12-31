//! Главное окно CurlForge: коллекции, запросы, профили переменных, автосохранение,
//! безопасное выполнение через системный `curl` и панель Response.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle, Window,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{
            Copy, Cut, Editor, EditorState, Input, InputEvent, InputState, Paste, Redo, Search,
            SelectAll, TabSize, Undo,
        },
        kbd::Kbd,
        resizable::{
            ResizablePanelEvent, ResizableState, h_resizable, resizable_panel, v_resizable,
        },
    },
    div, img,
    prelude::FluentBuilder,
    px,
};

use crate::model::{
    AppearanceMode, AppearanceSettings, CollectionId, CollectionMeta, CreateVariableOutcome,
    ExecutionError, ExecutionErrorKind, HistoryDirection, InterfaceDensity, ProfileId, RequestId,
    RequestMeta, RequestSavePayload, RequestTemplate, ResponseLayoutMode, SecretStoreStatus,
    SqliteStorage, StorageError, StorageWorker, VariableId, VariableType, WorkspaceStore,
    apply_secret_sync_to_request, clamp_editor_font_size, execute_prepared_request,
    format_duration_display, prepare_request, redact_text, unique_copy_name,
    validate_variable_name,
};

use super::app_nav::{ActiveOverlay, ToastNotice};
use super::commands::{
    ApplyFind, CancelRequestAction, CopyCurrent, CopyResolvedAction, CopyTemplateAction,
    CreateVariableAction, CyclePaneFocusAction, FormatCurlAction, ImportRequestAction,
    ManageAdaptersAction, NewCollectionAction, NewRequestAction, OpenCommandPalette,
    OpenContextMenuAction, OpenQuickSearch, OpenSettingsAction, RenameSelectedAction,
    SaveNowAction, SendRequestAction, ShowHistoryAction, ShowResponseAction, ShowShortcutsAction,
    ToggleLayoutAction, ToggleLeftPanel, ToggleRightPanel,
};
use super::components::{
    DialogSize, ToastKind, empty_state, icon_button_d, modal_shell, primary_action_button,
    segmented_tab_d, toast_banner, toolbar_button_d,
};
use super::highlighter::curl_highlighter_factory;
use super::history_view::{HistoryUiState, ResponsePaneMode, render_history_panel};
use super::overlays::{render_command_palette_overlay, render_quick_search_overlay};
use super::response_view::{
    PrettyState, RequestResponseSlot, ResponsePanelUi, ResponseRenderInput, ResponseViewMode,
    TreeState, build_pretty_payload, build_tree_state, render_response_panel,
};
use super::settings_view::{SettingsTab, render_settings_modal};
use super::sidebar::{SidebarRenderInput, render_sidebar};
use super::theme::{
    DensityMetrics, Metrics, SurfaceColors, apply_appearance, resolve_active_theme,
};
use super::variables_panel::{VariablesPanelInput, icon_for_type, render_variables_panel};

/// Задержка автосохранения (debounce) для частых текстовых правок и изменения размеров панелей.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(400);
/// Максимальное ожидание завершения автосохранений при попытке закрыть окно.
const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

/// Запись об ожидающих или неуспешных изменениях конкретного запроса (по стабильному `RequestId`).
#[derive(Debug, Clone)]
pub(super) struct PendingRequestEntry {
    pub(super) template: RequestTemplate,
    pub(super) revision: u64,
    pub(super) saved_revision: u64,
    pub(super) in_flight: bool,
    /// Ревизия, отправленная в текущую незавершённую запись (если `in_flight == true`).
    pub(super) in_flight_revision: Option<u64>,
    pub(super) last_error: Option<String>,
    pub(super) has_unsaved_secrets: bool,
}

impl PendingRequestEntry {
    fn needs_save(&self) -> bool {
        self.revision > self.saved_revision || self.last_error.is_some() || self.has_unsaved_secrets
    }
}

/// Состояние автосохранения в нижней строке состояния.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SaveState {
    Saved,
    SavedSessionSecrets,
    Dirty,
    Saving,
    Error { message: String, count: usize },
}

/// Состояние одного активного HTTP-запроса (одновременно выполняется не более одного).
pub(super) struct ActiveExecution {
    request_id: RequestId,
    history_snapshot: Option<crate::model::history::ExecutionSnapshot>,
    history_secret_hints: Vec<String>,
    started: Instant,
    elapsed: Duration,
    cancel: crate::model::CancellationHandle,
    _poll_task: Task<()>,
    _timer_task: Task<()>,
}

/// Режим отображения центральной панели редактора.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceViewMode {
    Template,
    Resolved,
}

/// Состояние открытой компактной модальной формы.
pub(super) enum ActiveModal {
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
    CreateCollection {
        parent_id: Option<CollectionId>,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    RenameCollection {
        collection_id: CollectionId,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    ConfirmDeleteCollection {
        collection_id: CollectionId,
        name: String,
        subfolder_count: usize,
        request_count: usize,
        history_count: crate::model::history::HistoryCount,
    },
    ConfirmDeleteRequest {
        request_id: RequestId,
        name: String,
        history_count: crate::model::history::HistoryCount,
    },
    ConfirmClearHistory {
        scope: super::app_history::ClearHistoryScope,
        include_pinned: bool,
    },
    ConfirmRestoreSecrets {
        detail: Box<crate::model::history::HistoryRunDetail>,
    },
    ConfirmRestoreNewRequest {
        detail: Box<crate::model::history::HistoryRunDetail>,
        reason: String,
    },
    HistorySettings {
        tab: SettingsTab,
        enabled: bool,
        save_bodies: bool,
        max_age_input: Entity<InputState>,
        max_runs_input: Entity<InputState>,
        max_mib_input: Entity<InputState>,
        stats: crate::model::history::HistoryStorageStats,
        error: Option<String>,
        saving: bool,
    },
    CreateProfile {
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    DuplicateProfile {
        source_profile_id: ProfileId,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    RenameProfile {
        profile_id: ProfileId,
        name_input: Entity<InputState>,
        error: Option<String>,
        _subscription: Subscription,
    },
    ConfirmUnsavedClose {
        reason: String,
        in_memory_secrets: bool,
    },
    Adapters(super::adapters_view::AdaptersModalState),
    InstallAdapter(super::adapters_view::InstallAdapterModalState),
    ConfirmRemoveAdapter {
        id: String,
        name: String,
    },
    ImportRequest(Box<super::import_modal::ImportModalState>),
}

/// Основное состояние окна CurlForge.
pub struct CurlForgeApp {
    pub(super) store: WorkspaceStore,
    pub(super) storage: Option<StorageWorker>,
    storage_init_error: Option<String>,
    pub(super) secret_status: SecretStoreStatus,
    save_state: SaveState,
    /// Несохранённые и неуспешные запросы, строго индексированные по `RequestId`.
    pub(super) pending_saves: HashMap<RequestId, PendingRequestEntry>,
    /// Идентификаторы удалённых запросов для отсеивания запоздавших ответов сохранения/загрузки.
    pub(super) deleted_request_ids: HashSet<RequestId>,
    /// Активные асинхронные операции сохранения импорта (переживают закрытие модального окна).
    pub(super) in_flight_import_saves: HashSet<RequestId>,
    /// Монотонный счётчик экземпляров диалога импорта для защиты от устаревших ответов.
    pub(super) import_modal_seq: u64,
    /// Количество установленных адаптеров (читается статически без запуска программ).
    pub(super) installed_adapter_count: usize,
    pending_state_dirty: bool,
    state_save_in_flight: bool,
    workspace_state_error: Option<String>,
    /// Поколение загрузки запроса (защита от смешивания при быстром переключении).
    request_load_gen: u64,
    /// Поколения активных загрузок секретов по ключу `(RequestId, ProfileId)`.
    profile_secret_loads: HashMap<(RequestId, ProfileId), u64>,
    secret_load_seq: u64,
    /// Состояние безопасного закрытия окна при наличии несохранённых данных.
    close_pending: bool,
    close_timeout_gen: u64,
    force_close_confirmed: bool,
    _autosave_task: Option<Task<()>>,
    _state_save_task: Option<Task<()>>,
    _close_timeout_task: Option<Task<()>>,
    _db_poll_tasks: Vec<Task<()>>,

    pub(super) template_editor: Entity<EditorState>,
    pub(super) resolved_editor: Entity<EditorState>,
    pub(super) search_input: Entity<InputState>,
    _search_subscription: Subscription,
    search_query: String,
    tree_scroll_handle: UniformListScrollHandle,
    pub(super) tree_drag: super::sidebar::TreeDragUiState,
    pending_request_moves: HashMap<RequestId, (u64, Option<CollectionId>)>,
    pending_collection_moves: HashMap<CollectionId, (u64, Option<CollectionId>)>,
    next_move_seq: u64,

    pub(super) view_mode: WorkspaceViewMode,
    main_split_state: Entity<ResizableState>,
    v_split_state: Entity<ResizableState>,
    h_split_state: Entity<ResizableState>,
    _split_subscriptions: Vec<Subscription>,

    pub(super) var_inputs: HashMap<String, Entity<InputState>>,
    var_subscriptions: HashMap<String, Subscription>,
    var_input_types: HashMap<String, VariableType>,
    pub(super) modal: Option<ActiveModal>,
    pub(super) overlay: Option<ActiveOverlay>,
    pub(super) toast: Option<ToastNotice>,
    pub(super) _toast_reset_task: Option<Task<()>>,
    pub(super) modal_focus_handle: FocusHandle,
    pub(super) overlay_focus_handle: FocusHandle,
    pub(super) last_focus_before_overlay: Option<FocusHandle>,
    copied_recently: bool,
    _copy_reset_task: Option<Task<()>>,
    status_notice: Option<String>,
    _status_reset_task: Option<Task<()>>,
    pub(super) focus_handle: FocusHandle,
    _editor_subscription: Subscription,
    suppress_editor_sync: bool,
    pending_history_direction: Option<HistoryDirection>,
    history_capture_gen: u64,

    pub(super) response_slots: HashMap<RequestId, RequestResponseSlot>,
    pub(super) response_ui: ResponsePanelUi,
    pub(super) history_ui: HistoryUiState,
    pub(super) active_execution: Option<ActiveExecution>,
    _view_build_task: Option<Task<()>>,
    pub(super) system_is_dark: bool,
    _appearance_subscription: Subscription,
    _quit_subscription: Subscription,
}

impl CurlForgeApp {
    /// Создаёт окно с подключением к SQLite и системному защищённому хранилищу.
    /// При ошибке открытия БД существующий файл не удаляется; ошибка отображается пользователю.
    pub fn new_with_storage(
        storage_init: Result<(PathBuf, SqliteStorage), StorageError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (storage_worker, store, storage_init_error, secret_status) = match storage_init {
            Ok((_path, storage)) => {
                let status = storage.secret_status();
                match storage.load_workspace_metadata() {
                    Ok(meta) => {
                        let target_id = meta
                            .workspace_state
                            .active_request_id
                            .clone()
                            .filter(|id| meta.requests.iter().any(|r| &r.id == id))
                            .or_else(|| meta.requests.first().map(|r| r.id.clone()));

                        let mut init_err = None;
                        let active_req = match target_id {
                            Some(ref rid) => match storage.load_request(rid, false) {
                                Ok((req, warnings)) => {
                                    if warnings.iter().any(|w| w.unavailable) {
                                        init_err = warnings.first().map(|w| w.message.clone());
                                    }
                                    Some(req)
                                }
                                Err(err) => {
                                    init_err = Some(format!("Failed to load request: {err}"));
                                    None
                                }
                            },
                            None => None,
                        };
                        let ws = WorkspaceStore::from_loaded(
                            meta.collections,
                            meta.requests,
                            active_req,
                            meta.workspace_state,
                        );
                        (Some(StorageWorker::spawn(storage)), ws, init_err, status)
                    }
                    Err(err) => (
                        None,
                        WorkspaceStore::empty(),
                        Some(format!("Database error: {err}")),
                        status,
                    ),
                }
            }
            Err(err) => (
                None,
                WorkspaceStore::empty(),
                Some(err.to_string()),
                SecretStoreStatus::Unavailable("Storage initialization failed".into()),
            ),
        };

        Self::build(
            storage_worker,
            store,
            storage_init_error,
            secret_status,
            window,
            cx,
        )
    }

    /// Создаёт окно в памяти без диска (используется в UI-тестах).
    #[cfg(test)]
    pub fn new_in_memory(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let storage = SqliteStorage::open_in_memory(secrets).expect("in-memory sqlite should open");
        let status = storage.secret_status();
        Self::build(
            Some(StorageWorker::spawn(storage)),
            WorkspaceStore::empty(),
            None,
            status,
            window,
            cx,
        )
    }

    /// Создаёт окно поверх готового `SqliteStorage` (для тестов восстановления и ошибок сохранения).
    #[cfg(test)]
    pub fn new_for_test_storage(
        storage: SqliteStorage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let status = storage.secret_status();
        let meta = storage
            .load_workspace_metadata()
            .expect("metadata should load");
        let active_id = meta
            .workspace_state
            .active_request_id
            .clone()
            .filter(|id| meta.requests.iter().any(|r| &r.id == id))
            .or_else(|| meta.requests.first().map(|r| r.id.clone()));
        let active =
            active_id.and_then(|rid| storage.load_request(&rid, false).ok().map(|(r, _)| r));
        let ws = WorkspaceStore::from_loaded(
            meta.collections,
            meta.requests,
            active,
            meta.workspace_state,
        );
        Self::build(
            Some(StorageWorker::spawn(storage)),
            ws,
            None,
            status,
            window,
            cx,
        )
    }

    fn build(
        storage: Option<StorageWorker>,
        store: WorkspaceStore,
        storage_init_error: Option<String>,
        secret_status: SecretStoreStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let system_is_dark = matches!(
            window.appearance(),
            gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
        );
        apply_appearance(&store.workspace_state().appearance, system_is_dark, cx);

        let appearance_subscription = cx.observe_window_appearance(window, |this, window, cx| {
            let sys_dark = matches!(
                window.appearance(),
                gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
            );
            if this.system_is_dark != sys_dark {
                this.system_is_dark = sys_dark;
                if this.store.workspace_state().appearance.mode == AppearanceMode::System {
                    apply_appearance(&this.store.workspace_state().appearance, sys_dark, cx);
                }
                cx.notify();
            }
        });

        let initial_template = store
            .active_request()
            .map_or_else(String::new, |r| r.template.clone());
        let initial_resolved = store
            .active_request()
            .map_or_else(String::new, |r| r.resolved_curl().text);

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

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search requests…"));
        let search_subscription =
            cx.subscribe(&search_input, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_query = state.read(cx).value().to_string();
                    cx.notify();
                }
            });

        let editor_subscription = cx.subscribe_in(
            &template_editor,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && !this.suppress_editor_sync {
                    if this.store.active_request().is_none() {
                        return;
                    }
                    let direction = this
                        .pending_history_direction
                        .take()
                        .unwrap_or(HistoryDirection::Edit);
                    let text = state.read(cx).value().to_string();
                    if let Some(req) = this.store.active_request_mut() {
                        req.sync_template_with_history(text, direction);
                    }
                    this.refresh_resolved_editor(window, cx);
                    this.sync_variable_inputs(window, cx);
                    this.schedule_request_autosave(cx);
                    cx.notify();
                }
            },
        );

        let main_split_state = cx.new(|_| ResizableState::default());
        let v_split_state = cx.new(|_| ResizableState::default());
        let h_split_state = cx.new(|_| ResizableState::default());

        let sub_main = cx.subscribe(
            &main_split_state,
            |this, state, _: &ResizablePanelEvent, cx| {
                let sizes = state.read(cx).sizes().clone();
                let ws = this.store.workspace_state_mut();
                let left_open = ws.left_panel_open;
                let right_open = ws.right_panel_open;
                let mut changed = false;
                if left_open && let Some(s) = sizes.first() {
                    let v = f32::from(*s).clamp(160.0, 460.0);
                    if (ws.left_panel_width - v).abs() > 1.0 {
                        ws.left_panel_width = v;
                        changed = true;
                    }
                }
                if right_open
                    && ws.response_layout == ResponseLayoutMode::Bottom
                    && let Some(s) = sizes.last()
                {
                    let v = f32::from(*s).clamp(220.0, 520.0);
                    if (ws.right_panel_width - v).abs() > 1.0 {
                        ws.right_panel_width = v;
                        changed = true;
                    }
                }
                if changed {
                    this.schedule_workspace_state_save(cx);
                }
            },
        );
        let sub_v = cx.subscribe(
            &v_split_state,
            |this, state, _: &ResizablePanelEvent, cx| {
                if let Some(s) = state.read(cx).sizes().first() {
                    let v = f32::from(*s).clamp(160.0, 1200.0);
                    let ws = this.store.workspace_state_mut();
                    if (ws.editor_split_size - v).abs() > 1.0 {
                        ws.editor_split_size = v;
                        this.schedule_workspace_state_save(cx);
                    }
                }
            },
        );
        let sub_h = cx.subscribe(
            &h_split_state,
            |this, state, _: &ResizablePanelEvent, cx| {
                if let Some(s) = state.read(cx).sizes().first() {
                    let v = f32::from(*s).clamp(240.0, 1400.0);
                    let ws = this.store.workspace_state_mut();
                    if (ws.h_split_size - v).abs() > 1.0 {
                        ws.h_split_size = v;
                        this.schedule_workspace_state_save(cx);
                    }
                }
            },
        );

        let app_weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            app_weak
                .update(cx, |this, cx| this.handle_window_should_close(window, cx))
                .unwrap_or(true)
        });

        let quit_weak = cx.entity().downgrade();
        let quit_subscription = cx.on_app_quit(move |_, cx| {
            let _ = quit_weak.update(cx, |this, cx| {
                this.best_effort_flush_on_quit(cx);
            });
            async {}
        });

        let response_ui = ResponsePanelUi::new(window, cx);
        let initial_save_state = if let Some(err) = &storage_init_error {
            SaveState::Error {
                message: err.clone(),
                count: 1,
            }
        } else {
            SaveState::Saved
        };

        let mut app = Self {
            store,
            storage,
            storage_init_error,
            secret_status,
            save_state: initial_save_state,
            pending_saves: HashMap::new(),
            pending_request_moves: HashMap::new(),
            pending_collection_moves: HashMap::new(),
            next_move_seq: 0,
            deleted_request_ids: HashSet::new(),
            in_flight_import_saves: HashSet::new(),
            import_modal_seq: 0,
            installed_adapter_count: crate::model::adapter_manager::default_adapters_dir()
                .map(|dir| crate::model::adapter_manager::discover_adapters(&dir).len())
                .unwrap_or(0),
            pending_state_dirty: false,
            state_save_in_flight: false,
            workspace_state_error: None,
            request_load_gen: 0,
            profile_secret_loads: HashMap::new(),
            secret_load_seq: 0,
            close_pending: false,
            close_timeout_gen: 0,
            force_close_confirmed: false,
            _autosave_task: None,
            _state_save_task: None,
            _close_timeout_task: None,
            _db_poll_tasks: Vec::new(),
            template_editor,
            resolved_editor,
            search_input,
            _search_subscription: search_subscription,
            search_query: String::new(),
            tree_scroll_handle: UniformListScrollHandle::new(),
            tree_drag: super::sidebar::TreeDragUiState::default(),
            view_mode: WorkspaceViewMode::Template,
            main_split_state,
            v_split_state,
            h_split_state,
            _split_subscriptions: vec![sub_main, sub_v, sub_h],
            var_inputs: HashMap::new(),
            var_subscriptions: HashMap::new(),
            var_input_types: HashMap::new(),
            modal: None,
            overlay: None,
            toast: None,
            _toast_reset_task: None,
            modal_focus_handle: cx.focus_handle(),
            overlay_focus_handle: cx.focus_handle(),
            last_focus_before_overlay: None,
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
            history_ui: HistoryUiState::default(),
            active_execution: None,
            _view_build_task: None,
            system_is_dark,
            _appearance_subscription: appearance_subscription,
            _quit_subscription: quit_subscription,
        };
        app.sync_variable_inputs(window, cx);
        if app.store.active_request().is_some() {
            app.template_editor
                .update(cx, |state, cx| state.focus(window, cx));
        }
        app
    }

    // -------------------------------------------------------------------------
    // Автосохранение, повторные попытки и безопасное закрытие окна
    // -------------------------------------------------------------------------

    /// Возвращает `true`, если есть несохранённые изменения в запросах или состоянии окна.
    fn has_unsaved_data(&self) -> bool {
        self.pending_state_dirty
            || self.state_save_in_flight
            || !self.in_flight_import_saves.is_empty()
            || self.workspace_state_error.is_some()
            || self
                .pending_saves
                .values()
                .any(|e| e.in_flight || e.needs_save())
    }

    /// Возвращает `true`, если секреты существуют только в оперативной памяти текущей сессии.
    fn has_session_only_secrets(&self) -> bool {
        let active_unsaved = self
            .store
            .active_request()
            .is_some_and(RequestTemplate::has_unsaved_secrets);
        let pending_unsaved = self
            .pending_saves
            .values()
            .any(|e| e.has_unsaved_secrets || e.template.has_unsaved_secrets());
        active_unsaved || pending_unsaved
    }

    /// Пересчитывает общий статус сохранения в нижней строке состояния по ВСЕМ запросам.
    pub(super) fn recompute_save_state(&mut self) {
        let error_entries: Vec<String> = self
            .pending_saves
            .values()
            .filter_map(|e| e.last_error.clone())
            .chain(self.workspace_state_error.clone())
            .collect();
        if let Some(first) = error_entries.first() {
            self.save_state = SaveState::Error {
                message: first.clone(),
                count: error_entries.len(),
            };
            return;
        }
        if let Some(init_err) = &self.storage_init_error
            && self.storage.is_none()
        {
            self.save_state = SaveState::Error {
                message: init_err.clone(),
                count: 1,
            };
            return;
        }
        let any_saving = self.state_save_in_flight
            || !self.in_flight_import_saves.is_empty()
            || self
                .pending_saves
                .values()
                .any(|e| e.in_flight || e.revision > e.saved_revision);
        if any_saving || self.pending_state_dirty {
            self.save_state = if self.pending_saves.values().any(|e| e.in_flight)
                || self.state_save_in_flight
                || !self.in_flight_import_saves.is_empty()
            {
                SaveState::Saving
            } else {
                SaveState::Dirty
            };
            return;
        }
        if self.has_session_only_secrets() {
            self.save_state = SaveState::SavedSessionSecrets;
        } else {
            self.save_state = SaveState::Saved;
        }
    }

    /// Регистрирует новую ревизию изменений активного запроса в `pending_saves[request_id]`.
    fn record_active_dirty(&mut self) -> Option<RequestId> {
        let active = self.store.active_request()?.clone();
        let req_id = active.id.clone();
        if self.deleted_request_ids.contains(&req_id) {
            return None;
        }
        let entry =
            self.pending_saves
                .entry(req_id.clone())
                .or_insert_with(|| PendingRequestEntry {
                    template: active.clone(),
                    revision: 0,
                    saved_revision: 0,
                    in_flight: false,
                    in_flight_revision: None,
                    last_error: None,
                    has_unsaved_secrets: false,
                });
        entry.template = active;
        entry.revision = entry.revision.wrapping_add(1).max(1);
        self.store.sync_active_meta();
        Some(req_id)
    }

    /// Планирует отложенное сохранение активного запроса (debounce 400 мс).
    pub(super) fn schedule_request_autosave(&mut self, cx: &mut Context<Self>) {
        if self.storage.is_none() {
            return;
        }
        let Some(req_id) = self.record_active_dirty() else {
            return;
        };
        let expected_rev = self.pending_saves.get(&req_id).map(|e| e.revision);
        self.recompute_save_state();
        self._autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DEBOUNCE).await;
            let _ = this.update(cx, |app, cx| {
                let should_flush = app
                    .pending_saves
                    .get(&req_id)
                    .is_some_and(|e| Some(e.revision) == expected_rev && !e.in_flight);
                if should_flush {
                    app.flush_request_save(&req_id, cx);
                }
            });
        }));
    }

    /// Планирует отложенное сохранение размеров панелей и состояния рабочего пространства.
    fn schedule_workspace_state_save(&mut self, cx: &mut Context<Self>) {
        if self.storage.is_none() {
            return;
        }
        self.pending_state_dirty = true;
        self.recompute_save_state();
        self._state_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DEBOUNCE).await;
            let _ = this.update(cx, |app, cx| {
                if app.pending_state_dirty {
                    app.save_workspace_state_now(cx);
                }
            });
        }));
    }

    /// Фиксирует текущие правки активного запроса и сразу отправляет их в `StorageWorker`.
    pub(super) fn flush_active_request_save(&mut self, cx: &mut Context<Self>) {
        if self.storage.is_none() {
            return;
        }
        if let Some(req_id) = self.record_active_dirty() {
            self._autosave_task = None;
            self.flush_request_save(&req_id, cx);
        }
    }

    /// Отправляет на запись актуальный снимок КОНКРЕТНОГО запроса по его `RequestId`.
    /// Никогда не подменяет один запрос другим.
    fn flush_request_save(&mut self, request_id: &RequestId, cx: &mut Context<Self>) {
        if self.deleted_request_ids.contains(request_id) {
            self.pending_saves.remove(request_id);
            return;
        }
        let Some(worker) = &self.storage else {
            return;
        };
        let Some(entry) = self.pending_saves.get_mut(request_id) else {
            return;
        };
        if entry.in_flight {
            return;
        }
        let payload = RequestSavePayload::from_request(&entry.template);
        let saving_rev = entry.revision;
        entry.in_flight = true;
        entry.in_flight_revision = Some(saving_rev);
        let rx = worker.save_request(payload);
        let rid = request_id.clone();
        self.recompute_save_state();
        cx.notify();

        let task = cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(result) => {
                        let _ = this.update(cx, |app, cx| {
                            app.handle_save_result(&rid, saving_rev, result, cx);
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |app, cx| {
                            if let Some(entry) = app.pending_saves.get_mut(&rid) {
                                entry.in_flight = false;
                                entry.in_flight_revision = None;
                                entry.last_error = Some("Storage worker disconnected".into());
                            }
                            app.recompute_save_state();
                            app.handle_close_progress(cx);
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(20))
                            .await;
                    }
                }
            }
        });
        self.push_poll_task(task);
    }

    /// Запускает сохранение ВСЕХ запросов из `pending_saves`, нуждающихся в записи или повторе.
    fn retry_all_pending_saves(&mut self, cx: &mut Context<Self>) {
        let ids_to_flush: Vec<RequestId> = self
            .pending_saves
            .iter()
            .filter(|(_, e)| !e.in_flight && e.needs_save())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids_to_flush {
            self.flush_request_save(&id, cx);
        }
        if self.pending_state_dirty || self.workspace_state_error.is_some() {
            self.save_workspace_state_now(cx);
        }
        self.recompute_save_state();
    }

    /// Немедленно сохраняет `WorkspaceState` в SQLite.
    pub(super) fn save_workspace_state_now(&mut self, cx: &mut Context<Self>) {
        let Some(worker) = &self.storage else {
            return;
        };
        if self.state_save_in_flight {
            self.pending_state_dirty = true;
            return;
        }
        self.pending_state_dirty = false;
        self.state_save_in_flight = true;
        self._state_save_task = None;
        let state = self.store.workspace_state().clone();
        let rx = worker.save_workspace_state(state);
        self.recompute_save_state();
        let task = cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok(())) => {
                        let _ = this.update(cx, |app, cx| {
                            app.state_save_in_flight = false;
                            app.workspace_state_error = None;
                            if app.pending_state_dirty {
                                app.save_workspace_state_now(cx);
                            } else {
                                app.recompute_save_state();
                                app.handle_close_progress(cx);
                            }
                            cx.notify();
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update(cx, |app, cx| {
                            app.state_save_in_flight = false;
                            app.workspace_state_error = Some(err.to_string());
                            app.recompute_save_state();
                            app.handle_close_progress(cx);
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |app, cx| {
                            app.state_save_in_flight = false;
                            app.workspace_state_error = Some("Storage worker disconnected".into());
                            app.recompute_save_state();
                            app.handle_close_progress(cx);
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(20))
                            .await;
                    }
                }
            }
        });
        self.push_poll_task(task);
    }

    /// Проверяет, можно ли безопасно закрыть окно без потери пользовательских данных.
    fn handle_window_should_close(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.force_close_confirmed {
            return true;
        }
        self.sync_editor_text_to_active(cx);

        let active_differs = self.store.active_request().is_some_and(|active| {
            self.pending_saves
                .get(&active.id)
                .is_none_or(|e| e.template.template != active.template)
        });
        if active_differs && self.pending_saves.values().any(|e| e.needs_save()) {
            let _ = self.record_active_dirty();
        }

        if !self.has_unsaved_data() && !self.has_session_only_secrets() {
            return true;
        }

        self.close_pending = true;
        self.retry_all_pending_saves(cx);

        if !self.has_unsaved_data() && self.has_session_only_secrets() {
            self.open_unsaved_close_modal(
                "System keyring is unavailable. Secret values exist only in memory and will be lost when you close CurlForge."
                    .into(),
                true,
                cx,
            );
            return false;
        }

        self.start_close_timeout(cx);
        self.handle_close_progress(cx);
        false
    }

    fn start_close_timeout(&mut self, cx: &mut Context<Self>) {
        self.close_timeout_gen = self.close_timeout_gen.wrapping_add(1);
        let timeout_gen = self.close_timeout_gen;
        self._close_timeout_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSE_FLUSH_TIMEOUT).await;
            let _ = this.update(cx, |app, cx| {
                if app.close_pending
                    && app.close_timeout_gen == timeout_gen
                    && app.has_unsaved_data()
                {
                    app.open_unsaved_close_modal(
                        "Timed out waiting for pending changes to finish saving.".into(),
                        app.has_session_only_secrets(),
                        cx,
                    );
                }
            });
        }));
    }

    fn open_unsaved_close_modal(
        &mut self,
        reason: String,
        in_memory_secrets: bool,
        cx: &mut Context<Self>,
    ) {
        self.modal = Some(ActiveModal::ConfirmUnsavedClose {
            reason,
            in_memory_secrets,
        });
        cx.notify();
    }

    /// Проверяет завершение всех ожидающих сохранений в режиме закрытия окна.
    pub(super) fn handle_close_progress(&mut self, cx: &mut Context<Self>) {
        if !self.close_pending {
            return;
        }
        if let SaveState::Error { message, .. } = &self.save_state {
            let reason = message.clone();
            let in_memory = self.has_session_only_secrets();
            self.open_unsaved_close_modal(reason, in_memory, cx);
            return;
        }
        if !self.has_unsaved_data() {
            if self.has_session_only_secrets() {
                self.open_unsaved_close_modal(
                    "System keyring is unavailable. Secret values exist only in memory and will be lost when you close CurlForge."
                        .into(),
                    true,
                    cx,
                );
                return;
            }
            self.close_pending = false;
            self.force_close_confirmed = true;
            self._close_timeout_task = None;
            cx.quit();
        }
    }

    /// Повторяет сохранение всех неуспешных/ожидающих записей из диалога закрытия окна.
    fn retry_close_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pending = true;
        self.modal = None;
        self.retry_all_pending_saves(cx);
        self.start_close_timeout(cx);
        self.handle_close_progress(cx);
        let _ = window;
        cx.notify();
    }

    /// Отменяет закрытие окна и возвращает пользователя к работе.
    pub(super) fn cancel_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pending = false;
        self._close_timeout_task = None;
        self.close_modal(window, cx);
    }

    /// Явно подтверждает выход без сохранения оставшихся изменений.
    fn confirm_quit_without_saving(&mut self, cx: &mut Context<Self>) {
        self.close_pending = false;
        self.force_close_confirmed = true;
        self._close_timeout_task = None;
        cx.quit();
    }

    /// Короткий best-effort сброс при финальном системном callback `on_app_quit`.
    /// В GPUI отменить выход из `on_app_quit` невозможно; основная проверка с диалогом
    /// Retry / Cancel / Quit without saving выполняется в `handle_window_should_close`.
    fn best_effort_flush_on_quit(&mut self, cx: &mut Context<Self>) {
        if self.force_close_confirmed {
            return;
        }
        self.sync_editor_text_to_active(cx);
        let mut rxs = Vec::new();
        let mut state_rx = None;
        if let Some(worker) = &self.storage {
            for entry in self.pending_saves.values() {
                // Если в `in_flight` уже отправлена более старая ревизия, досылаем актуальный снимок.
                let already_sent_latest =
                    entry.in_flight && entry.in_flight_revision == Some(entry.revision);
                if entry.needs_save() && !already_sent_latest {
                    rxs.push(
                        worker.save_request(RequestSavePayload::from_request(&entry.template)),
                    );
                }
            }
            if self.pending_state_dirty {
                state_rx = Some(worker.save_workspace_state(self.store.workspace_state().clone()));
                self.pending_state_dirty = false;
            }
        }
        for rx in rxs {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
        if let Some(rx) = state_rx {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    /// Обрабатывает результат записи конкретного запроса из фонового потока.
    fn handle_save_result(
        &mut self,
        request_id: &RequestId,
        saving_rev: u64,
        result: Result<crate::model::SecretSyncOutcome, StorageError>,
        cx: &mut Context<Self>,
    ) {
        if self.deleted_request_ids.contains(request_id) {
            self.pending_saves.remove(request_id);
            self.recompute_save_state();
            self.handle_close_progress(cx);
            cx.notify();
            return;
        }

        match result {
            Ok(sync) => {
                if let Some(active) = self.store.active_request_mut()
                    && &active.id == request_id
                {
                    apply_secret_sync_to_request(active, &sync);
                }
                if let Some(warn) = sync.warnings.first() {
                    if warn.unavailable {
                        self.secret_status = SecretStoreStatus::Unavailable(warn.message.clone());
                    }
                    self.set_status(warn.message.clone(), cx);
                }

                let mut should_resave = false;
                let mut should_remove = false;
                if let Some(entry) = self.pending_saves.get_mut(request_id) {
                    apply_secret_sync_to_request(&mut entry.template, &sync);
                    entry.in_flight = false;
                    entry.in_flight_revision = None;
                    if saving_rev > entry.saved_revision {
                        entry.saved_revision = saving_rev;
                    }
                    if sync.has_failed_secrets() {
                        entry.has_unsaved_secrets = true;
                        entry.last_error = sync.warnings.first().map(|w| w.message.clone());
                    } else {
                        entry.has_unsaved_secrets = entry.template.has_unsaved_secrets();
                        entry.last_error = None;
                        if entry.revision > entry.saved_revision
                            || entry
                                .template
                                .profiles()
                                .iter()
                                .any(crate::model::request::Profile::has_dirty_secrets)
                        {
                            should_resave = true;
                        } else if !entry.has_unsaved_secrets {
                            should_remove = true;
                        }
                    }
                }
                if should_remove {
                    self.pending_saves.remove(request_id);
                } else if should_resave {
                    self.flush_request_save(request_id, cx);
                }
            }
            Err(StorageError::NotFound(_)) => {
                self.deleted_request_ids.insert(request_id.clone());
                self.pending_saves.remove(request_id);
            }
            Err(err) => {
                if let Some(entry) = self.pending_saves.get_mut(request_id) {
                    entry.in_flight = false;
                    entry.in_flight_revision = None;
                    entry.last_error = Some(err.to_string());
                }
                self.set_status(format!("Save failed: {err}"), cx);
                self.show_toast(ToastKind::Error, format!("Save failed: {err}"), cx);
            }
        }

        self.recompute_save_state();
        self.handle_close_progress(cx);
        cx.notify();
    }

    /// Немедленно сохраняет все ожидающие и неуспешные изменения (`Ctrl+S` или кнопка `Retry`).
    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) {
        self.sync_editor_text_to_active(cx);
        if self
            .store
            .active_request()
            .is_some_and(|a| self.pending_saves.contains_key(&a.id))
        {
            let _ = self.record_active_dirty();
        }
        self.retry_all_pending_saves(cx);
        self.set_status("Saving changes…", cx);
        cx.notify();
    }

    /// Сохраняет все незавершённые задачи опроса `StorageWorker` и удаляет только готовые.
    /// Удаление незавершённой `gpui::Task` немедленно отменяет её (что оставило бы `in_flight` зависшим).
    pub(super) fn push_poll_task(&mut self, task: Task<()>) {
        self._db_poll_tasks.retain(|t| !t.is_ready());
        self._db_poll_tasks.push(task);
    }

    pub(super) fn sync_editor_text_to_active(&mut self, cx: &mut Context<Self>) {
        let current_text = self.template_editor.read(cx).value().to_string();
        if let Some(active) = self.store.active_request_mut() {
            active.sync_template(current_text);
        }
    }

    /// Обновляет текст read-only редактора Resolved без затрагивания истории Undo шаблона.
    pub(super) fn refresh_resolved_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resolved = self
            .store
            .active_request()
            .map_or_else(String::new, |r| r.resolved_curl().text);
        self.resolved_editor.update(cx, |state, cx| {
            state.set_value(resolved, window, cx);
        });
    }

    /// Показывает загруженный запрос в редакторе и сбрасывает поля переменных.
    pub(super) fn apply_active_request_to_ui(
        &mut self,
        req: Option<RequestTemplate>,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.store.set_active_request(req);
        self.modal = None;
        self.pending_history_direction = None;
        self.var_inputs.clear();
        self.var_subscriptions.clear();
        self.var_input_types.clear();

        let next_text = self
            .store
            .active_request()
            .map_or_else(String::new, |r| r.template.clone());
        self.suppress_editor_sync = true;
        self.template_editor.update(cx, |state, cx| {
            state.set_value(next_text, window, cx);
            if focus_editor {
                state.focus(window, cx);
            }
        });
        self.suppress_editor_sync = false;

        self.response_ui.invalidate_sync();
        let next_req_id = self.store.active_request_id().cloned();
        if self.history_ui.loaded_for_request != next_req_id {
            self.history_ui.reset_for_request(next_req_id.clone());
            if self.history_ui.pane_mode == ResponsePaneMode::History
                && let Some(rid) = next_req_id
            {
                self.reload_history_list(rid, cx);
            }
        }
        self.refresh_resolved_editor(window, cx);
        self.sync_variable_inputs(window, cx);
        self.sync_active_response_editors(window, cx);
        self.ensure_response_view_prepared(cx);
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Операции над запросами и коллекциями
    // -------------------------------------------------------------------------

    /// Переключает активный запрос, предварительно сохраняя ожидающие изменения текущего.
    pub(super) fn select_request(
        &mut self,
        id: RequestId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.store.active_request_id() == Some(&id) {
            return;
        }
        self.sync_editor_text_to_active(cx);
        if let Some(active_id) = self.store.active_request_id().cloned()
            && self.pending_saves.contains_key(&active_id)
        {
            self.flush_active_request_save(cx);
        }

        // Инвалидируем предыдущие незавершённые загрузки запросов.
        self.request_load_gen = self.request_load_gen.wrapping_add(1);
        let load_gen = self.request_load_gen;

        // Если для целевого запроса есть несохранённые изменения в памяти — открываем именно их.
        if let Some(unsaved) = self.pending_saves.get(&id).map(|e| e.template.clone()) {
            self.apply_active_request_to_ui(Some(unsaved), false, window, cx);
            return;
        }

        let Some(worker) = &self.storage else {
            return;
        };
        let target_id = id.clone();
        let rx = worker.load_request(id);
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok((req, warnings))) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            if app.request_load_gen != load_gen
                                || app.deleted_request_ids.contains(&target_id)
                            {
                                return;
                            }
                            if let Some(w) = warnings.first() {
                                if w.unavailable {
                                    app.secret_status =
                                        SecretStoreStatus::Unavailable(w.message.clone());
                                }
                                app.set_status(w.message.clone(), cx);
                            }
                            app.apply_active_request_to_ui(Some(req), false, window, cx);
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update(cx, |app, cx| {
                            if app.request_load_gen != load_gen {
                                return;
                            }
                            app.set_status(format!("Failed to open request: {err}"), cx);
                            cx.notify();
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                }
            }
        });
        self.push_poll_task(task);
    }

    /// Создаёт новый запрос (в корне или внутри выбранной коллекции) и сохраняет его сразу.
    pub(super) fn create_new_request_in(
        &mut self,
        collection_id: Option<CollectionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_editor_text_to_active(cx);
        if let Some(active_id) = self.store.active_request_id().cloned()
            && self.pending_saves.contains_key(&active_id)
        {
            self.flush_active_request_save(cx);
        }

        let existing_names: Vec<String> = self
            .store
            .requests_meta()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        let next_num = existing_names.len() + 1;
        let name = format!("Request {next_num}");
        let req = RequestTemplate::new_in_collection(
            RequestId::new(),
            collection_id.clone(),
            name.clone(),
            "",
        );
        let meta = RequestMeta {
            id: req.id.clone(),
            collection_id: collection_id.clone(),
            name,
            sort_order: self.store.requests_meta().len() as i64,
            active_profile_id: Some(req.active_profile_id().clone()),
        };

        if let Some(col_id) = &collection_id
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

        if let Some(worker) = &self.storage {
            let rx = worker.create_request(req.clone());
            // Структурное создание выполняется быстро в SQLite; ждём подтверждения записи.
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    self.save_state = SaveState::Error {
                        message: err.to_string(),
                        count: 1,
                    };
                    self.set_status(format!("Failed to create request: {err}"), cx);
                    cx.notify();
                    return;
                }
                Err(_) => {
                    self.set_status("Timed out waiting to save new request.", cx);
                    cx.notify();
                    return;
                }
            }
        }

        self.store.requests_meta_mut().push(meta);
        self.view_mode = WorkspaceViewMode::Template;
        self.apply_active_request_to_ui(Some(req), true, window, cx);
        self.recompute_save_state();
        self.set_status("Created a new request. Paste a cURL command to start.", cx);
        self.show_toast(ToastKind::Success, "Request created.", cx);
    }

    /// Дублирует запрос вместе с шаблоном, переменными, профилями и независимыми секретами.
    pub(super) fn duplicate_request(
        &mut self,
        source_id: RequestId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_editor_text_to_active(cx);
        if self.store.active_request_id() == Some(&source_id)
            && self.pending_saves.contains_key(&source_id)
        {
            self.flush_active_request_save(cx);
        }
        let Some(source_meta) = self.store.request_meta(&source_id).cloned() else {
            return;
        };
        let existing_names: Vec<String> = self
            .store
            .requests_meta()
            .iter()
            .filter(|r| r.collection_id == source_meta.collection_id)
            .map(|r| r.name.clone())
            .collect();
        let copy_name = unique_copy_name(&source_meta.name, &existing_names);
        let new_id = RequestId::new();
        let Some(worker) = &self.storage else {
            return;
        };
        let rx = worker.duplicate_request(source_id, new_id, copy_name);
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok((copy, sync))) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            let sort_order = app.store.requests_meta().len() as i64;
                            app.store.requests_meta_mut().push(RequestMeta {
                                id: copy.id.clone(),
                                collection_id: copy.collection_id.clone(),
                                name: copy.name.clone(),
                                sort_order,
                                active_profile_id: Some(copy.active_profile_id().clone()),
                            });
                            if let Some(w) = sync.warnings.first() {
                                if w.unavailable {
                                    app.secret_status =
                                        SecretStoreStatus::Unavailable(w.message.clone());
                                }
                                app.set_status(w.message.clone(), cx);
                            } else {
                                app.set_status(format!("Duplicated request '{}'.", copy.name), cx);
                            }
                            app.apply_active_request_to_ui(Some(copy), false, window, cx);
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update(cx, |app, cx| {
                            app.set_status(format!("Failed to duplicate request: {err}"), cx);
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

    /// Перемещает запрос в другую коллекцию или в корень (`None`).
    /// Асинхронно перемещает запрос в указанную коллекцию (или в корень) без блокировки UI-потока.
    ///
    /// Состояние дерева обновляется только после фактического подтверждения SQLite.
    /// Монотонный номер операции не даёт запоздавшему промежуточному ответу откатить более новый перенос.
    pub(super) fn move_request(
        &mut self,
        id: RequestId,
        target_col: Option<CollectionId>,
        cx: &mut Context<Self>,
    ) {
        if !self.store.can_move_request(&id, target_col.as_ref()) {
            self.set_status("Cannot move request: target collection does not exist.", cx);
            cx.notify();
            return;
        }
        let current_col = self
            .pending_request_moves
            .get(&id)
            .map(|(_, pending)| pending.clone())
            .unwrap_or_else(|| {
                self.store
                    .requests_meta()
                    .iter()
                    .find(|r| r.id == id)
                    .and_then(|r| r.collection_id.clone())
                    .or_else(|| {
                        self.store
                            .active_request()
                            .filter(|r| r.id == id)
                            .and_then(|r| r.collection_id.clone())
                    })
            });
        if current_col == target_col {
            return;
        }
        if let Some(worker) = &self.storage {
            self.next_move_seq = self.next_move_seq.wrapping_add(1);
            let seq = self.next_move_seq;
            self.pending_request_moves
                .insert(id.clone(), (seq, target_col.clone()));
            let rx = worker.move_request(id.clone(), target_col.clone());
            let task = cx.spawn(async move |this, cx| {
                loop {
                    match rx.try_recv() {
                        Ok(Ok(())) => {
                            let _ = this.update(cx, |app, cx| {
                                let is_latest = app
                                    .pending_request_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq);
                                if is_latest {
                                    app.pending_request_moves.remove(&id);
                                    app.apply_moved_request(&id, target_col.clone(), cx);
                                }
                            });
                            break;
                        }
                        Ok(Err(err)) => {
                            let _ = this.update(cx, |app, cx| {
                                if app
                                    .pending_request_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq)
                                {
                                    app.pending_request_moves.remove(&id);
                                }
                                app.set_status(format!("Failed to move request: {err}"), cx);
                                cx.notify();
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |app, cx| {
                                if app
                                    .pending_request_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq)
                                {
                                    app.pending_request_moves.remove(&id);
                                }
                                app.set_status(
                                    "Failed to move request: storage worker is unavailable.",
                                    cx,
                                );
                                cx.notify();
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                }
            });
            self.push_poll_task(task);
            return;
        }
        self.apply_moved_request(&id, target_col, cx);
    }

    /// Применяет подтверждённое SQLite перемещение запроса к состоянию дерева и буферу автосохранения.
    fn apply_moved_request(
        &mut self,
        id: &RequestId,
        target_col: Option<CollectionId>,
        cx: &mut Context<Self>,
    ) {
        if self.deleted_request_ids.contains(id) {
            return;
        }
        if let Some(meta) = self
            .store
            .requests_meta_mut()
            .iter_mut()
            .find(|r| &r.id == id)
        {
            meta.collection_id = target_col.clone();
        }
        if let Some(active) = self.store.active_request_mut()
            && &active.id == id
        {
            active.collection_id = target_col.clone();
        }
        if let Some(entry) = self.pending_saves.get_mut(id) {
            entry.template.collection_id = target_col;
        }
        self.set_status("Request moved.", cx);
        cx.notify();
    }

    /// Удаляет запрос, очищает связанные секреты и выбирает другой запрос (или пустой экран).
    pub(super) fn delete_request(
        &mut self,
        id: RequestId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_active = self.store.active_request_id() == Some(&id);
        if let Some(worker) = &self.storage {
            let rx = worker.delete_request(id.clone());
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(warnings)) => {
                    if let Some(w) = warnings.first() {
                        self.set_status(w.message.clone(), cx);
                    }
                }
                Ok(Err(err)) => {
                    self.set_status(format!("Failed to delete request: {err}"), cx);
                    cx.notify();
                    return;
                }
                Err(_) => {
                    self.set_status("Timed out deleting request.", cx);
                    cx.notify();
                    return;
                }
            }
        }

        // Отсеиваем любые запоздавшие операции сохранения/загрузки удалённого запроса.
        self.deleted_request_ids.insert(id.clone());
        self.pending_saves.remove(&id);
        self.profile_secret_loads.retain(|(rid, _), _| rid != &id);
        if was_active {
            self._autosave_task = None;
        }
        self.recompute_save_state();

        let mut deleted = HashSet::new();
        deleted.insert(id.clone());
        let next_id = if was_active {
            self.store.next_request_after_deleting(&deleted)
        } else {
            None
        };
        self.store.requests_meta_mut().retain(|r| r.id != id);
        self.response_slots.remove(&id);
        if matches!(&self.modal, Some(ActiveModal::ConfirmDeleteRequest { request_id, .. }) if request_id == &id)
        {
            self.modal = None;
        }
        if self.history_ui.loaded_for_request.as_ref() == Some(&id) {
            self.history_ui.reset_for_request(None);
        }

        if was_active {
            self.load_or_clear_active(next_id, window, cx);
        }
        self.set_status("Request deleted.", cx);
        cx.notify();
    }

    fn load_or_clear_active(
        &mut self,
        next_id: Option<RequestId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rid) = next_id else {
            self.apply_active_request_to_ui(None, false, window, cx);
            return;
        };
        if let Some(worker) = &self.storage {
            let rx = worker.load_request(rid);
            let task = cx.spawn_in(window, async move |this, cx| {
                loop {
                    match rx.try_recv() {
                        Ok(Ok((req, _))) => {
                            let _ = this.update_in(cx, |app, window, cx| {
                                app.apply_active_request_to_ui(Some(req), false, window, cx);
                            });
                            break;
                        }
                        Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update_in(cx, |app, window, cx| {
                                app.apply_active_request_to_ui(None, false, window, cx);
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                }
            });
            self.push_poll_task(task);
        } else {
            self.apply_active_request_to_ui(None, false, window, cx);
        }
    }

    /// Переключает раскрытость коллекции и сразу сохраняет состояние в SQLite.
    pub(super) fn toggle_collection_expanded(&mut self, id: CollectionId, cx: &mut Context<Self>) {
        if let Some(col) = self.store.collections_mut().iter_mut().find(|c| c.id == id) {
            col.is_expanded = !col.is_expanded;
            let expanded = col.is_expanded;
            if let Some(worker) = &self.storage {
                worker.set_collection_expanded(id, expanded);
            }
            cx.notify();
        }
    }

    /// Асинхронно перемещает коллекцию с проверкой запрета циклической вложенности и существования цели.
    ///
    /// Состояние дерева обновляется только после фактического подтверждения SQLite.
    /// Монотонный номер операции не даёт старому ответу откатить более новый перенос.
    pub(super) fn move_collection(
        &mut self,
        id: CollectionId,
        new_parent: Option<CollectionId>,
        cx: &mut Context<Self>,
    ) {
        if !self.store.can_move_collection(&id, new_parent.as_ref()) {
            self.set_status(
                "Cannot move a collection into itself, its subfolder, or a missing collection.",
                cx,
            );
            cx.notify();
            return;
        }
        let current_parent = self
            .pending_collection_moves
            .get(&id)
            .map(|(_, pending)| pending.clone())
            .unwrap_or_else(|| self.store.collection(&id).and_then(|c| c.parent_id.clone()));
        if current_parent == new_parent {
            return;
        }
        if let Some(worker) = &self.storage {
            self.next_move_seq = self.next_move_seq.wrapping_add(1);
            let seq = self.next_move_seq;
            self.pending_collection_moves
                .insert(id.clone(), (seq, new_parent.clone()));
            let rx = worker.move_collection(id.clone(), new_parent.clone());
            let task = cx.spawn(async move |this, cx| {
                loop {
                    match rx.try_recv() {
                        Ok(Ok(())) => {
                            let _ = this.update(cx, |app, cx| {
                                let is_latest = app
                                    .pending_collection_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq);
                                if is_latest {
                                    app.pending_collection_moves.remove(&id);
                                    app.apply_moved_collection(&id, new_parent.clone(), cx);
                                }
                            });
                            break;
                        }
                        Ok(Err(err)) => {
                            let _ = this.update(cx, |app, cx| {
                                if app
                                    .pending_collection_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq)
                                {
                                    app.pending_collection_moves.remove(&id);
                                }
                                app.set_status(format!("Failed to move collection: {err}"), cx);
                                cx.notify();
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |app, cx| {
                                if app
                                    .pending_collection_moves
                                    .get(&id)
                                    .is_some_and(|(cur_seq, _)| *cur_seq == seq)
                                {
                                    app.pending_collection_moves.remove(&id);
                                }
                                app.set_status(
                                    "Failed to move collection: storage worker is unavailable.",
                                    cx,
                                );
                                cx.notify();
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                }
            });
            self.push_poll_task(task);
            return;
        }
        self.apply_moved_collection(&id, new_parent, cx);
    }

    /// Применяет подтверждённое SQLite перемещение коллекции к локальному дереву.
    fn apply_moved_collection(
        &mut self,
        id: &CollectionId,
        new_parent: Option<CollectionId>,
        cx: &mut Context<Self>,
    ) {
        if let Some(col) = self
            .store
            .collections_mut()
            .iter_mut()
            .find(|c| &c.id == id)
        {
            col.parent_id = new_parent;
        }
        self.set_status("Collection moved.", cx);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Drag & Drop в дереве запросов
    // -------------------------------------------------------------------------

    /// Регистрирует начало перетаскивания элемента дерева.
    pub(super) fn begin_tree_drag(
        &mut self,
        item: super::sidebar::TreeDragItem,
        cx: &mut Context<Self>,
    ) {
        self.tree_drag.clear();
        self.tree_drag.active_item = Some(item);
        cx.notify();
    }

    /// Отменяет активное перетаскивание в дереве запросов (например, по `Escape`).
    pub(super) fn cancel_tree_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was_active = self.tree_drag.is_active();
        let stopped_gpui = cx.stop_active_drag(window);
        self.tree_drag.clear();
        if was_active || stopped_gpui {
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Принудительно раскрывает свёрнутую коллекцию (используется таймером наведения при drag).
    pub(super) fn expand_collection_for_drag(&mut self, id: CollectionId, cx: &mut Context<Self>) {
        if let Some(col) = self.store.collections_mut().iter_mut().find(|c| c.id == id)
            && !col.is_expanded
        {
            col.is_expanded = true;
            if let Some(worker) = &self.storage {
                worker.set_collection_expanded(id, true);
            }
            cx.notify();
        }
    }

    /// Обрабатывает завершение перетаскивания через существующие методы `move_request`/`move_collection`.
    pub(super) fn handle_tree_drop(
        &mut self,
        item: &super::sidebar::TreeDragItem,
        target: super::sidebar::TreeDropTarget,
        cx: &mut Context<Self>,
    ) {
        self.tree_drag.clear();
        match super::sidebar::validate_tree_drop(item, &target, self.store.collections()) {
            super::sidebar::DropValidation::Valid => {
                let target_col = match target {
                    super::sidebar::TreeDropTarget::Root => None,
                    super::sidebar::TreeDropTarget::Collection(cid) => Some(cid),
                };
                match item {
                    super::sidebar::TreeDragItem::Request { id, .. } => {
                        self.move_request(id.clone(), target_col, cx);
                    }
                    super::sidebar::TreeDragItem::Collection { id, .. } => {
                        self.move_collection(id.clone(), target_col, cx);
                    }
                }
            }
            super::sidebar::DropValidation::SameParent => {
                cx.notify();
            }
            super::sidebar::DropValidation::InvalidCycle => {
                self.set_status("Cannot move a collection into itself or its subfolder.", cx);
                cx.notify();
            }
            super::sidebar::DropValidation::MissingTarget => {
                self.set_status("Target collection does not exist.", cx);
                cx.notify();
            }
        }
    }

    /// Обновляет целевую строку, таймер авто-раскрытия (600 мс) и автопрокрутку у границ дерева.
    pub(super) fn update_tree_drag_move(
        &mut self,
        pos: gpui_kit::Point<gpui_kit::Pixels>,
        dragged: &super::sidebar::TreeDragItem,
        rows: &[crate::model::TreeRow],
        dm: DensityMetrics,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.has_active_drag() {
            if self.tree_drag.is_active() {
                self.tree_drag.clear();
                cx.notify();
            }
            return;
        }
        if self.tree_drag.active_item.as_ref() != Some(dragged) {
            self.tree_drag.active_item = Some(dragged.clone());
        }

        let (list_bounds, offset, max_offset) = {
            let state = self.tree_scroll_handle.0.borrow();
            (
                state.base_handle.bounds(),
                state.base_handle.offset(),
                state.base_handle.max_offset(),
            )
        };

        let in_list_x = pos.x >= list_bounds.left() && pos.x <= list_bounds.right();
        let in_list_y = pos.y >= list_bounds.top() && pos.y <= list_bounds.bottom();

        // Определяем цель под курсором и валидируем её.
        let mut new_hover: Option<(
            super::sidebar::TreeDropTarget,
            super::sidebar::DropValidation,
        )> = None;
        let mut expand_candidate: Option<CollectionId> = None;

        if in_list_x && in_list_y && dm.tree_row_h > 0.0 {
            let y_in_content =
                (f32::from(pos.y - list_bounds.top()) - f32::from(offset.y)).max(0.0);
            let row_idx = (y_in_content / dm.tree_row_h).floor() as usize;
            if let Some(row) = rows.get(row_idx) {
                match row {
                    crate::model::TreeRow::Collection {
                        id, is_expanded, ..
                    } => {
                        let target = super::sidebar::TreeDropTarget::Collection(id.clone());
                        let validation = super::sidebar::validate_tree_drop(
                            dragged,
                            &target,
                            self.store.collections(),
                        );
                        new_hover = Some((target, validation));
                        if !is_expanded && validation == super::sidebar::DropValidation::Valid {
                            expand_candidate = Some(id.clone());
                        }
                    }
                    crate::model::TreeRow::Request { collection_id, .. } => {
                        let target = match collection_id {
                            Some(cid) => super::sidebar::TreeDropTarget::Collection(cid.clone()),
                            None => super::sidebar::TreeDropTarget::Root,
                        };
                        let validation = super::sidebar::validate_tree_drop(
                            dragged,
                            &target,
                            self.store.collections(),
                        );
                        new_hover = Some((target, validation));
                    }
                }
            } else {
                let target = super::sidebar::TreeDropTarget::Root;
                let validation =
                    super::sidebar::validate_tree_drop(dragged, &target, self.store.collections());
                new_hover = Some((target, validation));
            }
        }

        let (next_target, next_validation) = match new_hover {
            Some((t, v)) => (Some(t), Some(v)),
            None => (None, None),
        };
        let hover_changed = self.tree_drag.hover_target != next_target
            || self.tree_drag.hover_validation != next_validation;
        self.tree_drag.hover_target = next_target;
        self.tree_drag.hover_validation = next_validation;

        // Авто-раскрытие свёрнутой коллекции через 600 мс (только во время активного drag).
        if self.tree_drag.auto_expand_target != expand_candidate {
            self.tree_drag.cancel_auto_expand();
            if let Some(col_id) = expand_candidate {
                self.tree_drag.auto_expand_target = Some(col_id.clone());
                let expand_gen = self.tree_drag.auto_expand_gen;
                self.tree_drag._auto_expand_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(super::sidebar::AUTO_EXPAND_DELAY_MS))
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if !cx.has_active_drag()
                            || app.tree_drag.auto_expand_gen != expand_gen
                            || app.tree_drag.auto_expand_target.as_ref() != Some(&col_id)
                        {
                            return;
                        }
                        app.tree_drag.cancel_auto_expand();
                        app.expand_collection_for_drag(col_id, cx);
                    });
                }));
            }
        }

        // Автопрокрутка у верхней/нижней границы списка (только во время активного drag).
        let scroll_dir: i8 = if !in_list_x || !in_list_y || f32::from(max_offset.y) <= 0.0 {
            0
        } else {
            let dist_top = f32::from(pos.y - list_bounds.top());
            let dist_bottom = f32::from(list_bounds.bottom() - pos.y);
            if dist_top <= super::sidebar::AUTO_SCROLL_EDGE_PX && f32::from(offset.y) < 0.0 {
                -1
            } else if dist_bottom <= super::sidebar::AUTO_SCROLL_EDGE_PX
                && -f32::from(offset.y) < f32::from(max_offset.y)
            {
                1
            } else {
                0
            }
        };

        if self.tree_drag.auto_scroll_dir != scroll_dir {
            self.tree_drag.cancel_auto_scroll();
            if scroll_dir != 0 {
                self.tree_drag.auto_scroll_dir = scroll_dir;
                let scroll_gen = self.tree_drag.auto_scroll_gen;
                let scroll_handle = self.tree_scroll_handle.clone();
                self.tree_drag._auto_scroll_task =
                    Some(cx.spawn_in(window, async move |this, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(super::sidebar::AUTO_SCROLL_TICK_MS))
                                .await;
                            let keep_going = this
                                .update(cx, |app, cx| {
                                    if !cx.has_active_drag()
                                        || app.tree_drag.auto_scroll_gen != scroll_gen
                                    {
                                        app.tree_drag.clear();
                                        cx.notify();
                                        return false;
                                    }
                                    let (cur, max_off) = {
                                        let st = scroll_handle.0.borrow();
                                        (st.base_handle.offset(), st.base_handle.max_offset())
                                    };
                                    let max_y = f32::from(max_off.y).max(0.0);
                                    let delta = if scroll_dir < 0 {
                                        super::sidebar::AUTO_SCROLL_STEP_PX
                                    } else {
                                        -super::sidebar::AUTO_SCROLL_STEP_PX
                                    };
                                    let next_y = (f32::from(cur.y) + delta).clamp(-max_y, 0.0);
                                    if (next_y - f32::from(cur.y)).abs() < 0.1 {
                                        app.tree_drag.cancel_auto_scroll();
                                        return false;
                                    }
                                    scroll_handle
                                        .0
                                        .borrow()
                                        .base_handle
                                        .set_offset(gpui_kit::point(cur.x, px(next_y)));
                                    cx.notify();
                                    true
                                })
                                .unwrap_or(false);
                            if !keep_going {
                                break;
                            }
                        }
                    }));
            }
        }

        if hover_changed {
            cx.notify();
        }
    }

    /// Запрашивает удаление коллекции: если она непустая, открывает окно подтверждения.
    pub(super) fn request_delete_collection(
        &mut self,
        id: CollectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(col) = self.store.collection(&id).cloned() else {
            return;
        };
        let (sub_count, req_count) = self.store.collection_descendant_counts(&id);
        if sub_count == 0 && req_count == 0 {
            self.execute_delete_collection(id, window, cx);
            return;
        }
        self.request_delete_collection_async(id, col.name, sub_count, req_count, cx);
    }

    fn execute_delete_collection(
        &mut self,
        id: CollectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed_cols: HashSet<CollectionId> =
            self.store.collection_subtree_ids(&id).into_iter().collect();
        let removed_reqs: HashSet<RequestId> = self
            .store
            .requests_meta()
            .iter()
            .filter(|r| {
                r.collection_id
                    .as_ref()
                    .is_some_and(|cid| removed_cols.contains(cid))
            })
            .map(|r| r.id.clone())
            .collect();

        let active_deleted = self
            .store
            .active_request_id()
            .is_some_and(|aid| removed_reqs.contains(aid));

        if let Some(worker) = &self.storage {
            let rx = worker.delete_collection(id.clone());
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok((_req_ids, _warnings))) => {}
                Ok(Err(err)) => {
                    self.set_status(format!("Failed to delete collection: {err}"), cx);
                    cx.notify();
                    return;
                }
                Err(_) => {
                    self.set_status("Timed out deleting collection.", cx);
                    cx.notify();
                    return;
                }
            }
        }

        for rid in &removed_reqs {
            self.deleted_request_ids.insert(rid.clone());
            self.pending_saves.remove(rid);
            self.profile_secret_loads.retain(|(r, _), _| r != rid);
        }
        if active_deleted {
            self._autosave_task = None;
        }
        self.recompute_save_state();

        let next_id = if active_deleted {
            self.store.next_request_after_deleting(&removed_reqs)
        } else {
            None
        };
        self.store
            .collections_mut()
            .retain(|c| !removed_cols.contains(&c.id));
        self.store
            .requests_meta_mut()
            .retain(|r| !removed_reqs.contains(&r.id));
        for rid in &removed_reqs {
            self.response_slots.remove(rid);
        }
        self.modal = None;

        if active_deleted {
            self.load_or_clear_active(next_id, window, cx);
        }
        self.set_status("Collection deleted.", cx);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Профили переменных
    // -------------------------------------------------------------------------

    /// Переключает активный профиль запроса, предварительно сохраняя текущие правки.
    /// Выполняющийся HTTP-запрос не затрагивается, так как использует отдельный снимок.
    pub(super) fn select_profile(
        &mut self,
        profile_id: ProfileId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.store.active_request() else {
            return;
        };
        if active.active_profile_id() == &profile_id {
            return;
        }
        let needs_secret_load = active
            .profile(&profile_id)
            .is_some_and(|p| !p.secrets_loaded && !p.secret_refs.is_empty());

        self.sync_editor_text_to_active(cx);
        if let Some(active_id) = self.store.active_request_id().cloned()
            && self.pending_saves.contains_key(&active_id)
        {
            self.flush_active_request_save(cx);
        }

        if let Some(active_mut) = self.store.active_request_mut()
            && active_mut.select_profile(&profile_id).is_err()
        {
            return;
        }
        self.store.sync_active_meta();
        self.flush_active_request_save(cx);
        self.sync_variable_inputs(window, cx);
        self.refresh_resolved_editor(window, cx);

        if needs_secret_load
            && let Some(worker) = &self.storage
            && let Some(active_now) = self.store.active_request_mut()
            && let Some(profile) = active_now.profile_mut(&profile_id)
        {
            let refs = profile.secret_refs.clone();
            let start_revs: std::collections::BTreeMap<VariableId, u64> = refs
                .keys()
                .map(|vid| (vid.clone(), profile.value_rev(vid)))
                .collect();
            profile.secrets_loading = true;
            let req_id = active_now.id.clone();
            let pid = profile_id;
            self.secret_load_seq = self.secret_load_seq.wrapping_add(1);
            let load_gen = self.secret_load_seq;
            self.profile_secret_loads
                .insert((req_id.clone(), pid.clone()), load_gen);
            let rx = worker.load_profile_secrets(refs);
            let task = cx.spawn_in(window, async move |this, cx| {
                loop {
                    match rx.try_recv() {
                        Ok((loaded, warnings, complete)) => {
                            let _ = this.update_in(cx, |app, window, cx| {
                                if app.profile_secret_loads.get(&(req_id.clone(), pid.clone()))
                                    != Some(&load_gen)
                                {
                                    return;
                                }
                                if app.deleted_request_ids.contains(&req_id) {
                                    return;
                                }
                                if let Some(req) = app.store.active_request_mut()
                                    && req.id == req_id
                                {
                                    let valid_secret_ids: HashSet<VariableId> = req
                                        .definitions()
                                        .iter()
                                        .filter(|d| d.var_type == VariableType::Secret)
                                        .map(|d| d.id.clone())
                                        .collect();
                                    if let Some(p) = req.profile_mut(&pid) {
                                        for (vid, val) in loaded {
                                            if !valid_secret_ids.contains(&vid) {
                                                continue;
                                            }
                                            let start_rev =
                                                start_revs.get(&vid).copied().unwrap_or(0);
                                            p.apply_loaded_secret(
                                                vid,
                                                val.as_str().to_string(),
                                                start_rev,
                                            );
                                        }
                                        p.secrets_loading = false;
                                        p.secrets_loaded = complete;
                                    }
                                }
                                if let Some(w) = warnings.first() {
                                    if w.unavailable {
                                        app.secret_status =
                                            SecretStoreStatus::Unavailable(w.message.clone());
                                    }
                                    app.set_status(w.message.clone(), cx);
                                }
                                app.sync_variable_inputs(window, cx);
                                app.refresh_resolved_editor(window, cx);
                                cx.notify();
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = this.update(cx, |app, cx| {
                                if app.profile_secret_loads.get(&(req_id.clone(), pid.clone()))
                                    == Some(&load_gen)
                                    && let Some(req) = app.store.active_request_mut()
                                    && req.id == req_id
                                    && let Some(p) = req.profile_mut(&pid)
                                {
                                    p.secrets_loading = false;
                                    cx.notify();
                                }
                            });
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(10))
                                .await;
                        }
                    }
                }
            });
            self.push_poll_task(task);
        }
        cx.notify();
    }

    pub(super) fn delete_profile(
        &mut self,
        profile_id: ProfileId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let Some(active) = self.store.active_request_mut() else {
                return;
            };
            if let Err(err) = active.delete_profile(&profile_id) {
                self.set_status(err.to_string(), cx);
                cx.notify();
                return;
            }
        }
        // Не удаляем секреты из keyring до коммита SQLite: `save_request_payload` сам очистит
        // старые `secret_ref` только ПОСЛЕ успешного `tx.commit()`.
        self.flush_active_request_save(cx);
        self.sync_variable_inputs(window, cx);
        self.refresh_resolved_editor(window, cx);
        self.set_status("Profile deleted.", cx);
        cx.notify();
    }

    pub(super) fn remove_unused_variable(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(active) = self.store.active_request_mut() else {
            return;
        };
        match active.remove_unused_variable(name) {
            Ok(_refs) => {
                self.var_inputs.remove(name);
                self.var_subscriptions.remove(name);
                self.var_input_types.remove(name);
                // Очистка `secret_ref` в keyring выполняется строго после успешного коммита SQLite.
                self.flush_active_request_save(cx);
                self.set_status(format!("Removed variable '{name}' from all profiles."), cx);
                cx.notify();
            }
            Err(err) => {
                self.set_status(err.to_string(), cx);
                cx.notify();
            }
        }
    }

    /// Создаёт недостающие поля ввода для активных переменных и синхронизирует их значения.
    pub(super) fn sync_variable_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.store.active_request() else {
            self.var_inputs.clear();
            self.var_subscriptions.clear();
            self.var_input_types.clear();
            return;
        };
        let active_defs: Vec<(String, VariableType, String)> = active
            .active_variables()
            .into_iter()
            .map(|(def, val)| (def.name.clone(), def.var_type, val.as_str().to_string()))
            .collect();
        let active_names: HashSet<String> = active_defs.iter().map(|(n, _, _)| n.clone()).collect();
        self.var_inputs.retain(|k, _| active_names.contains(k));
        self.var_subscriptions
            .retain(|k, _| active_names.contains(k));
        self.var_input_types.retain(|k, _| active_names.contains(k));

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
                            let changed = this
                                .store
                                .active_request_mut()
                                .and_then(|r| {
                                    let old = r.value(&var_name).map(|v| v.as_str().to_string());
                                    if old.as_deref() == Some(new_val.as_str()) {
                                        return None;
                                    }
                                    r.set_variable_value(&var_name, new_val).ok()
                                })
                                .is_some();
                            if changed {
                                this.refresh_resolved_editor(window, cx);
                                this.schedule_request_autosave(cx);
                                cx.notify();
                            }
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
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |app, cx| {
                app.status_notice = None;
                cx.notify();
            });
        }));
    }

    fn capture_history_direction(
        &mut self,
        direction: HistoryDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history_capture_gen = self.history_capture_gen.wrapping_add(1);
        let capture_gen = self.history_capture_gen;
        self.pending_history_direction = Some(direction);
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
    fn copy_current_view(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.store.active_request() else {
            return;
        };
        let (text, label) = match self.view_mode {
            WorkspaceViewMode::Template => {
                (active.template.clone(), "Template copied to clipboard.")
            }
            WorkspaceViewMode::Resolved => {
                let validation = active.validate_resolved();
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
                let text = active.resolved_curl().text;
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
        self.show_toast(ToastKind::Success, label, cx);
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

    pub(super) fn format_active_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.active_request().is_none() {
            return;
        }
        let current = self.template_editor.read(cx).value().to_string();
        if let Some(active) = self.store.active_request_mut() {
            active.sync_template(current.clone());
        }
        let Some(active) = self.store.active_request() else {
            return;
        };
        match active.formatted_template() {
            Ok(formatted) => {
                if formatted == current {
                    self.set_status("Command is already formatted.", cx);
                    self.show_toast(ToastKind::Info, "Command is already formatted.", cx);
                    cx.notify();
                    return;
                }
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(0..current.len(), formatted.clone())], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;
                if let Some(active_mut) = self.store.active_request_mut() {
                    active_mut.sync_template(formatted);
                }
                self.refresh_resolved_editor(window, cx);
                self.sync_variable_inputs(window, cx);
                self.schedule_request_autosave(cx);
                self.set_status("Formatted cURL command (Ctrl+Z to undo).", cx);
                cx.notify();
            }
            Err(err) => {
                self.set_status(format!("Cannot format: {}", err.message()), cx);
                cx.notify();
            }
        }
    }

    // -------------------------------------------------------------------------
    // Выполнение HTTP-запросов (неизменяемый снимок)
    // -------------------------------------------------------------------------

    pub(super) fn send_active_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Если пользователь работает внутри открытого модального окна/оверлея — отправлять нельзя.
        if self.has_blocking_layer() {
            return;
        }
        if self.active_execution.is_some() {
            self.set_status("A request is already running. Cancel it first.", cx);
            cx.notify();
            return;
        }
        self.sync_editor_text_to_active(cx);
        let Some(active) = self.store.active_request() else {
            return;
        };
        if active.active_profile_has_unloaded_referenced_secrets() {
            self.set_status(
                "Cannot send: secrets are still loading from the system keyring.",
                cx,
            );
            cx.notify();
            return;
        }
        let request_id = active.id.clone();
        let history_snapshot = self.capture_execution_snapshot();
        let snapshot = active.snapshot();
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
            .entry(request_id.clone())
            .or_default()
            .clear_error();
        let started = Instant::now();
        let cancel = crate::model::CancellationHandle::new();
        let cancel_bg = cancel.clone();
        let history_secret_hints = prepared.secret_values().to_vec();
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            let result = execute_prepared_request(&prepared, &cancel_bg);
            let _ = tx.send(result);
        });

        let req_for_poll = request_id.clone();
        let poll_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(result) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.finish_execution(req_for_poll.clone(), result, window, cx);
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.finish_execution(
                                req_for_poll.clone(),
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

        let req_for_timer = request_id.clone();
        let timer_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep_going = this
                    .update(cx, |app, cx| {
                        if let Some(exec) = &mut app.active_execution
                            && exec.request_id == req_for_timer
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
            history_snapshot,
            history_secret_hints,
            started,
            elapsed: Duration::ZERO,
            cancel,
            _poll_task: poll_task,
            _timer_task: timer_task,
        });
        self.set_status("Sending request…", cx);
        cx.notify();
    }

    fn finish_execution(
        &mut self,
        source_request_id: RequestId,
        result: Result<crate::model::HttpResponse, ExecutionError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (history_snapshot, history_secret_hints) = if self
            .active_execution
            .as_ref()
            .is_some_and(|e| e.request_id == source_request_id)
        {
            if let Some(exec) = self.active_execution.take() {
                (exec.history_snapshot, exec.history_secret_hints)
            } else {
                (None, Vec::new())
            }
        } else {
            (None, Vec::new())
        };
        let finished_at_ms = crate::model::history::now_unix_ms();
        let is_active = self.store.active_request_id() == Some(&source_request_id);
        let slot = self.response_slots.entry(source_request_id).or_default();
        let history_run = match result {
            Ok(resp) => {
                let status = resp.status_label();
                let time = format_duration_display(resp.elapsed);
                let run = history_snapshot.map(|snap| {
                    crate::model::history::CompletedHistoryRun::from_response(
                        snap,
                        &resp,
                        finished_at_ms,
                        &history_secret_hints,
                    )
                });
                slot.set_response(resp);
                if is_active {
                    self.sync_active_response_editors(window, cx);
                    self.ensure_response_view_prepared(cx);
                    self.set_status(format!("Response received: {status} in {time}."), cx);
                } else {
                    self.set_status(
                        format!("Background request finished: {status} ({time})."),
                        cx,
                    );
                }
                run
            }
            Err(err) => {
                let title = err.kind.title().to_string();
                let run = history_snapshot.map(|snap| {
                    crate::model::history::CompletedHistoryRun::from_error(
                        snap,
                        &err,
                        finished_at_ms,
                        &history_secret_hints,
                    )
                });
                slot.set_error(err);
                if is_active {
                    self.set_status(title, cx);
                } else {
                    self.set_status(format!("Background request failed: {title}."), cx);
                }
                run
            }
        };
        if let Some(run) = history_run {
            self.record_history_run(run, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_active_request(&mut self, cx: &mut Context<Self>) {
        if let Some(exec) = &self.active_execution {
            exec.cancel.cancel();
            self.set_status("Cancelling request…", cx);
            cx.notify();
        }
    }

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

    fn sync_active_response_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(req_id) = self.store.active_request_id().cloned() else {
            return;
        };
        let Some(slot) = self.response_slots.get(&req_id) else {
            return;
        };
        let resp_gen = slot.response_gen;
        if let Some(resp) = &slot.response
            && self.response_ui.mode == ResponseViewMode::Raw
            && let Some(raw_text) = resp.body_as_utf8()
        {
            self.response_ui
                .sync_raw_editor(req_id.clone(), resp_gen, raw_text, window, cx);
        }
        if self.response_ui.mode == ResponseViewMode::Pretty
            && let PrettyState::Ready(payload) = &slot.pretty
        {
            self.response_ui
                .sync_pretty_editor(req_id, resp_gen, payload, window, cx);
        }
    }

    fn ensure_response_view_prepared(&mut self, cx: &mut Context<Self>) {
        let Some(req_id) = self.store.active_request_id().cloned() else {
            return;
        };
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
                let bg_resp = resp;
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
                let bg_resp = resp;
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
        let Some(req_id) = self.store.active_request_id() else {
            return;
        };
        let Some(slot) = self.response_slots.get(req_id) else {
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

    // -------------------------------------------------------------------------
    // Модальные формы
    // -------------------------------------------------------------------------

    pub(super) fn change_variable_type(
        &mut self,
        name: String,
        new_type: VariableType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.store.active_request_mut() else {
            return;
        };
        if let Err(err) = active.set_variable_type(&name, new_type) {
            self.set_status(err.to_string(), cx);
            cx.notify();
            return;
        }
        self.sync_variable_inputs(window, cx);
        self.refresh_resolved_editor(window, cx);
        // Сохраняем немедленно, чтобы перевод в Secret сразу перенёс значения в Secret Service
        // и очистил `plain_value` в SQLite.
        self.record_active_dirty();
        self.flush_active_request_save(cx);
        if new_type == VariableType::Secret {
            self.set_status(
                format!("Changed '{name}' to Secret. Existing values moved to secret storage."),
                cx,
            );
        } else {
            self.set_status(format!("Changed '{name}' to {}.", new_type.label()), cx);
        }
        cx.notify();
    }

    pub(super) fn open_create_variable_from_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view_mode != WorkspaceViewMode::Template {
            self.set_status("Switch to Template view to create a variable.", cx);
            cx.notify();
            return;
        }
        self.capture_focus_before_overlay(window, cx);
        self.sync_editor_text_to_active(cx);
        let Some(active) = self.store.active_request() else {
            return;
        };
        let range = self.template_editor.read(cx).selected_range();
        let Ok(selected) = active.slice_checked(&range).map(ToString::to_string) else {
            self.set_status("Select a non-empty value in the editor first.", cx);
            cx.notify();
            return;
        };
        let suggested_type = crate::model::variable::suggest_variable_type("", Some(&selected));
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. token, item_id, date_from"));
        let selected_for_sub = selected.clone();
        let sub = cx.subscribe(&name_input, move |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::CreateVariable {
                    error, var_type, ..
                }) = &mut this.modal
            {
                let value = state.read(cx).value();
                *error = if value.is_empty() {
                    None
                } else {
                    validate_variable_name(&value).err().map(|e| e.message())
                };
                if !value.is_empty() && validate_variable_name(&value).is_ok() {
                    *var_type = crate::model::variable::suggest_variable_type(
                        &value,
                        Some(&selected_for_sub),
                    );
                }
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

    pub(super) fn open_define_placeholder(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let initial_type = crate::model::variable::suggest_variable_type(&name, None);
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
            var_type: initial_type,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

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

        let Some(range) = selection_range else {
            let Some(active) = self.store.active_request_mut() else {
                return;
            };
            match active.define_variable(&name, var_type, "") {
                Ok(()) => {
                    self.modal = None;
                    self.store.workspace_state_mut().right_panel_open = true;
                    self.sync_variable_inputs(window, cx);
                    self.refresh_resolved_editor(window, cx);
                    self.flush_active_request_save(cx);
                    self.save_workspace_state_now(cx);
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

        let result = match self.store.active_request_mut() {
            Some(active) => active.create_variable(range, &name, var_type),
            None => return,
        };
        match result {
            Ok(CreateVariableOutcome::Created { name, edit }) => {
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(edit.range, edit.replacement)], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;
                self.modal = None;
                self.store.workspace_state_mut().right_panel_open = true;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.flush_active_request_save(cx);
                self.save_workspace_state_now(cx);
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
        let result = match self.store.active_request_mut() {
            Some(active) => active.reuse_variable(range, &name),
            None => return,
        };
        match result {
            Ok(edit) => {
                self.suppress_editor_sync = true;
                self.template_editor.update(cx, |state, cx| {
                    state.replace_ranges([(edit.range, edit.replacement)], window, cx);
                    state.focus(window, cx);
                });
                self.suppress_editor_sync = false;
                self.modal = None;
                self.store.workspace_state_mut().right_panel_open = true;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.flush_active_request_save(cx);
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

    pub(super) fn open_rename_variable(
        &mut self,
        old_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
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
        let result = match self.store.active_request_mut() {
            Some(active) => active.rename_variable(&old_name, &new_name),
            None => return,
        };
        match result {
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
                self.flush_active_request_save(cx);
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

    pub(super) fn open_rename_request(
        &mut self,
        request_id: RequestId,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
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

    fn submit_rename_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::RenameRequest {
            request_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let request_id = request_id.clone();
        let trimmed = name_input.read(cx).value().trim().to_string();
        if trimmed.is_empty() {
            if let Some(ActiveModal::RenameRequest { error, .. }) = &mut self.modal {
                *error = Some("Request name cannot be empty.".into());
            }
            cx.notify();
            return;
        }
        if let Some(worker) = &self.storage {
            let rx = worker.rename_request(request_id.clone(), trimmed.clone());
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if let Some(ActiveModal::RenameRequest { error, .. }) = &mut self.modal {
                        *error = Some(err.to_string());
                    }
                    cx.notify();
                    return;
                }
                Err(_) => {
                    if let Some(ActiveModal::RenameRequest { error, .. }) = &mut self.modal {
                        *error = Some("Timed out waiting to rename request.".into());
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(meta) = self
            .store
            .requests_meta_mut()
            .iter_mut()
            .find(|r| r.id == request_id)
        {
            meta.name = trimmed.clone();
        }
        if let Some(active) = self.store.active_request_mut()
            && active.id == request_id
        {
            active.name = trimmed.clone();
        }
        if let Some(entry) = self.pending_saves.get_mut(&request_id) {
            entry.template.name = trimmed;
        }
        self.modal = None;
        self.template_editor
            .update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub(super) fn open_create_collection(
        &mut self,
        parent_id: Option<CollectionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Collection name"));
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::CreateCollection { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| state.focus(window, cx));
        self.modal = Some(ActiveModal::CreateCollection {
            parent_id,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    fn submit_create_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::CreateCollection {
            parent_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let parent_id = parent_id.clone();
        let trimmed = name_input.read(cx).value().trim().to_string();
        if trimmed.is_empty() {
            if let Some(ActiveModal::CreateCollection { error, .. }) = &mut self.modal {
                *error = Some("Collection name cannot be empty.".into());
            }
            cx.notify();
            return;
        }
        let col = CollectionMeta {
            id: CollectionId::new(),
            parent_id: parent_id.clone(),
            name: trimmed.clone(),
            sort_order: self.store.collections().len() as i64,
            is_expanded: true,
        };
        if let Some(worker) = &self.storage {
            let rx = worker.create_collection(col.clone());
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if let Some(ActiveModal::CreateCollection { error, .. }) = &mut self.modal {
                        *error = Some(err.to_string());
                    }
                    cx.notify();
                    return;
                }
                Err(_) => {
                    if let Some(ActiveModal::CreateCollection { error, .. }) = &mut self.modal {
                        *error = Some("Timed out waiting to create collection.".into());
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(pid) = &parent_id
            && let Some(parent) = self
                .store
                .collections_mut()
                .iter_mut()
                .find(|c| &c.id == pid)
            && !parent.is_expanded
        {
            parent.is_expanded = true;
            if let Some(worker) = &self.storage {
                worker.set_collection_expanded(pid.clone(), true);
            }
        }
        self.store.collections_mut().push(col);
        self.modal = None;
        self.set_status(format!("Created collection '{trimmed}'."), cx);
        self.close_modal(window, cx);
    }

    pub(super) fn open_rename_collection(
        &mut self,
        collection_id: CollectionId,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Collection name")
                .default_value(current_name)
        });
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::RenameCollection { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.modal = Some(ActiveModal::RenameCollection {
            collection_id,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    fn submit_rename_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::RenameCollection {
            collection_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let collection_id = collection_id.clone();
        let trimmed = name_input.read(cx).value().trim().to_string();
        if trimmed.is_empty() {
            if let Some(ActiveModal::RenameCollection { error, .. }) = &mut self.modal {
                *error = Some("Collection name cannot be empty.".into());
            }
            cx.notify();
            return;
        }
        if let Some(worker) = &self.storage {
            let rx = worker.rename_collection(collection_id.clone(), trimmed.clone());
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if let Some(ActiveModal::RenameCollection { error, .. }) = &mut self.modal {
                        *error = Some(err.to_string());
                    }
                    cx.notify();
                    return;
                }
                Err(_) => {
                    if let Some(ActiveModal::RenameCollection { error, .. }) = &mut self.modal {
                        *error = Some("Timed out waiting to rename collection.".into());
                    }
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(col) = self
            .store
            .collections_mut()
            .iter_mut()
            .find(|c| c.id == collection_id)
        {
            col.name = trimmed;
        }
        self.close_modal(window, cx);
    }

    pub(super) fn open_create_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_focus_before_overlay(window, cx);
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Default, Staging, Prod"));
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::CreateProfile { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| state.focus(window, cx));
        self.modal = Some(ActiveModal::CreateProfile {
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    fn submit_create_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::CreateProfile { name_input, .. }) = &self.modal else {
            return;
        };
        let name = name_input.read(cx).value().to_string();
        let new_pid = {
            let Some(active) = self.store.active_request_mut() else {
                return;
            };
            match active.create_profile(&name) {
                Ok(pid) => {
                    let _ = active.select_profile(&pid);
                    pid
                }
                Err(err) => {
                    if let Some(ActiveModal::CreateProfile { error, .. }) = &mut self.modal {
                        *error = Some(err.to_string());
                    }
                    cx.notify();
                    return;
                }
            }
        };
        let _ = new_pid;
        self.modal = None;
        self.sync_variable_inputs(window, cx);
        self.refresh_resolved_editor(window, cx);
        self.flush_active_request_save(cx);
        self.set_status(format!("Created profile '{}'.", name.trim()), cx);
        cx.notify();
    }

    pub(super) fn open_duplicate_profile(
        &mut self,
        source_profile_id: ProfileId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let suggestion = self
            .store
            .active_request()
            .and_then(|req| {
                let src = req.profile(&source_profile_id)?;
                let existing: Vec<String> = req.profiles().iter().map(|p| p.name.clone()).collect();
                Some(unique_copy_name(&src.name, &existing))
            })
            .unwrap_or_else(|| "Profile Copy".to_string());
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("New profile name")
                .default_value(suggestion)
        });
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::DuplicateProfile { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.modal = Some(ActiveModal::DuplicateProfile {
            source_profile_id,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    fn submit_duplicate_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::DuplicateProfile {
            source_profile_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let source_pid = source_profile_id.clone();
        let name = name_input.read(cx).value().to_string();
        let result = match self.store.active_request_mut() {
            Some(active) => active.duplicate_profile(&source_pid, &name).inspect(|pid| {
                let _ = active.select_profile(pid);
            }),
            None => return,
        };
        match result {
            Ok(_) => {
                self.modal = None;
                self.sync_variable_inputs(window, cx);
                self.refresh_resolved_editor(window, cx);
                self.flush_active_request_save(cx);
                self.set_status(format!("Duplicated profile '{}'.", name.trim()), cx);
                cx.notify();
            }
            Err(err) => {
                if let Some(ActiveModal::DuplicateProfile { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    pub(super) fn open_rename_profile(
        &mut self,
        profile_id: ProfileId,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Profile name")
                .default_value(current_name)
        });
        let sub = cx.subscribe(&name_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ActiveModal::RenameProfile { error, .. }) = &mut this.modal
            {
                *error = None;
                cx.notify();
            }
        });
        name_input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.modal = Some(ActiveModal::RenameProfile {
            profile_id,
            name_input,
            error: None,
            _subscription: sub,
        });
        cx.notify();
    }

    fn submit_rename_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ActiveModal::RenameProfile {
            profile_id,
            name_input,
            ..
        }) = &self.modal
        else {
            return;
        };
        let pid = profile_id.clone();
        let name = name_input.read(cx).value().to_string();
        let res = match self.store.active_request_mut() {
            Some(active) => active.rename_profile(&pid, &name),
            None => return,
        };
        match res {
            Ok(()) => {
                self.flush_active_request_save(cx);
                self.show_toast(ToastKind::Success, "Profile renamed.", cx);
                self.close_modal(window, cx);
            }
            Err(err) => {
                if let Some(ActiveModal::RenameProfile { error, .. }) = &mut self.modal {
                    *error = Some(err.to_string());
                }
                cx.notify();
            }
        }
    }

    pub(super) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // При закрытии импорта немедленно отменяем запущенный процесс адаптера.
        if let Some(ActiveModal::ImportRequest(state)) = &mut self.modal {
            state.cancel_running();
        }
        self.modal = None;
        self.restore_focus_after_overlay(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_response_layout(&mut self, cx: &mut Context<Self>) {
        let ws = self.store.workspace_state_mut();
        ws.response_layout = match ws.response_layout {
            ResponseLayoutMode::Bottom => ResponseLayoutMode::Right,
            ResponseLayoutMode::Right => ResponseLayoutMode::Bottom,
        };
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Настройки внешнего вида, тем, плотности и размера шрифта редактора
    // -------------------------------------------------------------------------

    /// Переключает режим `System` / `Light` / `Dark` и применяет тему без сброса состояния.
    pub(super) fn set_appearance_mode(
        &mut self,
        mode: AppearanceMode,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.system_is_dark = matches!(
            window.appearance(),
            gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
        );
        self.store.workspace_state_mut().appearance.mode = mode;
        apply_appearance(
            &self.store.workspace_state().appearance,
            self.system_is_dark,
            cx,
        );
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    /// Выбирает тему в соответствующем слоте (`Light` или `Dark`) и при необходимости
    /// переключает активный режим на эту полярность, чтобы пользователь сразу увидел выбор.
    pub(super) fn select_theme(
        &mut self,
        theme_id: &str,
        is_dark: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.system_is_dark = matches!(
            window.appearance(),
            gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
        );
        let appearance = &mut self.store.workspace_state_mut().appearance;
        if is_dark {
            appearance.dark_theme_id = theme_id.to_string();
            if appearance.mode != AppearanceMode::Dark && appearance.mode != AppearanceMode::System
            {
                appearance.mode = AppearanceMode::Dark;
            }
        } else {
            appearance.light_theme_id = theme_id.to_string();
            if appearance.mode != AppearanceMode::Light && appearance.mode != AppearanceMode::System
            {
                appearance.mode = AppearanceMode::Light;
            }
        }
        apply_appearance(
            &self.store.workspace_state().appearance,
            self.system_is_dark,
            cx,
        );
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    /// Переключает плотность интерфейса (`Compact` / `Comfortable` / `Spacious`).
    pub(super) fn set_interface_density(
        &mut self,
        density: InterfaceDensity,
        cx: &mut Context<Self>,
    ) {
        self.store.workspace_state_mut().appearance.density = density;
        apply_appearance(
            &self.store.workspace_state().appearance,
            self.system_is_dark,
            cx,
        );
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    /// Изменяет размер шрифта редактора на `delta` (в диапазоне `11..=22 px`).
    pub(super) fn adjust_editor_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = self.store.workspace_state().appearance.editor_font_size + delta;
        self.set_editor_font_size(next, cx);
    }

    /// Устанавливает независимый размер шрифта редактора (`11..=22 px`).
    pub(super) fn set_editor_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.store.workspace_state_mut().appearance.editor_font_size = clamp_editor_font_size(size);
        apply_appearance(
            &self.store.workspace_state().appearance,
            self.system_is_dark,
            cx,
        );
        self.save_workspace_state_now(cx);
        cx.notify();
    }

    /// Сбрасывает только настройки внешнего вида (темы, плотность, шрифт редактора).
    pub(super) fn reset_appearance_settings(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.system_is_dark = matches!(
            window.appearance(),
            gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
        );
        self.store.workspace_state_mut().appearance = AppearanceSettings::default();
        apply_appearance(
            &self.store.workspace_state().appearance,
            self.system_is_dark,
            cx,
        );
        self.save_workspace_state_now(cx);
        self.show_toast(
            ToastKind::Info,
            "Appearance settings reset to defaults (Graphite Dark, Comfortable, 14 px).",
            cx,
        );
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Рендеринг
    // -------------------------------------------------------------------------

    fn render_top_bar(
        &self,
        colors: &SurfaceColors,
        dm: &DensityMetrics,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_meta = self
            .store
            .active_request()
            .map(|a| (a.id.clone(), a.name.clone()));
        let ws = self.store.workspace_state();
        let left_open = ws.left_panel_open;
        let right_open = ws.right_panel_open;
        let response_layout = ws.response_layout;

        div()
            .h(px(dm.top_bar_h))
            .flex_none()
            .w_full()
            .bg(colors.sidebar_bg)
            .border_b_1()
            .border_color(colors.separator)
            .px(px(dm.pad_md))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(dm.gap_md))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(dm.gap_md))
                    .min_w_0()
                    .child(
                        icon_button_d(
                            "toggle-left-panel",
                            if left_open {
                                IconName::PanelLeftClose
                            } else {
                                IconName::PanelLeft
                            },
                            "Toggle Requests panel (Ctrl+B)",
                            dm,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_left_panel(cx);
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(Metrics::RADIUS_MD))
                            .bg(colors.accent_soft)
                            .child(img("branding/curlforge-128.png").size(px(18.0)).flex_none())
                            .child(
                                div()
                                    .text_size(px(dm.font_secondary))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.accent_text)
                                    .child("CurlForge"),
                            ),
                    )
                    .when_some(active_meta, |el, (active_id, active_name)| {
                        let rename_name = active_name.clone();
                        el.child(
                            div()
                                .text_size(px(dm.font_body))
                                .text_color(colors.text_muted)
                                .child("/"),
                        )
                        .child(
                            div()
                                .text_size(px(dm.font_body))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text_primary)
                                .truncate()
                                .child(active_name),
                        )
                        .child(
                            icon_button_d(
                                "rename-request",
                                LucideIcon::Pencil,
                                "Rename request (F2)",
                                dm,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_rename_request(
                                        active_id.clone(),
                                        rename_name.clone(),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(dm.gap_md))
                    .flex_none()
                    // Кнопка быстрого поиска запросов (`Ctrl+P`).
                    .child(
                        div()
                            .id("top-quick-search-btn")
                            .h(px(dm.btn_h))
                            .min_w(px(190.0))
                            .px(px(10.0))
                            .rounded(px(Metrics::RADIUS_MD))
                            .bg(colors.input_bg)
                            .border_1()
                            .border_color(colors.border)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(dm.gap_md))
                            .hover(|s| s.bg(colors.hover_row).border_color(colors.focus_ring))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_quick_search(window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(px(15.0))
                                            .text_color(colors.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(dm.font_secondary))
                                            .text_color(colors.text_muted)
                                            .child("Find request…"),
                                    ),
                            )
                            .child(Kbd::label("Ctrl+P")),
                    )
                    .child(
                        icon_button_d(
                            "top-command-palette-btn",
                            LucideIcon::Command,
                            "Command palette (Ctrl+Shift+P)",
                            dm,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_command_palette(window, cx);
                        })),
                    )
                    .child(div().w(px(1.0)).h(px(20.0)).bg(colors.separator))
                    .child(
                        icon_button_d(
                            "toggle-layout",
                            match response_layout {
                                ResponseLayoutMode::Bottom => LucideIcon::Columns2,
                                ResponseLayoutMode::Right => LucideIcon::Rows2,
                            },
                            match response_layout {
                                ResponseLayoutMode::Bottom => {
                                    "Switch to horizontal layout (Editor+Variables | Response)"
                                }
                                ResponseLayoutMode::Right => {
                                    "Switch to vertical layout (Editor above Response)"
                                }
                            },
                            dm,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_response_layout(cx);
                        })),
                    )
                    .child(
                        icon_button_d(
                            "toggle-right-panel",
                            if right_open {
                                IconName::PanelRightClose
                            } else {
                                IconName::PanelRight
                            },
                            "Toggle Variables panel (Ctrl+Shift+B)",
                            dm,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_right_panel(cx);
                        })),
                    )
                    .child(
                        icon_button_d(
                            "toggle-history-settings",
                            LucideIcon::Settings2,
                            "Settings (Ctrl+,)",
                            dm,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_modal(SettingsTab::Appearance, window, cx);
                        })),
                    ),
            )
    }

    fn render_empty_workspace(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .size_full()
            .bg(colors.app_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(Metrics::SPACE_6))
            .child(
                div()
                    .w(px(520.0))
                    .max_w_full()
                    .p(px(Metrics::SPACE_6))
                    .rounded(px(Metrics::RADIUS_DIALOG))
                    .bg(colors.sidebar_bg)
                    .border_1()
                    .border_color(colors.separator)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(Metrics::SPACE_4))
                    .child(empty_state(
                        LucideIcon::Send,
                        "No request selected",
                        "Create a request to edit cURL templates, manage variable profiles, and inspect local history.",
                        colors,
                    ))
                    .when_some(self.storage_init_error.clone(), |el, err| {
                        el.child(
                            div()
                                .w_full()
                                .p(px(Metrics::SPACE_3))
                                .rounded(px(Metrics::RADIUS_MD))
                                .bg(colors.danger_bg)
                                .border_1()
                                .border_color(colors.danger_border)
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .text_color(colors.danger)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                primary_action_button(
                                    "empty-new-request",
                                    IconName::Plus,
                                    "New request",
                                    "Create a new request (Ctrl+N)",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_new_request_in(None, window, cx);
                                })),
                            )
                            .child(
                                Button::new("empty-import-request")
                                    .secondary()
                                    .h(px(Metrics::PRIMARY_BTN_H))
                                    .px(px(14.0))
                                    .icon(LucideIcon::Download)
                                    .label("Import request")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_import_modal(None, None, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("empty-new-collection")
                                    .secondary()
                                    .h(px(Metrics::PRIMARY_BTN_H))
                                    .px(px(14.0))
                                    .icon(LucideIcon::FolderPlus)
                                    .label("New collection")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_create_collection(None, window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_muted)
                            .child("Tip: press Ctrl+P to search requests or Ctrl+Shift+P for all commands."),
                    ),
            )
    }

    fn render_editor_pane(
        &self,
        colors: &SurfaceColors,
        dm: &DensityMetrics,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(active) = self.store.active_request() else {
            return self.render_empty_workspace(colors, cx).into_any_element();
        };
        let is_template = self.view_mode == WorkspaceViewMode::Template;
        let validation = active.validate_resolved();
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
        let is_running = self.active_execution.is_some();
        let running_elapsed = self.active_execution.as_ref().map(|e| e.elapsed);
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
                    .h(px(dm.editor_header_h))
                    .flex_none()
                    .px(px(dm.pad_md))
                    .bg(colors.panel_header_bg)
                    .border_b_1()
                    .border_color(colors.separator)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(dm.gap_md))
                    .child(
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
                                segmented_tab_d(
                                    "mode-template",
                                    "Template",
                                    is_template,
                                    colors,
                                    dm,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.view_mode = WorkspaceViewMode::Template;
                                    this.template_editor
                                        .update(cx, |s, cx| s.focus(window, cx));
                                    cx.notify();
                                })),
                            )
                            .child(
                                segmented_tab_d(
                                    "mode-resolved",
                                    "Resolved",
                                    !is_template,
                                    colors,
                                    dm,
                                )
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
                            .gap(px(dm.gap_sm))
                            .when(is_template, |el| {
                                el.child(
                                    toolbar_button_d(
                                        "create-var-toolbar",
                                        LucideIcon::Braces,
                                        "Variable",
                                        "Create variable from selection (Ctrl+Shift+E)",
                                        dm,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_create_variable_from_selection(window, cx);
                                    })),
                                )
                                .child(
                                    toolbar_button_d(
                                        "format-curl-btn",
                                        LucideIcon::WandSparkles,
                                        "Format",
                                        "Format cURL command (Ctrl+Shift+F)",
                                        dm,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.format_active_template(window, cx);
                                    })),
                                )
                                .child(
                                    div()
                                        .w(px(1.0))
                                        .h(px(20.0))
                                        .bg(colors.separator)
                                        .mx(px(2.0)),
                                )
                                .child(
                                    icon_button_d("undo-btn", IconName::Undo2, "Undo (Ctrl+Z)", dm)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let handle = this.template_editor.focus_handle(cx);
                                            handle.focus(window, cx);
                                            window.dispatch_action(Box::new(Undo), cx);
                                        })),
                                )
                                .child(
                                    icon_button_d(
                                        "redo-btn",
                                        IconName::Redo2,
                                        "Redo (Ctrl+Shift+Z / Ctrl+Y)",
                                        dm,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let handle = this.template_editor.focus_handle(cx);
                                        handle.focus(window, cx);
                                        window.dispatch_action(Box::new(Redo), cx);
                                    })),
                                )
                            })
                            .child(
                                icon_button_d(
                                    "find-btn",
                                    IconName::Search,
                                    "Find in editor (Ctrl+F)",
                                    dm,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.focus_find_in_active_editor(window, cx);
                                })),
                            )
                            .child(
                                Button::new("copy-btn")
                                    .secondary()
                                    .h(px(dm.btn_h))
                                    .px(px(10.0))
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
                            )
                            .child(
                                div()
                                    .w(px(1.0))
                                    .h(px(22.0))
                                    .bg(colors.separator)
                                    .mx(px(4.0)),
                            )
                            .when_some(running_elapsed, |el, elapsed| {
                                el.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(Metrics::RADIUS_SM))
                                        .bg(colors.accent_soft)
                                        .text_size(px(dm.font_caption))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(colors.accent_text)
                                        .child(format_duration_display(elapsed)),
                                )
                            })
                            .child(if is_running {
                                Button::new("cancel-request")
                                    .danger()
                                    .h(px(dm.primary_btn_h))
                                    .px(px(14.0))
                                    .icon(LucideIcon::Square)
                                    .label("Cancel")
                                    .tooltip("Cancel active request")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_active_request(cx);
                                    }))
                            } else {
                                Button::new("send-request")
                                    .primary()
                                    .h(px(dm.primary_btn_h))
                                    .px(px(14.0))
                                    .icon(LucideIcon::Send)
                                    .label("Send")
                                    .tooltip("Send HTTP request via system curl (Ctrl+Enter)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_active_request(window, cx);
                                    }))
                            }),
                    ),
            )
            .when(is_template && active.template.trim().is_empty(), |el| {
                el.child(
                    div()
                        .id("empty-editor-helper")
                        .w_full()
                        .min_w_0()
                        .px(px(dm.pad_md))
                        .py(px(dm.pad_sm))
                        .bg(colors.panel_header_bg)
                        .border_b_1()
                        .border_color(colors.separator)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(dm.gap_md))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(dm.font_secondary))
                                .text_color(colors.text_secondary)
                                .child("Paste a cURL command below, or import a request using an external adapter."),
                        )
                        .child(
                            toolbar_button_d(
                                "empty-editor-import-btn",
                                LucideIcon::Download,
                                "Import request",
                                "Convert an external config into a cURL request using an adapter",
                                dm,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_modal(None, None, window, cx);
                            })),
                        ),
                )
            })
            .when(!is_template && !validation.issues.is_empty(), |el| {
                el.child(
                    div()
                        .id("resolved-issues-banner")
                        .px(px(Metrics::SPACE_3))
                        .py(px(Metrics::SPACE_2))
                        .bg(colors.danger_bg)
                        .border_b_1()
                        .border_color(colors.danger_border)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(validation.issues.iter().map(|issue| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(Metrics::SPACE_2))
                                .child(
                                    Icon::new(IconName::CircleAlert)
                                        .size(px(Metrics::ICON_SM))
                                        .text_color(colors.danger),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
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
                            .px(px(Metrics::SPACE_3))
                            .py(px(6.0))
                            .bg(colors.warning_bg)
                            .border_b_1()
                            .border_color(colors.warning_border)
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                Icon::new(LucideIcon::Lock)
                                    .size(px(Metrics::ICON_SM))
                                    .text_color(colors.warning),
                            )
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_SECONDARY))
                                    .text_color(colors.warning)
                                    .child(
                                        "Contains real secret values — avoid sharing the copied command.",
                                    ),
                            ),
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
            .into_any_element()
    }

    fn render_status_bar(
        &self,
        colors: &SurfaceColors,
        dm: &DensityMetrics,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_request = self.store.active_request().is_some();
        let mode_label = match self.view_mode {
            WorkspaceViewMode::Template => "Template",
            WorkspaceViewMode::Resolved => "Resolved",
        };
        let active_vars = self
            .store
            .active_request()
            .map_or(0, |r| r.active_variables().len());
        let cursor = match self.view_mode {
            WorkspaceViewMode::Template => self.template_editor.read(cx).cursor_position(),
            WorkspaceViewMode::Resolved => self.resolved_editor.read(cx).cursor_position(),
        };
        let (save_label, save_color, is_error): (SharedString, _, bool) = match &self.save_state {
            SaveState::Saved => ("All changes saved".into(), colors.text_secondary, false),
            SaveState::SavedSessionSecrets => (
                "Saved (secrets in memory only)".into(),
                colors.warning,
                false,
            ),
            SaveState::Dirty => ("Saving…".into(), colors.text_secondary, false),
            SaveState::Saving => ("Saving…".into(), colors.accent_text, false),
            SaveState::Error { count, .. } if *count > 1 => {
                (format!("Save failed ({count})").into(), colors.danger, true)
            }
            SaveState::Error { .. } => ("Save failed".into(), colors.danger, true),
        };

        div()
            .h(px(dm.status_bar_h))
            .flex_none()
            .w_full()
            .px(px(dm.pad_md))
            .bg(colors.sidebar_bg)
            .border_t_1()
            .border_color(colors.separator)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(dm.font_caption))
            .text_color(colors.text_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(Metrics::SPACE_3))
                    .when(has_request, |el| {
                        el.child(mode_label)
                            .child(format!("Variables: {active_vars}"))
                            .child(format!(
                                "Ln {}, Col {}",
                                cursor.line + 1,
                                cursor.character + 1
                            ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().text_color(save_color).child(save_label))
                            .when(is_error, |el| {
                                el.child(
                                    Button::new("retry-save-btn")
                                        .ghost()
                                        .h(px(22.0))
                                        .px(px(8.0))
                                        .icon(LucideIcon::RotateCw)
                                        .label("Retry")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_now(cx);
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_color(if self.status_notice.is_some() {
                        colors.accent_text
                    } else {
                        colors.text_muted
                    })
                    .child(self.status_notice.clone().unwrap_or_else(|| {
                        "Ctrl+P Search  ·  Ctrl+Shift+P Commands  ·  F6 Switch pane".to_string()
                    })),
            )
    }

    fn render_modal(
        &self,
        colors: &SurfaceColors,
        window: &Window,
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
                    .and_then(|r| r.definition(&current_name))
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
                let vw = f32::from(window.viewport_size().width);

                modal_shell(
                    "create-var-dialog",
                    &self.modal_focus_handle,
                    DialogSize::Small.width_for(vw),
                    if has_selection {
                        "Create variable"
                    } else {
                        "Define variable"
                    },
                    Some(LucideIcon::Braces),
                    colors.accent_text,
                    colors,
                    cx.listener(|this, _, window, cx| {
                        this.close_modal(window, cx);
                    }),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(Metrics::SPACE_3))
                        .when(has_selection, |el| {
                            el.child(
                                div()
                                    .px(px(Metrics::SPACE_3))
                                    .py(px(Metrics::SPACE_2))
                                    .rounded(px(Metrics::RADIUS_MD))
                                    .bg(colors.input_bg)
                                    .border_1()
                                    .border_color(colors.separator)
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(Metrics::FONT_CAPTION))
                                            .text_color(colors.text_muted)
                                            .child("Selected value"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(Metrics::FONT_SECONDARY))
                                            .text_color(colors.text_primary)
                                            .child(preview),
                                    ),
                            )
                        })
                        .child(Input::new(name_input))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(VariableType::ALL.into_iter().enumerate().map(|(idx, vt)| {
                                    let active = vt == selected_var_type;
                                    Button::new(("type-pill", idx))
                                        .h(px(Metrics::CONTROL_H))
                                        .when(active, |b| b.primary())
                                        .when(!active, |b| b.secondary())
                                        .icon(icon_for_type(vt))
                                        .label(vt.label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(ActiveModal::CreateVariable {
                                                var_type, ..
                                            }) = &mut this.modal
                                            {
                                                *var_type = vt;
                                                cx.notify();
                                            }
                                        }))
                                })),
                        )
                        .when_some(existing_type, |el, existing| {
                            el.child(
                                div()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(colors.warning)
                                    .child(format!(
                                        "Variable '{current_name}' already exists ({existing}). Reuse it instead."
                                    )),
                            )
                        })
                        .when_some(error.clone(), |el, msg| {
                            el.child(
                                div()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(colors.danger)
                                    .child(msg),
                            )
                        }),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Button::new("create-var-cancel")
                                .ghost()
                                .h(px(Metrics::PRIMARY_BTN_H))
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .when(can_reuse, |el| {
                            el.child(
                                Button::new("create-var-reuse")
                                    .secondary()
                                    .h(px(Metrics::PRIMARY_BTN_H))
                                    .label(format!("Use existing '{current_name}'"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_reuse_existing(window, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new("create-var-submit")
                                .primary()
                                .h(px(Metrics::PRIMARY_BTN_H))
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
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                format!("Rename variable '{{{{{old_name}}}}}'"),
                Some(
                    "Updates every matching occurrence in the template and keeps values in all profiles.",
                ),
                name_input,
                error.clone(),
                "Rename",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_rename_variable(window, cx)),
            ),
            ActiveModal::RenameRequest {
                name_input, error, ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                "Rename request".into(),
                None,
                name_input,
                error.clone(),
                "Save",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_rename_request(window, cx)),
            ),
            ActiveModal::CreateCollection {
                parent_id,
                name_input,
                error,
                ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                if parent_id.is_some() {
                    "New subfolder".into()
                } else {
                    "New collection".into()
                },
                None,
                name_input,
                error.clone(),
                "Create",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_create_collection(window, cx)),
            ),
            ActiveModal::RenameCollection {
                name_input, error, ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                "Rename collection".into(),
                None,
                name_input,
                error.clone(),
                "Save",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_rename_collection(window, cx)),
            ),
            ActiveModal::CreateProfile {
                name_input, error, ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                "New profile".into(),
                Some("Creates an empty profile sharing this request's template and variables."),
                name_input,
                error.clone(),
                "Create",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_create_profile(window, cx)),
            ),
            ActiveModal::DuplicateProfile {
                name_input, error, ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                "Duplicate profile".into(),
                Some(
                    "Copies all variable values (including secrets under independent keyring entries).",
                ),
                name_input,
                error.clone(),
                "Duplicate",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_duplicate_profile(window, cx)),
            ),
            ActiveModal::RenameProfile {
                name_input, error, ..
            } => render_name_modal(
                colors,
                &self.modal_focus_handle,
                "Rename profile".into(),
                None,
                name_input,
                error.clone(),
                "Save",
                cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                cx.listener(|this, _, window, cx| this.submit_rename_profile(window, cx)),
            ),
            ActiveModal::ConfirmDeleteCollection {
                collection_id,
                name,
                subfolder_count,
                request_count,
                history_count,
            } => {
                let cid = collection_id.clone();
                let history_note = if history_count.total > 0 {
                    if history_count.pinned > 0 {
                        format!(
                            " {} history run(s) (including {} pinned) will also be deleted.",
                            history_count.total, history_count.pinned
                        )
                    } else {
                        format!(" {} history run(s) will also be deleted.", history_count.total)
                    }
                } else {
                    String::new()
                };
                modal_shell(
                    "confirm-delete-collection-dialog",
                    &self.modal_focus_handle,
                    440.0,
                    format!("Delete collection '{name}'?"),
                    Some(LucideIcon::Trash),
                    colors.danger,
                    colors,
                    cx.listener(|this, _, window, cx| {
                        this.close_modal(window, cx);
                    }),
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_secondary)
                        .child(format!(
                            "This will permanently delete {subfolder_count} subfolder(s) and {request_count} request(s) inside it, along with their profiles and stored secrets.{history_note}"
                        )),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Button::new("del-col-cancel")
                                .secondary()
                                .h(px(Metrics::PRIMARY_BTN_H))
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("del-col-confirm")
                                .danger()
                                .h(px(Metrics::PRIMARY_BTN_H))
                                .label("Delete collection")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.execute_delete_collection(cid.clone(), window, cx);
                                })),
                        ),
                )
            }
            ActiveModal::ConfirmDeleteRequest {
                request_id,
                name,
                history_count,
            } => super::app_history::render_confirm_delete_request_modal(
                colors,
                &self.modal_focus_handle,
                request_id.clone(),
                name,
                *history_count,
                cx,
            ),
            ActiveModal::ConfirmClearHistory {
                scope,
                include_pinned,
            } => {
                let title = match scope {
                    super::app_history::ClearHistoryScope::Request { name, .. } => {
                        format!("Clear history for '{name}'?")
                    }
                    super::app_history::ClearHistoryScope::All => {
                        "Clear all execution history?".to_string()
                    }
                };
                super::app_history::render_confirm_clear_history_modal(
                    colors,
                    &self.modal_focus_handle,
                    title,
                    *include_pinned,
                    cx,
                )
            }
            ActiveModal::ConfirmRestoreSecrets { detail } => {
                super::app_history::render_confirm_restore_secrets_modal(
                    colors,
                    &self.modal_focus_handle,
                    (**detail).clone(),
                    cx,
                )
            }
            ActiveModal::ConfirmRestoreNewRequest { detail, reason } => {
                super::app_history::render_confirm_restore_new_request_modal(
                    colors,
                    &self.modal_focus_handle,
                    (**detail).clone(),
                    reason.clone(),
                    cx,
                )
            }
            ActiveModal::HistorySettings {
                tab,
                enabled,
                save_bodies,
                max_age_input,
                max_runs_input,
                max_mib_input,
                stats,
                error,
                saving,
            } => {
                let ws = self.store.workspace_state();
                let vp = window.viewport_size();
                render_settings_modal(
                    colors,
                    &self.modal_focus_handle,
                    f32::from(vp.width),
                    f32::from(vp.height),
                    *tab,
                    &ws.appearance,
                    self.system_is_dark,
                    ws.response_layout,
                    ws.left_panel_open,
                    ws.right_panel_open,
                    *enabled,
                    *save_bodies,
                    max_age_input,
                    max_runs_input,
                    max_mib_input,
                    *stats,
                    error.clone(),
                    *saving,
                    cx,
                )
            }
            ActiveModal::ConfirmUnsavedClose {
                reason,
                in_memory_secrets,
            } => modal_shell(
                "confirm-unsaved-close-dialog",
                &self.modal_focus_handle,
                470.0,
                "Unsaved changes",
                Some(LucideIcon::ShieldAlert),
                colors.warning,
                colors,
                cx.listener(|this, _, window, cx| {
                    this.cancel_close(window, cx);
                }),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(Metrics::SPACE_2))
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_SECONDARY))
                            .text_color(colors.text_secondary)
                            .child(reason.clone()),
                    )
                    .when(*in_memory_secrets, |el| {
                        el.child(
                            div()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.warning)
                                .child("Some Secret values exist only in memory and will not be saved across restarts."),
                        )
                    }),
                div()
                    .flex()
                    .items_center()
                    .gap(px(Metrics::SPACE_2))
                    .child(
                        Button::new("close-cancel")
                            .ghost()
                            .h(px(Metrics::PRIMARY_BTN_H))
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_close(window, cx);
                            })),
                    )
                    .child(
                        Button::new("close-retry")
                            .primary()
                            .h(px(Metrics::PRIMARY_BTN_H))
                            .icon(LucideIcon::RotateCw)
                            .label("Retry save")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.retry_close_save(window, cx);
                            })),
                    )
                    .child(
                        Button::new("close-quit-discard")
                            .danger()
                            .h(px(Metrics::PRIMARY_BTN_H))
                            .label("Quit without saving")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_quit_without_saving(cx);
                            })),
                    ),
            ),
            ActiveModal::Adapters(state) => super::adapters_view::render_adapters_modal(
                state,
                &self.modal_focus_handle,
                f32::from(window.viewport_size().width),
                colors,
                cx,
            ),
            ActiveModal::InstallAdapter(state) => {
                super::adapters_view::render_install_adapter_modal(
                    state,
                    &self.modal_focus_handle,
                    f32::from(window.viewport_size().width),
                    colors,
                    cx,
                )
            }
            ActiveModal::ConfirmRemoveAdapter { id, name } => {
                super::adapters_view::render_confirm_remove_adapter_modal(
                    id,
                    name,
                    &self.modal_focus_handle,
                    colors,
                    cx,
                )
            }
            ActiveModal::ImportRequest(state) => super::import_modal::render_import_modal(
                state,
                &self.modal_focus_handle,
                self.store.collections(),
                self.store.requests_meta(),
                f32::from(window.viewport_size().width),
                colors,
                cx,
            ),
        };

        let is_large_workspace = matches!(
            self.modal,
            Some(ActiveModal::ImportRequest(_) | ActiveModal::HistorySettings { .. })
        );

        Some(
            div()
                .id("modal-backdrop")
                .absolute()
                .inset_0()
                .bg(colors.backdrop)
                .flex()
                .justify_center()
                .when(is_large_workspace, |el| {
                    el.items_center().p(px(Metrics::SPACE_3))
                })
                .when(!is_large_workspace, |el| {
                    el.items_start()
                        .px(px(Metrics::SPACE_4))
                        .pt(px(64.0))
                        .pb(px(Metrics::SPACE_4))
                })
                .on_key_down(
                    cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                cx.stop_propagation();
                                if matches!(
                                    this.modal,
                                    Some(ActiveModal::ConfirmUnsavedClose { .. })
                                ) {
                                    this.cancel_close(window, cx);
                                } else {
                                    this.close_modal(window, cx);
                                }
                            }
                            "enter" => this.handle_modal_enter(window, cx),
                            _ => {}
                        }
                    }),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// Обрабатывает нажатие `Enter` внутри открытого модального окна.
    /// Опасные подтверждения (`Delete` / `Clear history`) намеренно НЕ выполняются по `Enter`.
    pub(super) fn handle_modal_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.modal {
            Some(ActiveModal::CreateVariable { .. }) => self.submit_create_variable(window, cx),
            Some(ActiveModal::RenameVariable { .. }) => self.submit_rename_variable(window, cx),
            Some(ActiveModal::RenameRequest { .. }) => self.submit_rename_request(window, cx),
            Some(ActiveModal::CreateCollection { .. }) => self.submit_create_collection(window, cx),
            Some(ActiveModal::RenameCollection { .. }) => self.submit_rename_collection(window, cx),
            Some(ActiveModal::CreateProfile { .. }) => self.submit_create_profile(window, cx),
            Some(ActiveModal::DuplicateProfile { .. }) => self.submit_duplicate_profile(window, cx),
            Some(ActiveModal::RenameProfile { .. }) => self.submit_rename_profile(window, cx),
            Some(ActiveModal::ConfirmUnsavedClose { .. }) => self.retry_close_save(window, cx),
            Some(ActiveModal::ConfirmRestoreSecrets { detail }) => {
                let d = (**detail).clone();
                self.apply_restore_to_active_profile(&d, false, window, cx);
            }
            Some(ActiveModal::ConfirmRestoreNewRequest { detail, .. }) => {
                let d = (**detail).clone();
                self.execute_restore_as_new_request(d, window, cx);
            }
            Some(ActiveModal::HistorySettings { tab, .. })
                if *tab == SettingsTab::HistoryStorage =>
            {
                self.submit_history_settings(window, cx);
            }
            Some(ActiveModal::InstallAdapter(state)) => {
                if state.preview.is_none() {
                    self.inspect_install_adapter_input(cx);
                }
            }
            Some(
                ActiveModal::ConfirmDeleteCollection { .. }
                | ActiveModal::ConfirmDeleteRequest { .. }
                | ActiveModal::ConfirmClearHistory { .. }
                | ActiveModal::ConfirmRemoveAdapter { .. }
                | ActiveModal::Adapters(_)
                | ActiveModal::ImportRequest(_)
                | ActiveModal::HistorySettings { .. },
            )
            | None => {}
        }
    }

    fn render_overlay(
        &self,
        colors: &SurfaceColors,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        let overlay = self.overlay.as_ref()?;
        let body = match overlay {
            ActiveOverlay::QuickSearch {
                input,
                selected_idx,
                ..
            } => {
                let items = self.current_quick_search_items(cx);
                let safe_idx = if items.is_empty() {
                    0
                } else {
                    (*selected_idx).min(items.len() - 1)
                };
                render_quick_search_overlay(
                    colors,
                    &self.overlay_focus_handle,
                    input,
                    &items,
                    safe_idx,
                    cx,
                )
            }
            ActiveOverlay::CommandPalette {
                input,
                selected_idx,
                ..
            } => {
                let items = self.current_command_candidates(cx);
                let safe_idx = if items.is_empty() {
                    0
                } else {
                    (*selected_idx).min(items.len() - 1)
                };
                render_command_palette_overlay(
                    colors,
                    &self.overlay_focus_handle,
                    input,
                    &items,
                    safe_idx,
                    cx,
                )
            }
        };

        Some(
            div()
                .id("overlay-backdrop")
                .absolute()
                .inset_0()
                .bg(colors.backdrop)
                .flex()
                .items_start()
                .justify_center()
                .pt(px(64.0))
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .on_key_down(
                    cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "escape" => {
                                cx.stop_propagation();
                                this.close_overlay(window, cx);
                            }
                            "down" => {
                                cx.stop_propagation();
                                this.move_overlay_selection(1, cx);
                            }
                            "up" => {
                                cx.stop_propagation();
                                this.move_overlay_selection(-1, cx);
                            }
                            "enter" => {
                                cx.stop_propagation();
                                this.confirm_overlay_selection(window, cx);
                            }
                            _ => {}
                        }
                    }),
                )
                .child(
                    div()
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(body),
                )
                .into_any_element(),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_name_modal(
    colors: &SurfaceColors,
    focus_handle: &FocusHandle,
    title: String,
    subtitle: Option<&'static str>,
    name_input: &Entity<InputState>,
    error: Option<String>,
    submit_label: &'static str,
    on_cancel: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    on_submit: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> gpui_kit::AnyElement {
    let on_close = on_cancel;
    modal_shell(
        "name-dialog",
        focus_handle,
        420.0,
        title,
        Some(LucideIcon::Pencil),
        colors.accent_text,
        colors,
        move |ev, window, cx| on_close(ev, window, cx),
        div()
            .flex()
            .flex_col()
            .gap(px(Metrics::SPACE_2))
            .when_some(subtitle, |el, sub| {
                el.child(
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_muted)
                        .child(sub),
                )
            })
            .child(Input::new(name_input))
            .when_some(error, |el, msg| {
                el.child(
                    div()
                        .text_size(px(Metrics::FONT_CAPTION))
                        .text_color(colors.danger)
                        .child(msg),
                )
            }),
        div().flex().items_center().gap(px(Metrics::SPACE_2)).child(
            Button::new("modal-name-submit")
                .primary()
                .h(px(Metrics::PRIMARY_BTN_H))
                .label(submit_label)
                .on_click(on_submit),
        ),
    )
}

impl Focusable for CurlForgeApp {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CurlForgeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_active_response_editors(window, cx);
        let ws = self.store.workspace_state().clone();
        let active_theme = resolve_active_theme(&ws.appearance, self.system_is_dark);
        let colors = active_theme.colors;
        let dm = DensityMetrics::for_density(ws.appearance.density);
        let editor_font_size = ws.appearance.editor_font_size;
        let top_bar = self.render_top_bar(&colors, &dm, cx);

        let sidebar_rows = self.store.visible_tree_rows(&self.search_query);
        let storage_label: SharedString = if self.storage.is_some() {
            "SQLite · Local".into()
        } else {
            "Storage unavailable".into()
        };
        let sidebar = render_sidebar(
            SidebarRenderInput {
                colors: &colors,
                density: &dm,
                rows: sidebar_rows,
                collections: self.store.collections().to_vec(),
                active_request_id: self.store.active_request_id().cloned(),
                search_input: &self.search_input,
                scroll_handle: &self.tree_scroll_handle,
                drag_snapshot: self.tree_drag.snapshot(),
                request_count: self.store.requests_meta().len(),
                adapter_count: self.installed_adapter_count,
                storage_label,
            },
            cx,
        );

        let variables_panel = render_variables_panel(
            VariablesPanelInput {
                colors: &colors,
                density: &dm,
                active_request: self.store.active_request(),
                var_inputs: &self.var_inputs,
                secret_status: &self.secret_status,
            },
            cx,
        );

        let editor_section = self.render_editor_pane(&colors, &dm, cx);
        let response_section = if let Some(active_id) = self.store.active_request_id().cloned() {
            if self.history_ui.pane_mode == ResponsePaneMode::History {
                render_history_panel(&colors, &dm, editor_font_size, &self.history_ui, cx)
                    .into_any_element()
            } else {
                let is_running_this = self
                    .active_execution
                    .as_ref()
                    .is_some_and(|e| e.request_id == active_id);
                let running_elapsed = self
                    .active_execution
                    .as_ref()
                    .filter(|e| e.request_id == active_id)
                    .map(|e| e.elapsed);
                let history_count =
                    if self.history_ui.loaded_for_request.as_ref() == Some(&active_id) {
                        self.history_ui.runs.len()
                    } else {
                        0
                    };
                render_response_panel(
                    ResponseRenderInput {
                        colors: &colors,
                        density: &dm,
                        active_request_id: active_id.clone(),
                        is_running_this_request: is_running_this,
                        running_elapsed,
                        slot: self.response_slots.get(&active_id),
                        ui: &self.response_ui,
                        history_count,
                    },
                    cx,
                )
                .into_any_element()
            }
        } else {
            div().size_full().bg(colors.app_bg).into_any_element()
        };

        let mut main_split = h_resizable("main-layout-split").with_state(&self.main_split_state);
        if ws.left_panel_open {
            main_split = main_split.child(
                resizable_panel()
                    .size(px(ws.left_panel_width.clamp(180.0, 460.0)))
                    .size_range(px(180.0)..px(460.0))
                    .child(sidebar),
            );
        }

        match ws.response_layout {
            ResponseLayoutMode::Bottom => {
                let workspace = if self.store.active_request().is_some() {
                    v_resizable("workspace-split-vertical")
                        .with_state(&self.v_split_state)
                        .child(
                            resizable_panel()
                                .size(px(ws.editor_split_size.clamp(180.0, 1200.0)))
                                .size_range(px(180.0)..px(1200.0))
                                .child(editor_section),
                        )
                        .child(
                            resizable_panel()
                                .size(px(260.0))
                                .size_range(px(140.0)..px(800.0))
                                .child(response_section),
                        )
                        .into_any_element()
                } else {
                    editor_section.into_any_element()
                };
                main_split = main_split.child(
                    resizable_panel()
                        .size(px(740.0))
                        .size_range(px(360.0)..px(2400.0))
                        .child(workspace),
                );
                if ws.right_panel_open {
                    main_split = main_split.child(
                        resizable_panel()
                            .size(px(ws.right_panel_width.clamp(240.0, 520.0)))
                            .size_range(px(240.0)..px(520.0))
                            .child(variables_panel),
                    );
                }
            }
            ResponseLayoutMode::Right => {
                // Горизонтальная компоновка: редактор и переменные слева, ответ справа.
                let left_work = if ws.right_panel_open {
                    v_resizable("workspace-left-editor-vars")
                        .child(
                            resizable_panel()
                                .size(px(380.0))
                                .size_range(px(180.0)..px(1200.0))
                                .child(editor_section),
                        )
                        .child(
                            resizable_panel()
                                .size(px(240.0))
                                .size_range(px(140.0)..px(700.0))
                                .child(variables_panel),
                        )
                        .into_any_element()
                } else {
                    editor_section.into_any_element()
                };
                let workspace = if self.store.active_request().is_some() {
                    h_resizable("workspace-split-horizontal")
                        .with_state(&self.h_split_state)
                        .child(
                            resizable_panel()
                                .size(px(ws.h_split_size.clamp(280.0, 1400.0)))
                                .size_range(px(280.0)..px(1400.0))
                                .child(left_work),
                        )
                        .child(
                            resizable_panel()
                                .size(px(420.0))
                                .size_range(px(240.0)..px(1400.0))
                                .child(response_section),
                        )
                        .into_any_element()
                } else {
                    left_work
                };
                main_split = main_split.child(
                    resizable_panel()
                        .size(px(960.0))
                        .size_range(px(420.0)..px(2600.0))
                        .child(workspace),
                );
            }
        }

        let modal = self.render_modal(&colors, window, cx);
        let overlay = self.render_overlay(&colors, cx);
        let toast = self.toast.as_ref().map(|notice| {
            toast_banner(
                notice.kind,
                &notice.message,
                &colors,
                cx.listener(|this, _, _, cx| {
                    this.dismiss_toast(cx);
                }),
            )
        });
        let status_bar = self.render_status_bar(&colors, &dm, cx);

        div()
            .id("curlforge-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .bg(colors.app_bg)
            .text_color(colors.text_primary)
            .flex()
            .flex_col()
            .capture_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key.as_str() == "escape"
                        && (cx.has_active_drag() || this.tree_drag.is_active())
                        && this.cancel_tree_drag(window, cx)
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key.as_str() == "escape" && this.handle_escape(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &CreateVariableAction, window, cx| {
                if !this.has_blocking_layer() {
                    this.open_create_variable_from_selection(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyCurrent, _, cx| {
                if !this.has_blocking_layer() {
                    this.copy_current_view(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyTemplateAction, _, cx| {
                this.copy_template_only(cx);
            }))
            .on_action(cx.listener(|this, _: &CopyResolvedAction, _, cx| {
                this.copy_resolved_only(cx);
            }))
            .on_action(cx.listener(|this, _: &NewRequestAction, window, cx| {
                if !this.has_blocking_layer() {
                    this.create_new_request_in(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewCollectionAction, window, cx| {
                if !this.has_blocking_layer() {
                    this.open_create_collection(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SaveNowAction, _, cx| {
                this.save_now(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLeftPanel, _, cx| {
                this.toggle_left_panel(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleRightPanel, _, cx| {
                this.toggle_right_panel(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLayoutAction, _, cx| {
                this.toggle_response_layout(cx);
            }))
            .on_action(cx.listener(|this, _: &ApplyFind, window, cx| {
                if !this.has_blocking_layer() {
                    this.focus_find_in_active_editor(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SendRequestAction, window, cx| {
                // Ctrl+Enter не отправляет запрос внутри диалога или оверлея.
                if !this.has_blocking_layer() {
                    this.send_active_request(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelRequestAction, _, cx| {
                this.cancel_active_request(cx);
            }))
            .on_action(cx.listener(|this, _: &FormatCurlAction, window, cx| {
                if !this.has_blocking_layer() {
                    this.format_active_template(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenQuickSearch, window, cx| {
                this.open_quick_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.open_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsAction, window, cx| {
                if this.overlay.is_some() {
                    this.overlay = None;
                }
                this.open_settings_modal(SettingsTab::HistoryStorage, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowShortcutsAction, window, cx| {
                if this.overlay.is_some() {
                    this.overlay = None;
                }
                this.open_settings_modal(SettingsTab::Shortcuts, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowResponseAction, window, cx| {
                this.set_response_pane_mode(ResponsePaneMode::Response, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowHistoryAction, window, cx| {
                this.set_response_pane_mode(ResponsePaneMode::History, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RenameSelectedAction, window, cx| {
                if !this.has_blocking_layer() {
                    this.rename_active_request(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CyclePaneFocusAction, window, cx| {
                this.cycle_pane_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenContextMenuAction, window, cx| {
                // Shift+F10 открывает палитру контекстных действий для клавиатурного пользователя.
                if !this.has_blocking_layer() {
                    this.open_command_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ImportRequestAction, window, cx| {
                if this.overlay.is_some() {
                    this.overlay = None;
                }
                this.open_import_modal(None, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ManageAdaptersAction, window, cx| {
                if this.overlay.is_some() {
                    this.overlay = None;
                }
                this.open_adapters_modal(window, cx);
            }))
            .child(top_bar)
            .child(div().flex_1().min_h_0().w_full().child(main_split))
            .child(status_bar)
            .when_some(toast, |el, toast_el| {
                el.child(
                    div()
                        .absolute()
                        .right(px(Metrics::SPACE_4))
                        .bottom(px(Metrics::STATUS_BAR_H + Metrics::SPACE_3))
                        .child(toast_el),
                )
            })
            .when_some(overlay, |el, overlay_el| el.child(overlay_el))
            .when_some(modal, |el, modal_el| el.child(modal_el))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    const DEMO_CURL: &str = "\
curl -G 'https://api.example.com/stats' \\
  -H 'Authorization: Bearer abc123xyz' \\
  --data-urlencode 'feed=12345' \\
  --data-urlencode 'date_from=2026-12-25'";

    fn seed_demo_request(
        this: &mut CurlForgeApp,
        window: &mut Window,
        cx: &mut Context<CurlForgeApp>,
    ) {
        this.create_new_request_in(None, window, cx);
        this.template_editor.update(cx, |editor, cx| {
            editor.replace_all(DEMO_CURL, window, cx);
        });
        if let Some(req) = this.store.active_request_mut() {
            req.sync_template(DEMO_CURL.to_string());
        }
    }

    #[gpui_kit::test]
    fn create_rename_and_undo_redo_stay_synced_in_real_editor(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            seed_demo_request(this, window, cx);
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
                name_input.update(cx, |input, cx| input.set_value("item_id", window, cx));
            }
            this.submit_create_variable(window, cx);

            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{item_id}}")
            );

            this.open_rename_variable("item_id".to_string(), window, cx);
            if let Some(ActiveModal::RenameVariable { name_input, .. }) = &mut this.modal {
                name_input.update(cx, |input, cx| input.set_value("source_id", window, cx));
            }
            this.submit_rename_variable(window, cx);
            this.var_inputs["source_id"].update(cx, |input, cx| {
                input.set_value("99999", window, cx);
            });
            if let Some(req) = this.store.active_request_mut() {
                let _ = req.set_variable_value("source_id", "99999");
            }
        });

        cx.run_until_parked();
        cx.dispatch_action(Undo);
        cx.run_until_parked();
        app.read_with(cx, |this, cx| {
            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("{{item_id}}")
            );
            let active = this.store.active_request().unwrap().active_variables();
            assert_eq!(active[0].0.name, "item_id");
            assert_eq!(active[0].1.as_str(), "99999");
        });

        cx.dispatch_action(Undo);
        cx.run_until_parked();
        app.read_with(cx, |this, cx| {
            assert!(this.template_editor.read(cx).value().contains("12345"));
            assert!(
                this.store
                    .active_request()
                    .unwrap()
                    .active_variables()
                    .is_empty()
            );
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .unused_variables()
                    .len(),
                1
            );
        });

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
            let active = this.store.active_request().unwrap().active_variables();
            assert_eq!(active[0].0.name, "source_id");
            assert_eq!(active[0].1.as_str(), "99999");
        });
    }

    #[gpui_kit::test]
    fn resolved_copy_respects_validation_and_marks_secrets(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            seed_demo_request(this, window, cx);
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(
                    "curl 'https://api.example.com' -d 'x={{missing}}'",
                    window,
                    cx,
                );
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://api.example.com' -d 'x={{missing}}'".into());

            cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into()));
            this.view_mode = WorkspaceViewMode::Template;
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some("curl 'https://api.example.com' -d 'x={{missing}}'".to_string())
            );

            cx.write_to_clipboard(ClipboardItem::new_string("keep_me".into()));
            this.view_mode = WorkspaceViewMode::Resolved;
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some("keep_me".to_string())
            );

            this.store
                .active_request_mut()
                .unwrap()
                .define_variable("missing", VariableType::Secret, "real_secret_42")
                .unwrap();
            this.copy_current_view(cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()),
                Some(
                    "curl -q \\\n  --globoff \\\n  --proto '=http,https' \\\n  --proto-redir '=http,https' \\\n  --url 'https://api.example.com' \\\n  -d 'x=real_secret_42' \\\n  --connect-timeout '10' \\\n  -m '60'"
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
    fn format_command_supports_undo_and_preserves_invalid_template(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);
        let one_line =
            "curl -s -G 'https://api.example.com/stats' -H 'X-A: 1' --data-urlencode 'feed=42'";

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(one_line, window, cx);
                editor.focus(window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(one_line.to_string());
            this.format_active_template(window, cx);
            assert!(
                this.template_editor
                    .read(cx)
                    .value()
                    .contains("\\\n  -H 'X-A: 1'")
            );
        });

        cx.run_until_parked();
        cx.dispatch_action(Undo);
        cx.run_until_parked();

        app.update_in(cx, |this, window, cx| {
            assert_eq!(this.template_editor.read(cx).value().as_ref(), one_line);
            let broken = "curl 'https://api.example.com";
            this.template_editor.update(cx, |editor, cx| {
                editor.replace_all(broken, window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(broken.to_string());
            this.format_active_template(window, cx);
            assert_eq!(this.template_editor.read(cx).value().as_ref(), broken);
        });
    }

    #[gpui_kit::test]
    fn response_tabs_tree_toggle_and_error_preserves_previous_response(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req_id = this.store.active_request_id().unwrap().clone();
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
            this.finish_execution(req_id.clone(), Ok(resp), window, cx);
            this.set_response_view_mode(ResponseViewMode::Tree, window, cx);
            let slot = this.response_slots.get_mut(&req_id).unwrap();
            slot.tree = build_tree_state(slot.response.as_ref().unwrap());
            let initial_rows = match &slot.tree {
                TreeState::Ready(t) => t.visible_rows().len(),
                _ => panic!("expected ready tree"),
            };
            let user_node_id = match &slot.tree {
                TreeState::Ready(t) => t.visible_rows()[1].node_id,
                _ => panic!("expected ready tree"),
            };
            this.toggle_response_tree_node(req_id.clone(), user_node_id, cx);
            let expanded_rows = match &this.response_slots[&req_id].tree {
                TreeState::Ready(t) => t.visible_rows().len(),
                _ => panic!("expected ready tree"),
            };
            assert!(expanded_rows > initial_rows);

            this.finish_execution(
                req_id.clone(),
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
            assert!(slot_after.last_error.is_some());
        });
    }

    #[gpui_kit::test]
    fn persists_requests_profiles_layout_and_empty_first_launch(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tmp =
            std::env::temp_dir().join(format!("curlforge_ui_persist_{}", uuid::Uuid::new_v4()));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());

        // Первый запуск: пустое рабочее пространство без демо-запросов.
        let s1 = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (app1, cx1) = cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(s1, w, c));
        app1.update_in(cx1, |this, window, cx| {
            assert!(this.store.active_request().is_none());
            assert!(this.store.requests_meta().is_empty());

            this.create_new_request_in(None, window, cx);
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all(DEMO_CURL, window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(DEMO_CURL.to_string());
            this.store
                .active_request_mut()
                .unwrap()
                .define_variable("token", VariableType::Secret, "tok_default")
                .unwrap();
            let pid2 = this
                .store
                .active_request_mut()
                .unwrap()
                .create_profile("Staging")
                .unwrap();
            this.select_profile(pid2, window, cx);
            this.toggle_response_layout(cx);
            this.best_effort_flush_on_quit(cx);
        });
        cx1.run_until_parked();
        drop(app1);

        // Повторное открытие БД: запрос, профили и компоновка восстановлены.
        let s2 = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (app2, cx2) = cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(s2, w, c));
        app2.read_with(cx2, |this, _| {
            assert_eq!(this.store.requests_meta().len(), 1);
            let active = this.store.active_request().unwrap();
            assert_eq!(active.profiles().len(), 2);
            assert_eq!(active.active_profile().name, "Staging");
            assert_eq!(
                this.store.workspace_state().response_layout,
                ResponseLayoutMode::Right
            );
        });

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn retry_saves_failed_request_a_even_after_switching_to_request_b(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tmp =
            std::env::temp_dir().join(format!("curlforge_stage31_retry_{}", uuid::Uuid::new_v4()));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (app, cx) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        let (id_a, id_b) = app.update_in(cx, |this, window, cx| {
            // Create Request A and Request B.
            this.create_new_request_in(None, window, cx);
            let id_a = this.store.active_request_id().unwrap().clone();
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all("curl 'https://a.example.com/v1'", window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://a.example.com/v1'".into());
            let _ = this.record_active_dirty();
            this.handle_save_result(&id_a, 1, Err(StorageError::Io("disk full".into())), cx);
            assert!(matches!(this.save_state, SaveState::Error { count: 1, .. }));

            // Switch to Request B and edit/save B cleanly.
            this.create_new_request_in(None, window, cx);
            let id_b = this.store.active_request_id().unwrap().clone();
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all("curl 'https://b.example.com/v1'", window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://b.example.com/v1'".into());
            let rev_b = {
                let id = this.record_active_dirty().unwrap();
                this.pending_saves[&id].revision
            };
            this.handle_save_result(
                &id_b,
                rev_b,
                Ok(crate::model::SecretSyncOutcome::default()),
                cx,
            );
            // Status MUST stay SaveState::Error because Request A is still unsaved!
            assert!(matches!(this.save_state, SaveState::Error { count: 1, .. }));
            assert!(this.pending_saves.contains_key(&id_a));

            // Switching back to A must restore A's unsaved edits from memory, not stale DB!
            this.select_request(id_a.clone(), window, cx);
            assert_eq!(
                this.store.active_request().unwrap().template,
                "curl 'https://a.example.com/v1'"
            );

            // Click Retry (`retry_all_pending_saves`): must save A and clear error!
            this.retry_all_pending_saves(cx);
            (id_a, id_b)
        });

        cx.run_until_parked();
        app.update_in(cx, |this, _, _| {
            assert_eq!(this.save_state, SaveState::Saved);
            assert!(!this.pending_saves.contains_key(&id_a));
            assert!(!this.pending_saves.contains_key(&id_b));
        });

        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (loaded_a, _) = reopened.load_request(&id_a, false).unwrap();
        assert_eq!(loaded_a.template, "curl 'https://a.example.com/v1'");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn late_save_result_never_resurrects_deleted_request(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let id_a = this.store.active_request_id().unwrap().clone();
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://a.example.com/tmp'".into());
            let _ = this.record_active_dirty();
            this.delete_request(id_a.clone(), window, cx);

            // Simulate late failure arriving after delete.
            this.handle_save_result(&id_a, 1, Err(StorageError::Io("late error".into())), cx);
            assert!(!this.pending_saves.contains_key(&id_a));
        });
        cx.run_until_parked();
        app.read_with(cx, |this, _| {
            assert_eq!(this.save_state, SaveState::Saved);
        });
    }

    #[gpui_kit::test]
    fn window_close_blocks_on_unsaved_errors_and_allows_clean_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            // Clean state closes immediately without modal.
            assert!(this.handle_window_should_close(window, cx));
            assert!(this.modal.is_none());

            // Unsaved error blocks close and shows Retry/Cancel/Quit without saving modal.
            this.create_new_request_in(None, window, cx);
            let id_a = this.store.active_request_id().unwrap().clone();
            let _ = this.record_active_dirty();
            this.handle_save_result(
                &id_a,
                1,
                Err(StorageError::Io("simulated write failure".into())),
                cx,
            );
            assert!(!this.handle_window_should_close(window, cx));
            assert!(matches!(
                this.modal,
                Some(ActiveModal::ConfirmUnsavedClose { .. })
            ));

            // Cancel resets close_pending and closes the modal.
            this.cancel_close(window, cx);
            assert!(!this.close_pending);
            assert!(this.modal.is_none());
        });
    }

    #[gpui_kit::test]
    fn send_blocks_when_referenced_secrets_are_still_loading(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req = this.store.active_request_mut().unwrap();
            req.sync_template("curl 'https://example.com' -H 'X-Tok: {{tok}}'".into());
            req.define_variable("tok", VariableType::Secret, "")
                .unwrap();
            let prof = req.active_profile_mut();
            prof.secrets_loaded = false;
            prof.secrets_loading = true;
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all("curl 'https://example.com' -H 'X-Tok: {{tok}}'", window, cx);
            });

            this.send_active_request(window, cx);
            assert!(this.active_execution.is_none());
            assert!(
                this.status_notice
                    .as_deref()
                    .is_some_and(|s| s.contains("still loading"))
            );
        });
    }

    #[gpui_kit::test]
    fn secret_edit_during_inflight_save_triggers_followup_save(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req = this.store.active_request_mut().unwrap();
            req.sync_template("curl 'https://example.com' -H 'X-Tok: {{tok}}'".into());
            req.define_variable("tok", VariableType::Secret, "secret_A")
                .unwrap();
            let id = req.id.clone();
            let pid = req.active_profile_id().clone();
            let vid = req.definition("tok").unwrap().id.clone();
            let rev_a = req.profile(&pid).unwrap().dirty_secret_rev(&vid).unwrap();
            let _ = this.record_active_dirty();
            let saving_rev_a = this.pending_saves[&id].revision;

            // User changes secret to B while save A is still in flight.
            this.store
                .active_request_mut()
                .unwrap()
                .set_variable_value("tok", "secret_B")
                .unwrap();
            let rev_b = this
                .store
                .active_request()
                .unwrap()
                .profile(&pid)
                .unwrap()
                .dirty_secret_rev(&vid)
                .unwrap();
            assert!(rev_b > rev_a);
            let _ = this.record_active_dirty();

            // Save A finishes: must NOT clear dirty_secrets for B and must keep B queued!
            let sync_a = crate::model::SecretSyncOutcome {
                updated_refs: vec![(pid.clone(), vid.clone(), rev_a, "ref_A".into())],
                ..Default::default()
            };
            this.handle_save_result(&id, saving_rev_a, Ok(sync_a), cx);
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .profile(&pid)
                    .unwrap()
                    .dirty_secret_rev(&vid),
                Some(rev_b)
            );
            assert!(this.pending_saves.contains_key(&id));
        });

        cx.run_until_parked();
        app.read_with(cx, |this, _| {
            assert_eq!(this.save_state, SaveState::Saved);
            assert!(this.pending_saves.is_empty());
        });
    }

    #[gpui_kit::test]
    fn session_only_secrets_warn_on_window_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::unavailable(
            "No Secret Service",
        ));
        let storage = SqliteStorage::open_in_memory(secrets).unwrap();
        let (app, cx) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req = this.store.active_request_mut().unwrap();
            req.sync_template("curl 'https://example.com' -H 'X-Tok: {{tok}}'".into());
            req.define_variable("tok", VariableType::Secret, "session_secret")
                .unwrap();
            this.flush_active_request_save(cx);
        });
        cx.run_until_parked();

        app.update_in(cx, |this, window, cx| {
            assert!(!this.handle_window_should_close(window, cx));
            assert!(matches!(
                this.modal,
                Some(ActiveModal::ConfirmUnsavedClose {
                    in_memory_secrets: true,
                    ..
                })
            ));
        });
    }

    #[gpui_kit::test]
    fn keeps_all_pending_poll_tasks_alive_above_24_and_prunes_completed(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        // Controlled gate: hold all 30 tasks pending until we assert none were dropped.
        let mut senders = Vec::new();
        let completed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        app.update_in(cx, |this, _, cx| {
            for _ in 0..30 {
                let (tx, rx) = mpsc::channel::<()>();
                senders.push(tx);
                let counter = completed.clone();
                let task = cx.spawn(async move |_, cx| {
                    loop {
                        match rx.try_recv() {
                            Ok(()) | Err(mpsc::TryRecvError::Disconnected) => {
                                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                break;
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(10))
                                    .await;
                            }
                        }
                    }
                });
                this.push_poll_task(task);
            }
            // All 30 unfinished tasks must still be alive (old drain(0..12) cancelled 12 of them).
            assert_eq!(this._db_poll_tasks.len(), 30);
        });

        // Release all 30 tasks and let the executor finish them.
        for tx in senders {
            let _ = tx.send(());
        }
        cx.run_until_parked();
        assert_eq!(completed.load(std::sync::atomic::Ordering::SeqCst), 30);

        // Next push must prune all 30 completed tasks so the vector does not grow forever.
        app.update_in(cx, |this, _, cx| {
            let noop = cx.spawn(async move |_, _| {});
            this.push_poll_task(noop);
            assert_eq!(this._db_poll_tasks.len(), 1);
        });
    }

    #[gpui_kit::test]
    fn best_effort_flush_on_quit_sends_newer_revision_even_while_in_flight(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let tmp = std::env::temp_dir().join(format!(
            "curlforge_stage31_quit_rev_{}",
            uuid::Uuid::new_v4()
        ));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (app, cx) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        let req_id = app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let id = this.store.active_request_id().unwrap().clone();
            // Simulate rev 1 already in flight, then user edits rev 2 right before on_app_quit.
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all("curl 'https://example.com/rev1'", window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://example.com/rev1'".into());
            let _ = this.record_active_dirty();
            if let Some(entry) = this.pending_saves.get_mut(&id) {
                entry.in_flight = true;
                entry.in_flight_revision = Some(entry.revision);
            }

            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all("curl 'https://example.com/rev2'", window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template("curl 'https://example.com/rev2'".into());
            let _ = this.record_active_dirty();

            this.best_effort_flush_on_quit(cx);
            id
        });
        drop(app);

        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (loaded, _) = reopened.load_request(&req_id, false).unwrap();
        assert_eq!(loaded.template, "curl 'https://example.com/rev2'");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn restore_snapshot_modal_preserves_secret_refs_and_skips_when_no_secrets(
        cx: &mut TestAppContext,
    ) {
        use crate::model::history::{
            HistoryOutcome, HistoryRunDetail, HistoryRunMeta, HistoryVariableSnapshot,
        };
        use crate::model::ids::HistoryRunId;

        cx.update(gpui_kit::init);
        let tmp = std::env::temp_dir().join(format!(
            "curlforge_stage41_restore_{}",
            uuid::Uuid::new_v4()
        ));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (app, cx) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        let (req_id, tok_vid, saved_ref) = app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req = this.store.active_request_mut().unwrap();
            req.sync_template(
                "curl 'https://api.example.com' -H 'Authorization: Bearer {{tok}}' -d 'd={{date}}'"
                    .into(),
            );
            req.define_variable("tok", VariableType::Secret, "LIVE_TOKEN_41")
                .unwrap();
            req.define_variable("date", VariableType::Date, "2026-12-30")
                .unwrap();
            let req_id = req.id.clone();
            let tok_vid = req.definition("tok").unwrap().id.clone();
            let date_vid = req.definition("date").unwrap().id.clone();
            let active_pid = req.active_profile_id().clone();
            this.flush_active_request_save(cx);
            (req_id, tok_vid, (date_vid, active_pid))
        });
        cx.run_until_parked();

        let (date_vid, active_pid) = saved_ref;
        let orig_ref = app.update_in(cx, |this, window, cx| {
            let orig_ref = this
                .store
                .active_request()
                .unwrap()
                .active_profile()
                .secret_refs
                .get(&tok_vid)
                .cloned()
                .expect("secret_ref must be persisted");

            let make_detail = |with_secret: bool, date_val: &str| {
                let mut vars = vec![HistoryVariableSnapshot {
                    id: date_vid.0.clone(),
                    name: "date".into(),
                    var_type: "date".into(),
                    value: Some(date_val.into()),
                    secret_omitted: false,
                }];
                if with_secret {
                    vars.push(HistoryVariableSnapshot {
                        id: tok_vid.0.clone(),
                        name: "tok".into(),
                        var_type: "secret".into(),
                        value: None,
                        secret_omitted: true,
                    });
                }
                HistoryRunDetail {
                    meta: HistoryRunMeta {
                        id: HistoryRunId::new(),
                        request_id: req_id.clone(),
                        profile_id: active_pid.clone(),
                        request_name: "Req".into(),
                        profile_name: "Default".into(),
                        started_at_ms: 1,
                        finished_at_ms: 2,
                        outcome: HistoryOutcome::Success,
                        status_code: Some(200),
                        status_text: Some("OK".into()),
                        duration_ms: 5,
                        response_size: 2,
                        stored_body_size: 2,
                        has_body: true,
                        pinned: false,
                        error_message: None,
                    },
                    template: this.store.active_request().unwrap().template.clone(),
                    variables: vars,
                    headers: Vec::new(),
                    content_type: None,
                    final_url: None,
                    num_redirects: 0,
                    curl_exit_code: None,
                    diagnostics: Vec::new(),
                    body: Some(b"{}".to_vec()),
                    body_missing: false,
                }
            };

            // 1. Восстановление со снимком, содержащим Secret, открывает модальное окно выбора.
            this.history_ui.selected_detail = Some(make_detail(true, "2026-07-01"));
            this.restore_selected_history_snapshot(window, cx);
            assert!(matches!(
                this.modal,
                Some(ActiveModal::ConfirmRestoreSecrets { .. })
            ));

            // Отмена не меняет текущие значения.
            this.close_modal(window, cx);
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .value("date")
                    .unwrap()
                    .as_str(),
                "2026-12-30"
            );

            // Keep current secrets сохраняет токен и secret_ref без изменений.
            let d = this.history_ui.selected_detail.clone().unwrap();
            this.apply_restore_to_active_profile(&d, false, window, cx);
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .value("date")
                    .unwrap()
                    .as_str(),
                "2026-07-01"
            );
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .value("tok")
                    .unwrap()
                    .as_str(),
                "LIVE_TOKEN_41"
            );
            assert_eq!(
                this.store
                    .active_request()
                    .unwrap()
                    .active_profile()
                    .secret_refs
                    .get(&tok_vid)
                    .map(String::as_str),
                Some(orig_ref.as_str())
            );
            this.flush_active_request_save(cx);
            orig_ref
        });
        cx.run_until_parked();

        // После автосохранения и повторной загрузки secret_ref и значение в keyring не изменились.
        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (reloaded, _) = reopened.load_request(&req_id, false).unwrap();
        assert_eq!(
            reloaded.active_profile().secret_refs.get(&tok_vid).cloned(),
            Some(orig_ref)
        );
        assert_eq!(reloaded.value("tok").unwrap().as_str(), "LIVE_TOKEN_41");
        assert_eq!(reloaded.value("date").unwrap().as_str(), "2026-07-01");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn async_history_delete_count_ignores_deleted_request_and_restores_without_blocking(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let tmp =
            std::env::temp_dir().join(format!("curlforge_stage41_async_{}", uuid::Uuid::new_v4()));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let storage = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (app, cx) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let id_a = this.store.active_request_id().unwrap().clone();
            this.create_new_request_in(None, window, cx);
            // Асинхронный запрос счётчика истории для A, затем мгновенное удаление A до ответа worker.
            this.request_delete_request(id_a.clone(), window, cx);
            assert!(this.history_ui.action_in_flight);
            this.deleted_request_ids.insert(id_a.clone());
            this.store.requests_meta_mut().retain(|r| r.id != id_a);
        });
        cx.run_until_parked();

        app.update_in(cx, |this, _, _| {
            assert!(!this.history_ui.action_in_flight);
            // Модальное окно удаления A не должно появиться после его удаления.
            assert!(this.modal.is_none());
        });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn history_back_navigation_preserves_filters_and_active_request_in_both_layouts(
        cx: &mut TestAppContext,
    ) {
        use crate::model::history::{HistoryFilter, HistoryOutcome, HistoryRunMeta};
        use crate::model::ids::HistoryRunId;

        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            this.create_new_request_in(None, window, cx);
            let req = this.store.active_request_mut().unwrap();
            let req_id = req.id.clone();
            let prof_id = req.active_profile_id().clone();
            req.sync_template("curl 'https://live.example.com?q={{q}}'".into());
            req.define_variable("q", VariableType::Text, "live_value")
                .unwrap();
            let live_template = req.template.clone();

            let run_1 = HistoryRunMeta {
                id: HistoryRunId::new(),
                request_id: req_id.clone(),
                profile_id: prof_id.clone(),
                request_name: "Live".into(),
                profile_name: "Default".into(),
                started_at_ms: 1000,
                finished_at_ms: 1050,
                outcome: HistoryOutcome::Success,
                status_code: Some(200),
                status_text: Some("OK".into()),
                duration_ms: 50,
                response_size: 2,
                stored_body_size: 2,
                has_body: true,
                pinned: false,
                error_message: None,
            };
            let run_2 = HistoryRunMeta {
                id: HistoryRunId::new(),
                started_at_ms: 2000,
                finished_at_ms: 2040,
                ..run_1.clone()
            };
            let r1_id = run_1.id.clone();
            let r2_id = run_2.id.clone();

            this.history_ui.pane_mode = ResponsePaneMode::History;
            this.history_ui.loaded_for_request = Some(req_id.clone());
            this.history_ui.filter = HistoryFilter::Success;
            this.history_ui.profile_filter = Some(prof_id.clone());
            this.history_ui.runs = vec![run_2, run_1];
            this.history_ui.compare_left = Some(r1_id.clone());
            this.history_ui.compare_right = Some(r2_id.clone());

            for layout in [ResponseLayoutMode::Bottom, ResponseLayoutMode::Right] {
                this.store.workspace_state_mut().response_layout = layout;

                // 1. Возврат из просмотра конкретной записи через Back to history.
                this.history_ui.selected_run_id = Some(r1_id.clone());
                let prev_gen = this.history_ui.detail_gen;
                this.back_to_history_list(cx);
                assert!(this.history_ui.selected_run_id.is_none());
                assert!(this.history_ui.detail_gen > prev_gen);
                assert_eq!(this.history_ui.filter, HistoryFilter::Success);
                assert_eq!(this.history_ui.profile_filter, Some(prof_id.clone()));
                assert_eq!(this.history_ui.runs.len(), 2);

                // 2. Повторное нажатие на вкладку History возвращает из просмотра записи к списку.
                this.history_ui.selected_run_id = Some(r2_id.clone());
                this.set_response_pane_mode(ResponsePaneMode::History, window, cx);
                assert!(this.history_ui.selected_run_id.is_none());
                assert_eq!(this.history_ui.filter, HistoryFilter::Success);
                assert_eq!(this.history_ui.profile_filter, Some(prof_id.clone()));

                // 3. Повторное нажатие на вкладку History возвращает из сравнения к списку.
                this.history_ui.compare_active = true;
                this.set_response_pane_mode(ResponsePaneMode::History, window, cx);
                assert!(!this.history_ui.compare_active);
                assert_eq!(this.history_ui.compare_left, Some(r1_id.clone()));
                assert_eq!(this.history_ui.compare_right, Some(r2_id.clone()));
            }

            // Текущий запрос, шаблон и значения переменных не изменились.
            let active = this.store.active_request().unwrap();
            assert_eq!(active.id, req_id);
            assert_eq!(active.template, live_template);
            assert_eq!(active.value("q").unwrap().as_str(), "live_value");
        });
    }

    #[gpui_kit::test]
    fn escape_closes_only_top_layer_and_never_closes_window_or_cancels_request(
        cx: &mut TestAppContext,
    ) {
        use crate::model::history::{HistoryFilter, HistoryOutcome, HistoryRunMeta};
        use crate::model::ids::HistoryRunId;

        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            seed_demo_request(this, window, cx);
            let req_id = this.store.active_request_id().unwrap().clone();
            let prof_id = this
                .store
                .active_request()
                .unwrap()
                .active_profile_id()
                .clone();

            // 1. Nothing open -> Escape does nothing (never closes window).
            assert!(!this.handle_escape(window, cx));

            // 2. Editor search bar open -> Escape closes search bar first.
            this.template_editor
                .update(cx, |s, cx| s.open_search(false, cx));
            assert!(this.template_editor.read(cx).search_session().is_active());
            assert!(this.handle_escape(window, cx));
            assert!(!this.template_editor.read(cx).search_session().is_active());

            // 3. History detail open + Quick Search on top -> first Escape closes Quick Search,
            // second Escape returns to history list while keeping filters intact.
            let run = HistoryRunMeta {
                id: HistoryRunId::new(),
                request_id: req_id.clone(),
                profile_id: prof_id,
                request_name: "Demo".into(),
                profile_name: "Default".into(),
                started_at_ms: 1000,
                finished_at_ms: 1020,
                outcome: HistoryOutcome::Success,
                status_code: Some(200),
                status_text: Some("OK".into()),
                duration_ms: 20,
                response_size: 2,
                stored_body_size: 2,
                has_body: true,
                pinned: false,
                error_message: None,
            };
            this.history_ui.pane_mode = ResponsePaneMode::History;
            this.history_ui.loaded_for_request = Some(req_id);
            this.history_ui.filter = HistoryFilter::Errors;
            this.history_ui.selected_run_id = Some(run.id.clone());
            this.history_ui.runs = vec![run];

            this.open_quick_search(window, cx);
            assert!(this.overlay.is_some());
            assert!(this.handle_escape(window, cx));
            assert!(this.overlay.is_none());
            assert!(this.history_ui.selected_run_id.is_some());

            assert!(this.handle_escape(window, cx));
            assert!(this.history_ui.selected_run_id.is_none());
            assert_eq!(this.history_ui.filter, HistoryFilter::Errors);

            // 4. Modal open -> Escape closes modal and restores previous focus handle.
            this.search_input.update(cx, |s, cx| s.focus(window, cx));
            let prev_focus = this.search_input.focus_handle(cx);
            assert!(prev_focus.is_focused(window));
            this.open_rename_request(
                this.store.active_request_id().unwrap().clone(),
                "Demo".into(),
                window,
                cx,
            );
            assert!(this.modal.is_some());
            assert!(this.handle_escape(window, cx));
            assert!(this.modal.is_none());
            assert!(prev_focus.is_focused(window));
        });
    }

    #[gpui_kit::test]
    fn destructive_modals_ignore_enter_and_ctrl_enter_is_blocked_in_overlays(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            seed_demo_request(this, window, cx);
            let req_id = this.store.active_request_id().unwrap().clone();

            // Destructive Delete Request modal must NOT execute on Enter.
            this.modal = Some(ActiveModal::ConfirmDeleteRequest {
                request_id: req_id.clone(),
                name: "Keep me".into(),
                history_count: crate::model::history::HistoryCount {
                    total: 2,
                    pinned: 1,
                },
            });
            this.handle_modal_enter(window, cx);
            assert!(this.store.requests_meta().iter().any(|r| r.id == req_id));
            assert!(this.modal.is_some());

            // Ctrl+Enter / Send must be blocked while modal is open.
            this.send_active_request(window, cx);
            assert!(this.active_execution.is_none());
            this.close_modal(window, cx);

            // Quick Search overlay also blocks Send.
            this.open_quick_search(window, cx);
            this.send_active_request(window, cx);
            assert!(this.active_execution.is_none());
            this.close_overlay(window, cx);

            // Clear History modal must NOT execute on Enter.
            this.modal = Some(ActiveModal::ConfirmClearHistory {
                scope: super::super::app_history::ClearHistoryScope::All,
                include_pinned: true,
            });
            this.handle_modal_enter(window, cx);
            assert!(this.modal.is_some());
        });
    }

    #[gpui_kit::test]
    fn quick_search_and_command_palette_navigate_and_run_commands_once(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        let (id_a, id_b) = app.update_in(cx, |this, window, cx| {
            // Create a collection via the normal UI flow so SQLite FK constraints pass.
            this.open_create_collection(None, window, cx);
            if let Some(ActiveModal::CreateCollection { name_input, .. }) = &this.modal {
                name_input.update(cx, |s, cx| s.set_value("Billing", window, cx));
            }
            this.submit_create_collection(window, cx);
            let col_id = this.store.collections().last().unwrap().id.clone();
            this.create_new_request_in(Some(col_id), window, cx);
            let id_a = this.store.active_request_id().unwrap().clone();
            this.store
                .requests_meta_mut()
                .iter_mut()
                .find(|r| r.id == id_a)
                .unwrap()
                .name = "Create Invoice".into();

            this.create_new_request_in(None, window, cx);
            let id_b = this.store.active_request_id().unwrap().clone();

            // Open Quick Search and filter by collection name "billing".
            this.open_quick_search(window, cx);
            if let Some(ActiveOverlay::QuickSearch { input, .. }) = &this.overlay {
                input.update(cx, |s, cx| s.set_value("billing", window, cx));
            }
            let items = this.current_quick_search_items(cx);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].request_id, id_a);
            this.confirm_overlay_selection(window, cx);
            assert!(this.overlay.is_none());
            // Switching does NOT auto-send.
            assert!(this.active_execution.is_none());
            (id_a, id_b)
        });
        cx.run_until_parked();

        app.update_in(cx, |this, window, cx| {
            assert_eq!(this.store.active_request_id(), Some(&id_a));
            assert_ne!(id_a, id_b);

            // Command Palette: disabled command does not execute; enabled command runs once and closes overlay.
            this.open_command_palette(window, cx);
            if let Some(ActiveOverlay::CommandPalette { input, .. }) = &this.overlay {
                input.update(cx, |s, cx| s.set_value("cancel request", window, cx));
            }
            let cands = this.current_command_candidates(cx);
            assert_eq!(cands.len(), 1);
            assert!(!cands[0].enabled);
            this.confirm_overlay_selection(window, cx);
            assert!(this.overlay.is_some());

            if let Some(ActiveOverlay::CommandPalette { input, .. }) = &this.overlay {
                input.update(cx, |s, cx| {
                    s.set_value("switch workspace layout", window, cx)
                });
            }
            let prev_layout = this.store.workspace_state().response_layout;
            this.confirm_overlay_selection(window, cx);
            assert!(this.overlay.is_none());
            assert_ne!(this.store.workspace_state().response_layout, prev_layout);
        });
    }

    #[gpui_kit::test]
    fn settings_tabs_toast_persistence_and_f6_focus_cycle_work(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            seed_demo_request(this, window, cx);

            // Error toast persists (no auto-reset task); dismiss clears it.
            this.show_toast(ToastKind::Error, "Disk write failed", cx);
            assert!(this.toast.is_some());
            assert!(this._toast_reset_task.is_none());
            this.dismiss_toast(cx);
            assert!(this.toast.is_none());

            // Success toast sets an auto-dismiss timer.
            this.show_toast(ToastKind::Success, "Copied", cx);
            assert!(this.toast.is_some());
            assert!(this._toast_reset_task.is_some());

            // Settings opens on Shortcuts tab, switches tabs, closes cleanly on Escape.
            this.open_settings_modal(SettingsTab::Shortcuts, window, cx);
        });
        cx.run_until_parked();

        app.update_in(cx, |this, window, cx| {
            assert!(matches!(
                this.modal,
                Some(ActiveModal::HistorySettings {
                    tab: SettingsTab::Shortcuts,
                    ..
                })
            ));
            this.set_settings_tab(SettingsTab::Appearance, cx);
            assert!(matches!(
                this.modal,
                Some(ActiveModal::HistorySettings {
                    tab: SettingsTab::Appearance,
                    ..
                })
            ));
            assert!(this.handle_escape(window, cx));
            assert!(this.modal.is_none());

            // F6 cycles focus across workspace panels without touching template text.
            let orig_text = this.template_editor.read(cx).value().to_string();
            this.template_editor.update(cx, |s, cx| s.focus(window, cx));
            this.cycle_pane_focus(window, cx);
            assert_eq!(this.template_editor.read(cx).value().as_ref(), orig_text);
        });
    }

    #[gpui_kit::test]
    fn import_save_survives_escape_prevents_duplicates_and_isolates_new_modal(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        app.update_in(cx, |this, window, cx| {
            // 1. Escape during conversion cancels running handle and closes modal.
            this.open_import_modal(None, None, window, cx);
            let cancel = crate::model::adapter_runner::AdapterCancellationHandle::new();
            let modal_id_1 = match &mut this.modal {
                Some(ActiveModal::ImportRequest(st)) => {
                    st.running = true;
                    st.cancel_handle = Some(cancel.clone());
                    st.modal_instance_id
                }
                _ => panic!("expected ImportRequest modal"),
            };
            assert!(this.handle_escape(window, cx));
            assert!(this.modal.is_none());
            assert!(cancel.is_cancelled());

            // 2. Successful save while modal is closed adds request exactly once and does not touch a new modal.
            this.open_import_modal(None, None, window, cx);
            let modal_id_2 = match &this.modal {
                Some(ActiveModal::ImportRequest(st)) => st.modal_instance_id,
                _ => panic!("expected second ImportRequest modal"),
            };
            assert_ne!(modal_id_1, modal_id_2);

            let conv = crate::model::adapter_protocol::AdapterConversion {
                name: "Imported One".to_string(),
                curl: "curl 'https://example.com/one'".to_string(),
                variables: vec![],
                warnings: vec![],
            };
            let req = RequestTemplate::from_adapter_conversion(None, conv.name.clone(), &conv);
            this.in_flight_import_saves.insert(req.id.clone());
            assert!(this.has_unsaved_data(), "in-flight import save must trigger close guard");

            // Close modal 1's context by delivering result for modal_id_1 while modal_id_2 is open.
            this.apply_import_save_result(modal_id_1, req.clone(), Ok(None), window, cx);
            assert!(this.in_flight_import_saves.is_empty());
            assert!(
                matches!(&this.modal, Some(ActiveModal::ImportRequest(st)) if st.modal_instance_id == modal_id_2),
                "old save completion must not close or alter the new import modal"
            );
            assert_eq!(this.store.requests_meta().len(), 1);

            // Re-delivering the same RequestId must not duplicate the request in UI.
            this.apply_import_save_result(modal_id_1, req, Ok(None), window, cx);
            assert_eq!(this.store.requests_meta().len(), 1);

            // 3. Double-click Import while saving is ignored.
            if let Some(ActiveModal::ImportRequest(st)) = &mut this.modal {
                st.preview = Some(conv.clone());
                st.saving = true;
                st.saving_request_id = Some(RequestId::new());
            }
            this.confirm_import_request(window, cx);
            assert_eq!(this.store.requests_meta().len(), 1);

            // 4. SQLite error keeps preview intact, unlocks saving, and adds no fake request.
            let err_req = RequestTemplate::from_adapter_conversion(None, "Broken".to_string(), &conv);
            this.in_flight_import_saves.insert(err_req.id.clone());
            this.apply_import_save_result(
                modal_id_2,
                err_req,
                Err(StorageError::Io("disk full".to_string())),
                window,
                cx,
            );
            assert_eq!(this.store.requests_meta().len(), 1);
            match &this.modal {
                Some(ActiveModal::ImportRequest(st)) => {
                    assert!(!st.saving);
                    assert!(st.saving_request_id.is_none());
                    assert!(st.preview.is_some());
                    assert!(st.error.as_deref().is_some_and(|e| e.contains("disk full")));
                }
                _ => panic!("modal must stay open on save error"),
            }

            // 5. Unavailable Secret Service warning keeps session-only secret tracked for close guard.
            let mut secret_conv = conv;
            secret_conv.variables.push(crate::model::adapter_protocol::AdapterVariableSpec {
                name: "tok".to_string(),
                var_type: VariableType::Secret,
                value: Some(crate::model::variable::VariableValue::new("mem-only-secret")),
            });
            let secret_req =
                RequestTemplate::from_adapter_conversion(None, "Secret Import".to_string(), &secret_conv);
            let mut sync = crate::model::SecretSyncOutcome::default();
            sync.warnings.push(crate::model::storage::SecretWarning {
                message: "Keyring unavailable".to_string(),
                unavailable: true,
            });
            sync.failed_secrets.push((
                secret_req.active_profile_id().clone(),
                secret_req.definitions()[0].id.clone(),
                secret_req.active_profile().dirty_secret_rev(&secret_req.definitions()[0].id).unwrap(),
            ));
            this.apply_import_save_result(modal_id_1, secret_req, Ok(Some(sync)), window, cx);
            assert!(this.has_session_only_secrets());
            assert!(matches!(this.secret_status, SecretStoreStatus::Unavailable(_)));
        });
    }

    #[gpui_kit::test]
    fn adapter_entry_points_preselect_and_empty_states_work(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;

        let temp_xdg =
            std::env::temp_dir().join(format!("curlforge-ui-58-{}", uuid::Uuid::new_v4()));
        let adapters_dir = temp_xdg.join("curlforge").join("adapters");
        std::fs::create_dir_all(&adapters_dir).expect("create temp adapters dir");

        let make_adapter = |id: &str, name: &str| {
            let dir = adapters_dir.join(id);
            std::fs::create_dir_all(&dir).expect("adapter dir");
            std::fs::write(
                dir.join("adapter.json"),
                format!(
                    r#"{{"id":"{id}","name":"{name}","version":"1.0.0","protocol_version":1,"description":"A very long description text to confirm wrapping inside narrow modals without clipping or overflowing the frame.","command":"./run.sh"}}"#
                ),
            )
            .expect("manifest");
            let exe = dir.join("run.sh");
            std::fs::write(&exe, "#!/bin/sh\necho '{}'\n").expect("exe");
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        };

        cx.update(gpui_kit::init);
        let (app, cx) = cx.add_window_view(CurlForgeApp::new_in_memory);

        // Save/restore XDG_DATA_HOME? Avoid mutating process env in parallel tests:
        // verify ImportModalState selection, empty state, and AdaptersModalState directly using our temp dir.
        let zero_list = crate::model::adapter_manager::discover_adapters(&adapters_dir);
        assert!(zero_list.is_empty());

        make_adapter("alpha", "Alpha Adapter");
        let one_list = crate::model::adapter_manager::discover_adapters(&adapters_dir);
        assert_eq!(one_list.len(), 1);

        make_adapter("beta", "Beta Adapter");
        let two_list = crate::model::adapter_manager::discover_adapters(&adapters_dir);
        assert_eq!(two_list.len(), 2);

        app.update_in(cx, |this, window, cx| {
            // Direct UI handler opens Adapters modal without Command Palette.
            this.open_adapters_modal(window, cx);
            assert!(matches!(this.modal, Some(ActiveModal::Adapters(_))));

            // Empty Import state when no ready adapters are provided.
            this.open_import_modal(None, None, window, cx);
            match &mut this.modal {
                Some(ActiveModal::ImportRequest(st)) => {
                    st.adapters.clear();
                    st.selected_adapter_idx = 0;
                    assert!(st.selected_adapter().is_none());
                }
                _ => panic!("expected ImportRequest modal"),
            }

            // Single installed adapter is auto-selected.
            if let Some(ActiveModal::ImportRequest(st)) = &mut this.modal {
                st.adapters = one_list.clone();
                st.selected_adapter_idx = 0;
                assert_eq!(st.selected_adapter().map(|a| a.id.as_str()), Some("alpha"));
            }

            // Pre-selecting a specific adapter (as `Use adapter` does) picks the matching index.
            if let Some(ActiveModal::ImportRequest(st)) = &mut this.modal {
                st.adapters = two_list.clone();
                let target_idx = st.adapters.iter().position(|a| a.id == "beta").unwrap();
                st.selected_adapter_idx = 0;
                this.select_import_adapter(target_idx, cx);
            }
            match &this.modal {
                Some(ActiveModal::ImportRequest(st)) => {
                    assert_eq!(st.selected_adapter().map(|a| a.id.as_str()), Some("beta"));
                }
                _ => panic!("expected ImportRequest modal"),
            }

            // Install adapter modal keeps preview state ready with long trust warning text.
            this.open_install_adapter_modal(window, cx);
            assert!(matches!(this.modal, Some(ActiveModal::InstallAdapter(_))));
            assert!(this.handle_escape(window, cx));
            assert!(this.modal.is_none());

            // Importing 5 empty variables immediately populates var_inputs and formats cURL.
            let raw_curl = "curl -X POST -H 'X-AUTH-EMAIL: {{exampleProviderEmail}}' -H 'X-AUTH-TOKEN: {{exampleProviderToken}}' -H 'Content-Type: application/json' --data-raw '{\"period\":\"{{dateFrom}} - {{dateTo}}\",\"item_ids\":[{{exampleReportItemId}}]}' --url 'https://example.com/api/v2/report'";
            let formatted = crate::ui::import_modal::auto_format_imported_curl(raw_curl);
            assert!(formatted.contains(" \\\n  -X POST"));
            let conv = crate::model::adapter_protocol::AdapterConversion {
                name: "example report 123".to_string(),
                curl: formatted.clone(),
                variables: vec![
                    crate::model::adapter_protocol::AdapterVariableSpec {
                        name: "exampleProviderToken".to_string(),
                        var_type: VariableType::Secret,
                        value: None,
                    },
                    crate::model::adapter_protocol::AdapterVariableSpec {
                        name: "exampleProviderEmail".to_string(),
                        var_type: VariableType::Secret,
                        value: None,
                    },
                    crate::model::adapter_protocol::AdapterVariableSpec {
                        name: "dateFrom".to_string(),
                        var_type: VariableType::Date,
                        value: None,
                    },
                    crate::model::adapter_protocol::AdapterVariableSpec {
                        name: "dateTo".to_string(),
                        var_type: VariableType::Date,
                        value: None,
                    },
                    crate::model::adapter_protocol::AdapterVariableSpec {
                        name: "exampleReportItemId".to_string(),
                        var_type: VariableType::Number,
                        value: None,
                    },
                ],
                warnings: vec![],
            };
            let req = RequestTemplate::from_adapter_conversion(None, conv.name.clone(), &conv);
            this.apply_active_request_to_ui(Some(req), true, window, cx);
            assert_eq!(this.var_inputs.len(), 5);
            assert_eq!(this.template_editor.read(cx).value().as_ref(), formatted);
            assert_eq!(this.store.active_request().unwrap().active_variables().len(), 5);
        });

        let _ = std::fs::remove_dir_all(&temp_xdg);
    }

    #[gpui_kit::test]
    fn live_theme_density_and_font_switching_preserves_state_and_persists(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tmp =
            std::env::temp_dir().join(format!("curlforge_stage6_ui_{}", uuid::Uuid::new_v4()));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());

        // 1. Simulate an existing Stage 4/5 v2 SQLite DB upgraded to v3:
        //    appearance settings must default to Graphite Dark / Comfortable / 14 px.
        let s1 = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();
        let (app1, cx1) = cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(s1, w, c));

        let (req_id, curl_cmd, sel_before) = app1.update_in(cx1, |this, window, cx| {
            let ap = &this.store.workspace_state().appearance;
            assert_eq!(ap.mode, AppearanceMode::Dark);
            assert_eq!(ap.dark_theme_id, crate::model::DEFAULT_DARK_THEME_ID);
            assert_eq!(ap.light_theme_id, crate::model::DEFAULT_LIGHT_THEME_ID);
            assert_eq!(ap.density, InterfaceDensity::Comfortable);
            assert_eq!(ap.editor_font_size, 14.0);

            // Create request with unsaved edits, selection, profile, response, and open modal.
            this.create_new_request_in(None, window, cx);
            let req_id = this.store.active_request_id().unwrap().clone();
            let curl_cmd = "curl 'https://api.example.com/v1/items?limit={{limit}}'";
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all(curl_cmd, window, cx);
                ed.select_all(window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(curl_cmd.to_string());
            this.store
                .active_request_mut()
                .unwrap()
                .define_variable("limit", VariableType::Number, "25")
                .unwrap();
            let _ = this.record_active_dirty();
            let resp = crate::model::HttpResponse {
                status_code: 200,
                status_text: Some("OK".to_string()),
                elapsed: Duration::from_millis(9),
                body: br#"{"items":[1,2,3]}"#.to_vec(),
                body_size: 17,
                content_type: Some("application/json".to_string()),
                final_url: "https://api.example.com/v1/items?limit=25".to_string(),
                headers: Vec::new(),
                curl_exit_code: 0,
                num_redirects: 0,
                format: crate::model::BodyFormat::Json,
                diagnostics: Vec::new(),
            };
            this.finish_execution(req_id.clone(), Ok(resp), window, cx);
            this.open_settings_modal(SettingsTab::Appearance, window, cx);
            let sel_before = this.template_editor.read(cx).selected_range();
            (req_id, curl_cmd, sel_before)
        });
        cx1.run_until_parked();

        app1.update_in(cx1, |this, window, cx| {
            assert!(matches!(
                this.modal,
                Some(ActiveModal::HistorySettings {
                    tab: SettingsTab::Appearance,
                    ..
                })
            ));

            // Switch across dark, light, density, and editor font size while Settings modal is open.
            this.select_theme("catppuccin-latte", false, window, cx);
            this.set_interface_density(InterfaceDensity::Compact, cx);
            this.set_editor_font_size(18.0, cx);
            this.set_editor_font_size(99.0, cx); // clamped to 22
            assert_eq!(
                this.store.workspace_state().appearance.editor_font_size,
                22.0
            );
            this.set_editor_font_size(3.0, cx); // clamped to 11
            assert_eq!(
                this.store.workspace_state().appearance.editor_font_size,
                11.0
            );
            this.set_editor_font_size(16.0, cx);
            assert_eq!(
                this.store.workspace_state().appearance.density,
                InterfaceDensity::Compact
            );
            assert_eq!(
                this.store.workspace_state().appearance.mode,
                AppearanceMode::Light
            );
            assert_eq!(
                this.store.workspace_state().appearance.light_theme_id,
                "catppuccin-latte"
            );

            // All editor state, selection, unsaved edits, response, and modal remain intact!
            assert_eq!(this.template_editor.read(cx).value().as_ref(), curl_cmd);
            assert_eq!(this.template_editor.read(cx).selected_range(), sel_before);
            assert!(this.pending_saves.contains_key(&req_id));
            assert!(
                this.response_slots
                    .get(&req_id)
                    .and_then(|s| s.response.as_ref())
                    .is_some()
            );
            assert!(matches!(
                this.modal,
                Some(ActiveModal::HistorySettings {
                    tab: SettingsTab::Appearance,
                    ..
                })
            ));

            // Select dark theme + System mode and verify active theme resolution.
            this.select_theme("tokyo-night", true, window, cx);
            this.set_appearance_mode(AppearanceMode::System, window, cx);
            assert_eq!(
                gpui_kit::component::theme::Theme::global(cx).mono_font_size,
                px(16.0)
            );
            this.best_effort_flush_on_quit(cx);
        });
        cx1.run_until_parked();
        drop(app1);

        // 2. Restart from SQLite: appearance settings must be restored cleanly.
        let s2 = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (app2, cx2) = cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(s2, w, c));
        app2.update_in(cx2, |this, window, cx| {
            let ap = &this.store.workspace_state().appearance;
            assert_eq!(ap.mode, AppearanceMode::System);
            assert_eq!(ap.light_theme_id, "catppuccin-latte");
            assert_eq!(ap.dark_theme_id, "tokyo-night");
            assert_eq!(ap.density, InterfaceDensity::Compact);
            assert_eq!(ap.editor_font_size, 16.0);

            // Reset Appearance Settings restores defaults without touching requests!
            let req_count = this.store.requests_meta().len();
            this.reset_appearance_settings(window, cx);
            let ap_after = &this.store.workspace_state().appearance;
            assert_eq!(ap_after, &AppearanceSettings::default());
            assert_eq!(this.store.requests_meta().len(), req_count);
        });

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn tree_drag_and_drop_moves_validates_cancels_and_persists(cx: &mut gpui_kit::TestAppContext) {
        use super::super::sidebar::{TreeDragItem, TreeDropTarget};

        cx.update(gpui_kit::init);
        let tmp = std::env::temp_dir().join(format!("curlforge_tree_dnd_{}", uuid::Uuid::new_v4()));
        let db_path = tmp.join("test.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let mut storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();

        let col_a = CollectionId("col-a".into());
        let col_a_child = CollectionId("col-a-child".into());
        let col_b = CollectionId("col-b".into());
        storage
            .create_collection(&CollectionMeta {
                id: col_a.clone(),
                parent_id: None,
                name: "Orders".into(),
                sort_order: 0,
                is_expanded: true,
            })
            .unwrap();
        storage
            .create_collection(&CollectionMeta {
                id: col_a_child.clone(),
                parent_id: Some(col_a.clone()),
                name: "Internal".into(),
                sort_order: 0,
                is_expanded: true,
            })
            .unwrap();
        storage
            .create_collection(&CollectionMeta {
                id: col_b.clone(),
                parent_id: None,
                name: "Users".into(),
                sort_order: 1,
                is_expanded: false,
            })
            .unwrap();

        let req_id = RequestId("req-dnd-1".into());
        let mut req = RequestTemplate::new(
            req_id.clone(),
            "Get Profile",
            "curl --url 'https://api.example.com/v1/profile'",
        );
        req.collection_id = None;
        storage.create_request(&req).unwrap();

        let (app1, cx1) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));
        let (profile_before, unsaved_template) = app1.update_in(cx1, |this, window, cx| {
            let profile_before = this
                .store
                .active_request()
                .unwrap()
                .active_profile_id()
                .clone();

            // Simulate unsaved editor edits + stored response before dragging active request.
            let unsaved_template = "curl --url 'https://api.example.com/v1/profile?v=2'";
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all(unsaved_template, window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(unsaved_template.to_string());
            let _ = this.record_active_dirty();
            let resp = crate::model::HttpResponse {
                status_code: 200,
                status_text: Some("OK".into()),
                elapsed: Duration::from_millis(25),
                body: br#"{"ok":true}"#.to_vec(),
                body_size: 11,
                content_type: Some("application/json".into()),
                final_url: "https://api.example.com/v1/profile".into(),
                headers: vec![],
                curl_exit_code: 0,
                num_redirects: 0,
                format: crate::model::BodyFormat::Json,
                diagnostics: vec![],
            };
            this.finish_execution(req_id.clone(), Ok(resp), window, cx);

            let req_drag = TreeDragItem::Request {
                id: req_id.clone(),
                name: "Get Profile".into(),
                current_collection_id: None,
            };

            // 1. Cancel drag via Escape -> data unchanged and drag cleared.
            this.begin_tree_drag(req_drag.clone(), cx);
            assert!(this.tree_drag.is_active());
            assert!(this.handle_escape(window, cx));
            assert!(!this.tree_drag.is_active());
            assert_eq!(
                this.store.requests_meta()[0].collection_id,
                None,
                "cancelling drag must not move the request"
            );

            // 2. Move active request from root to collection A (async StorageWorker commit).
            this.handle_tree_drop(&req_drag, TreeDropTarget::Collection(col_a.clone()), cx);
            (profile_before, unsaved_template)
        });
        let wait_until = |cx: &mut gpui_kit::VisualTestContext,
                          app: &Entity<CurlForgeApp>,
                          cond: &dyn Fn(&CurlForgeApp) -> bool| {
            for _ in 0..200 {
                cx.run_until_parked();
                let done = app.read_with(cx, |this, _| cond(this));
                if done {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
                cx.executor().advance_clock(Duration::from_millis(15));
            }
            panic!("timed out waiting for async tree move to commit");
        };
        wait_until(cx1, &app1, &|this| {
            this.store.requests_meta()[0].collection_id.as_ref() == Some(&col_a)
        });

        app1.update_in(cx1, |this, _window, cx| {
            assert_eq!(
                this.store.requests_meta()[0].collection_id.as_ref(),
                Some(&col_a)
            );
            assert_eq!(
                this.store.active_request().unwrap().collection_id.as_ref(),
                Some(&col_a)
            );
            assert_eq!(
                this.store.active_request().unwrap().active_profile_id(),
                &profile_before
            );
            assert_eq!(this.template_editor.read(cx).value(), unsaved_template);
            assert!(this.pending_saves.contains_key(&req_id));
            assert!(
                this.response_slots
                    .get(&req_id)
                    .and_then(|s| s.response.as_ref())
                    .is_some()
            );

            // 3. Move request from collection A to collection B.
            let req_drag_in_a = TreeDragItem::Request {
                id: req_id.clone(),
                name: "Get Profile".into(),
                current_collection_id: Some(col_a.clone()),
            };
            this.handle_tree_drop(
                &req_drag_in_a,
                TreeDropTarget::Collection(col_b.clone()),
                cx,
            );
        });
        wait_until(cx1, &app1, &|this| {
            this.store.requests_meta()[0].collection_id.as_ref() == Some(&col_b)
        });

        app1.update_in(cx1, |this, _window, cx| {
            assert_eq!(
                this.store.requests_meta()[0].collection_id.as_ref(),
                Some(&col_b)
            );

            // 4. Reject move into nonexistent collection (UI stays consistent with DB).
            let req_drag_in_b = TreeDragItem::Request {
                id: req_id.clone(),
                name: "Get Profile".into(),
                current_collection_id: Some(col_b.clone()),
            };
            this.handle_tree_drop(
                &req_drag_in_b,
                TreeDropTarget::Collection(CollectionId("missing".into())),
                cx,
            );
            assert_eq!(
                this.store.requests_meta()[0].collection_id.as_ref(),
                Some(&col_b)
            );

            // 5. Reject cyclic collection moves (self and descendant).
            let col_a_drag = TreeDragItem::Collection {
                id: col_a.clone(),
                name: "Orders".into(),
                current_parent_id: None,
            };
            this.handle_tree_drop(&col_a_drag, TreeDropTarget::Collection(col_a.clone()), cx);
            assert_eq!(this.store.collection(&col_a).unwrap().parent_id, None);
            this.handle_tree_drop(
                &col_a_drag,
                TreeDropTarget::Collection(col_a_child.clone()),
                cx,
            );
            assert_eq!(this.store.collection(&col_a).unwrap().parent_id, None);

            // 6. Move nested collection to collection B, then verify search still finds moved items.
            let child_drag = TreeDragItem::Collection {
                id: col_a_child.clone(),
                name: "Internal".into(),
                current_parent_id: Some(col_a.clone()),
            };
            this.handle_tree_drop(&child_drag, TreeDropTarget::Collection(col_b.clone()), cx);
        });
        wait_until(cx1, &app1, &|this| {
            this.store
                .collection(&col_a_child)
                .unwrap()
                .parent_id
                .as_ref()
                == Some(&col_b)
        });

        app1.update_in(cx1, |this, _window, cx| {
            assert_eq!(
                this.store
                    .collection(&col_a_child)
                    .unwrap()
                    .parent_id
                    .as_ref(),
                Some(&col_b)
            );
            let search_rows = this.store.visible_tree_rows("profile");
            assert!(search_rows.iter().any(|r| matches!(
                r,
                crate::model::TreeRow::Request { id, collection_id, .. }
                    if id == &req_id && collection_id.as_ref() == Some(&col_b)
            )));

            // 7. Existing Move to path (move_request / move_collection) moves items back to root.
            this.move_request(req_id.clone(), None, cx);
            this.move_collection(col_a_child.clone(), None, cx);
        });
        wait_until(cx1, &app1, &|this| {
            this.store.requests_meta()[0].collection_id.is_none()
                && this
                    .store
                    .collection(&col_a_child)
                    .unwrap()
                    .parent_id
                    .is_none()
        });

        app1.update_in(cx1, |this, _window, cx| {
            assert_eq!(this.store.requests_meta()[0].collection_id, None);
            assert_eq!(this.store.collection(&col_a_child).unwrap().parent_id, None);

            // Move request into col_b once more to verify SQLite persistence across restart.
            this.move_request(req_id.clone(), Some(col_b.clone()), cx);
            this.expand_collection_for_drag(col_b.clone(), cx);
            assert!(this.store.collection(&col_b).unwrap().is_expanded);
            this.best_effort_flush_on_quit(cx);
        });
        wait_until(cx1, &app1, &|this| {
            this.store.requests_meta()[0].collection_id.as_ref() == Some(&col_b)
        });
        cx1.run_until_parked();
        drop(app1);

        // 8. Reopen SQLite after restart and confirm final structure persisted.
        let s2 = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let meta = s2.load_workspace_metadata().unwrap();
        assert_eq!(
            meta.requests
                .iter()
                .find(|r| r.id == req_id)
                .and_then(|r| r.collection_id.as_ref()),
            Some(&col_b)
        );
        assert_eq!(
            meta.collections
                .iter()
                .find(|c| c.id == col_a_child)
                .and_then(|c| c.parent_id.as_ref()),
            None
        );
        assert!(
            meta.collections
                .iter()
                .find(|c| c.id == col_b)
                .is_some_and(|c| c.is_expanded)
        );

        // 9. SQLite itself rejects moving request or collection to a nonexistent collection (FK).
        let mut s2_mut = s2;
        assert!(
            s2_mut
                .move_request(&req_id, Some(&CollectionId("ghost".into())))
                .is_err()
        );
        assert!(
            s2_mut
                .move_collection(&col_a, Some(&CollectionId("ghost".into())))
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui_kit::test]
    fn async_moves_keep_latest_target_and_preserve_edits_across_flush(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tmp = std::env::temp_dir().join(format!(
            "curlforge_stage713_async_moves_{}",
            uuid::Uuid::new_v4()
        ));
        let db_path = tmp.join("curlforge.sqlite3");
        let secrets = std::sync::Arc::new(crate::model::MockSecretBackend::available());
        let mut storage = SqliteStorage::open_at(&db_path, secrets.clone()).unwrap();

        let col_a = CollectionId("col-a".into());
        let col_b = CollectionId("col-b".into());
        let col_c = CollectionId("col-c".into());
        for (idx, (id, name)) in [
            (col_a.clone(), "Alpha"),
            (col_b.clone(), "Beta"),
            (col_c.clone(), "Gamma"),
        ]
        .into_iter()
        .enumerate()
        {
            storage
                .create_collection(&CollectionMeta {
                    id,
                    parent_id: None,
                    name: name.into(),
                    sort_order: idx as i64,
                    is_expanded: true,
                })
                .unwrap();
        }
        let mut req = RequestTemplate::new(
            RequestId::new(),
            "Move Race Test",
            "curl --url 'https://api.example.com/v1/items'",
        );
        req.collection_id = Some(col_a.clone());
        let req_id = req.id.clone();
        storage.create_request(&req).unwrap();

        let (app, cx1) =
            cx.add_window_view(|w, c| CurlForgeApp::new_for_test_storage(storage, w, c));

        // Rapid A -> B -> C -> A -> C plus unsaved template edit before any ack returns.
        let edited = "curl --url 'https://api.example.com/v1/items?edited=1'";
        app.update_in(cx1, |this, window, cx| {
            this.move_request(req_id.clone(), Some(col_b.clone()), cx);
            this.move_request(req_id.clone(), Some(col_c.clone()), cx);
            this.move_request(req_id.clone(), Some(col_a.clone()), cx);
            this.move_request(req_id.clone(), Some(col_c.clone()), cx);
            this.template_editor.update(cx, |ed, cx| {
                ed.replace_all(edited, window, cx);
            });
            this.store
                .active_request_mut()
                .unwrap()
                .sync_template(edited.to_string());
            let _ = this.record_active_dirty();
            this.best_effort_flush_on_quit(cx);
        });

        for _ in 0..200 {
            cx1.run_until_parked();
            let done = app.read_with(cx1, |this, _| {
                this.pending_request_moves.is_empty()
                    && this.store.requests_meta()[0].collection_id.as_ref() == Some(&col_c)
            });
            if done {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            cx1.executor().advance_clock(Duration::from_millis(15));
        }
        app.read_with(cx1, |this, _| {
            assert_eq!(
                this.store.requests_meta()[0].collection_id.as_ref(),
                Some(&col_c)
            );
            assert!(this.pending_request_moves.is_empty());
        });
        drop(app);

        let reopened = SqliteStorage::open_at(&db_path, secrets).unwrap();
        let (loaded, _) = reopened.load_request(&req_id, false).unwrap();
        assert_eq!(loaded.collection_id.as_ref(), Some(&col_c));
        assert_eq!(loaded.template, edited);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
