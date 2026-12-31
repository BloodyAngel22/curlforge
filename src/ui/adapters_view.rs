//! Интерфейс управления внешними адаптерами (`Adapters`), установки с подтверждением
//! доверия и безопасного удаления управляемого каталога.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement,
    Styled, Task, Window,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
    },
    div,
    prelude::FluentBuilder,
    px,
};

use crate::model::{
    adapter_manager::{
        InstallPreview, InstalledAdapter, default_adapters_dir, discover_adapters,
        inspect_install_source, install_adapter, remove_adapter,
    },
    adapter_protocol::AdapterStatus,
};

use super::app::{ActiveModal, CurlForgeApp};
use super::components::{
    DialogSize, ToastKind, danger_action_button, empty_state, modal_shell, primary_action_button,
    status_badge, toolbar_button,
};
use super::theme::{Metrics, SurfaceColors};

/// Состояние окна списка установленных адаптеров.
pub(super) struct AdaptersModalState {
    pub adapters_dir: Option<PathBuf>,
    pub adapters: Vec<InstalledAdapter>,
    pub expanded_details: Option<String>,
    pub error: Option<String>,
}

/// Состояние окна установки адаптера из локального каталога.
pub(super) struct InstallAdapterModalState {
    pub path_input: Entity<InputState>,
    pub preview: Option<InstallPreview>,
    pub error: Option<String>,
    pub installing: bool,
    pub _task: Option<Task<()>>,
}

impl CurlForgeApp {
    /// Открывает экран управления установленными адаптерами (обнаружение без запуска программ).
    pub(super) fn open_adapters_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_focus_before_overlay(window, cx);
        let (adapters_dir, adapters, error) = match default_adapters_dir() {
            Ok(dir) => {
                let list = discover_adapters(&dir);
                (Some(dir), list, None)
            }
            Err(err) => (None, Vec::new(), Some(err.to_string())),
        };
        self.installed_adapter_count = adapters.len();
        self.modal = Some(ActiveModal::Adapters(AdaptersModalState {
            adapters_dir,
            adapters,
            expanded_details: None,
            error,
        }));
        self.modal_focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Повторно сканирует управляемый каталог адаптеров по явному запросу пользователя.
    pub(super) fn refresh_adapters_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(ActiveModal::Adapters(state)) = &mut self.modal {
            match default_adapters_dir() {
                Ok(dir) => {
                    state.adapters = discover_adapters(&dir);
                    self.installed_adapter_count = state.adapters.len();
                    state.adapters_dir = Some(dir);
                    state.error = None;
                }
                Err(err) => {
                    state.adapters.clear();
                    self.installed_adapter_count = 0;
                    state.error = Some(err.to_string());
                }
            }
            cx.notify();
        }
    }

    /// Переключает показ технических сведений для выбранного адаптера.
    pub(super) fn toggle_adapter_details(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(ActiveModal::Adapters(state)) = &mut self.modal {
            if state.expanded_details.as_deref() == Some(id.as_str()) {
                state.expanded_details = None;
            } else {
                state.expanded_details = Some(id);
            }
            cx.notify();
        }
    }

    /// Открывает управляемый каталог адаптеров в системном файловом менеджере.
    pub(super) fn open_adapters_folder(&mut self, cx: &mut Context<Self>) {
        let dir = match default_adapters_dir() {
            Ok(d) => d,
            Err(err) => {
                self.show_toast(ToastKind::Error, err.to_string(), cx);
                return;
            }
        };
        if !dir.exists()
            && let Err(err) = std::fs::create_dir_all(&dir)
        {
            self.show_toast(
                ToastKind::Error,
                format!("Cannot create adapters directory: {err}"),
                cx,
            );
            return;
        }
        cx.open_with_system(&dir);
    }

    /// Открывает диалог установки адаптера из локального каталога или `adapter.json`.
    pub(super) fn open_install_adapter_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_focus_before_overlay(window, cx);
        let path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/path/to/adapter-directory or adapter.json")
        });
        path_input.update(cx, |s, cx| s.focus(window, cx));
        self.modal = Some(ActiveModal::InstallAdapter(InstallAdapterModalState {
            path_input,
            preview: None,
            error: None,
            installing: false,
            _task: None,
        }));
        cx.notify();
    }

    /// Запускает нативный диалог выбора каталога или файла `adapter.json`.
    pub(super) fn browse_adapter_source(
        &mut self,
        pick_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: pick_file,
            directories: !pick_file,
            multiple: false,
            prompt: Some(SharedString::from(if pick_file {
                "Select adapter.json"
            } else {
                "Select adapter folder"
            })),
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(chosen) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |app, window, cx| {
                if let Some(ActiveModal::InstallAdapter(state)) = &mut app.modal {
                    let text = chosen.to_string_lossy().to_string();
                    state
                        .path_input
                        .update(cx, |s, cx| s.set_value(text, window, cx));
                    app.inspect_install_adapter_input(cx);
                }
            });
        });
        if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
            state._task = Some(task);
        }
    }

    /// Проверяет манифест и файлы указанного каталога без запуска программы адаптера.
    pub(super) fn inspect_install_adapter_input(&mut self, cx: &mut Context<Self>) {
        let raw_path = match &self.modal {
            Some(ActiveModal::InstallAdapter(state)) => {
                state.path_input.read(cx).value().trim().to_string()
            }
            _ => return,
        };
        if raw_path.is_empty() {
            if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
                state.preview = None;
                state.error =
                    Some("Enter a path to an adapter folder or adapter.json.".to_string());
                cx.notify();
            }
            return;
        }
        let adapters_dir = match default_adapters_dir() {
            Ok(d) => d,
            Err(err) => {
                if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
                    state.preview = None;
                    state.error = Some(err.to_string());
                    cx.notify();
                }
                return;
            }
        };
        let source = PathBuf::from(&raw_path);
        match inspect_install_source(&source, &adapters_dir) {
            Ok(preview) => {
                if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
                    state.preview = Some(preview);
                    state.error = None;
                    cx.notify();
                }
            }
            Err(err) => {
                if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
                    state.preview = None;
                    state.error = Some(err.to_string());
                    cx.notify();
                }
            }
        }
    }

    /// Копирует проверенный адаптер в управляемый каталог после явного подтверждения пользователя.
    pub(super) fn confirm_install_adapter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (source_dir, replace_existing) = match &mut self.modal {
            Some(ActiveModal::InstallAdapter(state)) => {
                if state.installing {
                    return;
                }
                let Some(preview) = state.preview.as_ref() else {
                    self.inspect_install_adapter_input(cx);
                    return;
                };
                state.installing = true;
                state.error = None;
                (
                    preview.source_dir.clone(),
                    preview.existing_version.is_some(),
                )
            }
            _ => return,
        };
        let adapters_dir = match default_adapters_dir() {
            Ok(d) => d,
            Err(err) => {
                if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
                    state.installing = false;
                    state.error = Some(err.to_string());
                }
                cx.notify();
                return;
            }
        };
        cx.notify();

        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("curlforge-adapter-install".into())
            .spawn(move || {
                let res = install_adapter(&source_dir, &adapters_dir, replace_existing);
                let _ = tx.send(res);
            })
            .expect("spawn adapter install thread");

        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(Ok(installed)) => {
                        let _ = this.update_in(cx, |app, window, cx| {
                            if !matches!(app.modal, Some(ActiveModal::InstallAdapter(_))) {
                                return;
                            }
                            let name = installed.display_name().to_string();
                            app.open_adapters_modal(window, cx);
                            app.show_toast(
                                ToastKind::Success,
                                format!("Adapter '{name}' installed."),
                                cx,
                            );
                        });
                        break;
                    }
                    Ok(Err(err)) => {
                        let _ = this.update_in(cx, |app, _, cx| {
                            if let Some(ActiveModal::InstallAdapter(state)) = &mut app.modal {
                                state.installing = false;
                                state.error = Some(err.to_string());
                                cx.notify();
                            }
                        });
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update_in(cx, |app, _, cx| {
                            if let Some(ActiveModal::InstallAdapter(state)) = &mut app.modal {
                                state.installing = false;
                                state.error =
                                    Some("Installation stopped unexpectedly.".to_string());
                                cx.notify();
                            }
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
        if let Some(ActiveModal::InstallAdapter(state)) = &mut self.modal {
            state._task = Some(task);
        }
    }

    /// Открывает подтверждение удаления адаптера (без удаления импортированных запросов).
    pub(super) fn open_confirm_remove_adapter(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modal = Some(ActiveModal::ConfirmRemoveAdapter { id, name });
        self.modal_focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Удаляет управляемый каталог адаптера и возвращает пользователя к списку `Adapters`.
    pub(super) fn confirm_remove_adapter(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = match default_adapters_dir() {
            Ok(d) => d,
            Err(err) => {
                self.show_toast(ToastKind::Error, err.to_string(), cx);
                return;
            }
        };
        match remove_adapter(&dir, &id) {
            Ok(()) => {
                self.open_adapters_modal(window, cx);
                self.show_toast(
                    ToastKind::Success,
                    format!("Adapter '{name}' removed. Previously imported requests were kept."),
                    cx,
                );
            }
            Err(err) => {
                self.open_adapters_modal(window, cx);
                self.show_toast(
                    ToastKind::Error,
                    format!("Could not remove adapter '{name}': {err}"),
                    cx,
                );
            }
        }
    }
}

/// Рендерит модальное окно управления установленными адаптерами.
pub(super) fn render_adapters_modal(
    state: &AdaptersModalState,
    focus_handle: &FocusHandle,
    viewport_w: f32,
    colors: &SurfaceColors,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let dir_label = state
        .adapters_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Unavailable".to_string());

    let content = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(Metrics::FONT_CAPTION))
                        .text_color(colors.text_muted)
                        .truncate()
                        .child(format!("Directory: {dir_label}")),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(Metrics::SPACE_1))
                        .child(
                            toolbar_button(
                                "adapters-refresh-btn",
                                LucideIcon::RotateCw,
                                "Refresh",
                                "Rescan installed adapters directory",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_adapters_modal(cx);
                            })),
                        )
                        .child(
                            toolbar_button(
                                "adapters-open-folder-btn",
                                LucideIcon::FolderOpen,
                                "Open folder",
                                "Open managed adapters folder",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_adapters_folder(cx);
                            })),
                        ),
                ),
        )
        .when_some(state.error.as_ref(), |el, err| {
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .p(px(Metrics::SPACE_2))
                    .rounded(px(Metrics::RADIUS_MD))
                    .bg(colors.danger_bg)
                    .border_1()
                    .border_color(colors.danger_border)
                    .text_size(px(Metrics::FONT_SECONDARY))
                    .text_color(colors.danger)
                    .child(err.clone()),
            )
        })
        .child(if state.adapters.is_empty() {
            div()
                .py(px(Metrics::SPACE_6))
                .child(
                    empty_state(
                        LucideIcon::Puzzle,
                        "No adapters installed",
                        "Install a local adapter directory containing adapter.json to convert external configs into cURL templates.",
                        colors,
                    )
                    .child(
                        div()
                            .pt(px(Metrics::SPACE_2))
                            .child(
                                primary_action_button(
                                    "adapters-empty-install-btn",
                                    IconName::Plus,
                                    "Install adapter",
                                    "Install an adapter from a local folder",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_install_adapter_modal(window, cx);
                                })),
                            ),
                    ),
                )
                .into_any_element()
        } else {
            let mut list = div()
                .id("adapters-list-scroll")
                .flex_1()
                .min_h_0()
                .max_h(px(460.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(Metrics::SPACE_2));

            for adapter in &state.adapters {
                let id_str = adapter.id.clone();
                let display_name = adapter.display_name().to_string();
                let (badge_color, badge_icon) = match &adapter.status {
                    AdapterStatus::Ready => (colors.success, Some(LucideIcon::Check)),
                    AdapterStatus::UnsupportedProtocol { .. } => {
                        (colors.warning, Some(LucideIcon::ShieldAlert))
                    }
                    AdapterStatus::InvalidManifest(_)
                    | AdapterStatus::ExecutableMissing(_)
                    | AdapterStatus::NotExecutable(_) => (colors.danger, Some(LucideIcon::Ban)),
                };
                let is_ready = adapter.is_ready();
                let expanded = state.expanded_details.as_deref() == Some(id_str.as_str());
                let meta_line = match &adapter.manifest {
                    Some(m) => format!(
                        "id: {}  ·  v{}  ·  protocol v{}",
                        m.id, m.version, m.protocol_version
                    ),
                    None => format!("directory: {}", adapter.id),
                };
                let id_for_import = id_str.clone();
                let id_for_details = id_str.clone();
                let id_for_remove = id_str.clone();
                let name_for_remove = display_name.clone();

                list = list.child(
                    div()
                        .p(px(Metrics::SPACE_3))
                        .rounded(px(Metrics::RADIUS_LG))
                        .bg(colors.app_bg)
                        .border_1()
                        .border_color(colors.separator)
                        .flex()
                        .flex_col()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(Metrics::SPACE_2))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(Metrics::SPACE_2))
                                        .child(
                                            div()
                                                .text_size(px(Metrics::FONT_BODY))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors.text_primary)
                                                .truncate()
                                                .child(display_name),
                                        )
                                        .child(status_badge(
                                            adapter.status.label(),
                                            badge_color,
                                            badge_icon,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(Metrics::SPACE_1))
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "adapter-import-{id_str}"
                                            )))
                                            .primary()
                                            .h(px(Metrics::CONTROL_H))
                                            .px(px(10.0))
                                            .disabled(!is_ready)
                                            .label("Use adapter")
                                            .tooltip("Open Import request with this adapter pre-selected")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_import_modal(
                                                    None,
                                                    Some(id_for_import.clone()),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "adapter-remove-{id_str}"
                                            )))
                                            .ghost()
                                            .h(px(Metrics::CONTROL_H))
                                            .px(px(10.0))
                                            .icon(LucideIcon::Trash)
                                            .tooltip("Remove adapter")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_confirm_remove_adapter(
                                                    id_for_remove.clone(),
                                                    name_for_remove.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                        ),
                                ),
                        )
                        .when_some(
                            adapter
                                .manifest
                                .as_ref()
                                .and_then(|m| m.description.clone()),
                            |el, desc| {
                                el.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors.text_secondary)
                                        .child(desc),
                                )
                            },
                        )
                        .when_some(adapter.status.detail(), |el, reason| {
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(badge_color)
                                    .child(reason),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(Metrics::SPACE_2))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_CAPTION))
                                        .text_color(colors.text_muted)
                                        .child(meta_line),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "adapter-details-{id_str}"
                                    )))
                                    .ghost()
                                    .h(px(Metrics::CONTROL_H))
                                    .px(px(8.0))
                                    .label(if expanded {
                                        "Hide details"
                                    } else {
                                        "Details"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_adapter_details(id_for_details.clone(), cx);
                                    })),
                                ),
                        )
                        .when(expanded, |el| {
                            let cmd_text = adapter
                                .manifest
                                .as_ref()
                                .map(|m| {
                                    if m.args.is_empty() {
                                        m.command.clone()
                                    } else {
                                        format!("{} {}", m.command, m.args.join(" "))
                                    }
                                })
                                .unwrap_or_else(|| "—".to_string());
                            let formats = adapter
                                .manifest
                                .as_ref()
                                .filter(|m| !m.input_formats.is_empty())
                                .map(|m| m.input_formats.join(", "))
                                .unwrap_or_else(|| "text (any)".to_string());
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .pt(px(Metrics::SPACE_2))
                                    .border_t_1()
                                    .border_color(colors.separator)
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(colors.text_muted)
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .child(format!("Path: {}", adapter.dir_path.display())),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .child(format!("Command: {cmd_text}")),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .child(format!("Input formats: {formats}")),
                                    ),
                            )
                        }),
                );
            }
            list.into_any_element()
        });

    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(Metrics::FONT_CAPTION))
                .text_color(colors.text_muted)
                .child("Adapters run only when you start an import."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .child(
                    primary_action_button(
                        "adapters-install-btn",
                        IconName::Plus,
                        "Install adapter",
                        "Install a local adapter directory",
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_install_adapter_modal(window, cx);
                    })),
                )
                .child(
                    Button::new("adapters-close-btn")
                        .ghost()
                        .h(px(Metrics::PRIMARY_BTN_H))
                        .px(px(14.0))
                        .label("Close")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_modal(window, cx);
                        })),
                ),
        );

    modal_shell(
        "adapters-modal",
        focus_handle,
        DialogSize::Medium
            .width_for(viewport_w)
            .max(760.0_f32.min((viewport_w - 32.0).max(320.0))),
        "Adapters",
        Some(LucideIcon::Puzzle),
        colors.accent_text,
        colors,
        cx.listener(|this, _, window, cx| {
            this.close_modal(window, cx);
        }),
        content,
        footer,
    )
}

/// Рендерит модальное окно установки адаптера с явным предупреждением о доверенном коде.
pub(super) fn render_install_adapter_modal(
    state: &InstallAdapterModalState,
    focus_handle: &FocusHandle,
    viewport_w: f32,
    colors: &SurfaceColors,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let preview = state.preview.as_ref();
    let is_replace = preview.is_some_and(|p| p.existing_version.is_some());

    let content = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_secondary)
                .child("Choose a local adapter folder containing adapter.json and its executable."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .child(div().flex_1().min_w_0().child(Input::new(&state.path_input)))
                .child(
                    Button::new("install-inspect-btn")
                        .ghost()
                        .h(px(Metrics::INPUT_H))
                        .px(px(12.0))
                        .label("Inspect")
                        .disabled(state.installing)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.inspect_install_adapter_input(cx);
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .child(
                    toolbar_button(
                        "install-browse-dir-btn",
                        LucideIcon::FolderOpen,
                        "Browse folder…",
                        "Pick an adapter directory",
                    )
                    .disabled(state.installing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_adapter_source(false, window, cx);
                    })),
                )
                .child(
                    toolbar_button(
                        "install-browse-file-btn",
                        IconName::FileText,
                        "Browse adapter.json…",
                        "Pick an adapter.json manifest file",
                    )
                    .disabled(state.installing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_adapter_source(true, window, cx);
                    })),
                ),
        )
        .when_some(state.error.as_ref(), |el, err| {
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .p(px(Metrics::SPACE_3))
                    .rounded(px(Metrics::RADIUS_MD))
                    .bg(colors.danger_bg)
                    .border_1()
                    .border_color(colors.danger_border)
                    .text_size(px(Metrics::FONT_SECONDARY))
                    .text_color(colors.danger)
                    .child(err.clone()),
            )
        })
        .when_some(preview, |el, prev| {
            let m = &prev.manifest;
            let formats = if m.input_formats.is_empty() {
                "text (any)".to_string()
            } else {
                m.input_formats.join(", ")
            };
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .p(px(Metrics::SPACE_3))
                    .rounded(px(Metrics::RADIUS_LG))
                    .bg(colors.app_bg)
                    .border_1()
                    .border_color(colors.separator)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(Metrics::FONT_BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.text_primary)
                                    .truncate()
                                    .child(m.name.clone()),
                            )
                            .child(status_badge(
                                format!("v{}", m.version),
                                colors.accent_text,
                                None,
                            ))
                            .child(status_badge(
                                format!("protocol v{}", m.protocol_version),
                                colors.success,
                                Some(LucideIcon::Check),
                            )),
                    )
                    .when_some(m.description.clone(), |inner, desc| {
                        inner.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .text_color(colors.text_secondary)
                                .child(desc),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_muted)
                            .child(format!(
                                "id: {}  ·  command: {}  ·  formats: {}",
                                m.id, m.command, formats
                            )),
                    )
                    .when_some(prev.existing_version.clone(), |inner, old_ver| {
                        inner.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pt(px(4.0))
                                .text_size(px(Metrics::FONT_CAPTION))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.warning)
                                .child(format!(
                                    "Adapter '{}' v{old_ver} is already installed. Installing will replace it with v{}.",
                                    m.id, m.version
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p(px(Metrics::SPACE_3))
                    .rounded(px(Metrics::RADIUS_MD))
                    .bg(colors.warning_bg)
                    .border_1()
                    .border_color(colors.warning_border)
                    .flex()
                    .items_start()
                    .gap(px(Metrics::SPACE_2))
                    .child(
                        Icon::new(LucideIcon::ShieldAlert)
                            .size(px(16.0))
                            .mt(px(2.0))
                            .flex_none()
                            .text_color(colors.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .line_height(px(17.0))
                            .text_color(colors.text_primary)
                            .child("Trust warning: Adapters are trusted local programs, not sandboxed. When run, an adapter can access files, network, and other resources available to your user account. Installation does not execute the adapter."),
                    ),
            )
        });

    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(Metrics::SPACE_2))
        .child(
            Button::new("install-cancel-btn")
                .ghost()
                .h(px(Metrics::PRIMARY_BTN_H))
                .px(px(14.0))
                .label("Cancel")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_adapters_modal(window, cx);
                })),
        )
        .child(
            primary_action_button(
                "install-confirm-btn",
                LucideIcon::Download,
                if state.installing {
                    "Installing…"
                } else if is_replace {
                    "Replace adapter"
                } else {
                    "Install adapter"
                },
                "Copy verified adapter into CurlForge's managed folder",
            )
            .disabled(preview.is_none() || state.installing)
            .on_click(cx.listener(|this, _, window, cx| {
                this.confirm_install_adapter(window, cx);
            })),
        );

    modal_shell(
        "install-adapter-modal",
        focus_handle,
        DialogSize::Medium.width_for(viewport_w),
        "Install adapter",
        Some(LucideIcon::Download),
        colors.accent_text,
        colors,
        cx.listener(|this, _, window, cx| {
            this.open_adapters_modal(window, cx);
        }),
        content,
        footer,
    )
}

/// Рендерит диалог подтверждения удаления адаптера (без подтверждения по `Enter`).
pub(super) fn render_confirm_remove_adapter_modal(
    id: &str,
    name: &str,
    focus_handle: &FocusHandle,
    colors: &SurfaceColors,
    cx: &mut Context<CurlForgeApp>,
) -> AnyElement {
    let id_clone = id.to_string();
    let name_clone = name.to_string();

    let content = div()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_2))
        .child(
            div()
                .text_size(px(Metrics::FONT_BODY))
                .text_color(colors.text_primary)
                .child(format!("Remove adapter '{name}' ({id})?")),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_secondary)
                .child("Only the managed adapter directory will be deleted. Previously imported requests, profiles, history, and secrets will not be affected."),
        );

    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(Metrics::SPACE_2))
        .child(
            Button::new("remove-adapter-cancel-btn")
                .ghost()
                .h(px(Metrics::PRIMARY_BTN_H))
                .px(px(14.0))
                .label("Cancel")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_adapters_modal(window, cx);
                })),
        )
        .child(
            danger_action_button(
                "remove-adapter-confirm-btn",
                LucideIcon::Trash,
                "Remove adapter",
                "Delete the managed adapter directory",
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_remove_adapter(id_clone.clone(), name_clone.clone(), window, cx);
            })),
        );

    modal_shell(
        "confirm-remove-adapter-modal",
        focus_handle,
        500.0,
        "Remove adapter",
        Some(LucideIcon::Trash),
        colors.danger,
        colors,
        cx.listener(|this, _, window, cx| {
            this.open_adapters_modal(window, cx);
        }),
        content,
        footer,
    )
}
