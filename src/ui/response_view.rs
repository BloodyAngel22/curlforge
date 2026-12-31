//! Панель ответа HTTP (`Response`) с режимами `Pretty`, `Tree`, `Raw` и `Headers`.
//!
//! Форматирование больших JSON/XML и построение дерева выполняются в фоновом потоке
//! по требованию (лениво), кешируются по поколению ответа (`response_gen`) и не пересчитываются
//! при обычных перерисовках интерфейса.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
    assets::IconName as LucideIcon,
    component::{
        Disableable, Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState},
    },
    div,
    prelude::FluentBuilder,
    px, uniform_list,
};

use crate::model::{
    BodyFormat, ExecutionError, ExecutionErrorKind, HttpResponse, RequestId, ResponseTree,
    TreeValueKind, format_byte_size, format_duration_display, parse_json_doc, parse_xml,
    pretty_print_json_with_info, pretty_print_xml,
};

use super::components::{
    empty_state, icon_button_d, loading_state, segmented_tab_d, status_badge, warning_banner,
};
use super::response_highlighter::response_highlighter_factory;
use super::theme::{DensityMetrics, Metrics, SurfaceColors, active_syntax_palette};

/// Четыре режима отображения ответа в нижней / правой панели.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseViewMode {
    Pretty,
    Tree,
    Raw,
    Headers,
}

/// Подготовленное содержимое вкладки `Pretty`.
#[derive(Debug, Clone)]
pub struct PrettyPayload {
    pub text: String,
    pub language: &'static str,
    /// Пояснение, если заявленный Content-Type не совпал с фактическим содержимым.
    pub warning: Option<String>,
}

/// Состояние ленивого дерева для вкладки `Tree`.
#[derive(Debug, Clone, Default)]
pub enum TreeState {
    #[default]
    NotBuilt,
    Building,
    Ready(ResponseTree),
    Unsupported(String),
}

/// Состояние ленивого форматирования для вкладки `Pretty`.
#[derive(Debug, Clone, Default)]
pub enum PrettyState {
    #[default]
    NotBuilt,
    Building,
    Ready(PrettyPayload),
}

/// Результаты последнего выполнения для конкретного запроса (хранятся только в памяти).
#[derive(Debug, Default)]
pub struct RequestResponseSlot {
    pub response: Option<Arc<HttpResponse>>,
    pub response_gen: u64,
    pub last_error: Option<ExecutionError>,
    pub pretty: PrettyState,
    pub tree: TreeState,
}

impl RequestResponseSlot {
    /// Сохраняет новый полученный HTTP-ответ и сбрасывает кеши представлений.
    pub fn set_response(&mut self, resp: HttpResponse) {
        self.response_gen = self.response_gen.wrapping_add(1);
        self.response = Some(Arc::new(resp));
        self.last_error = None;
        self.pretty = PrettyState::NotBuilt;
        self.tree = TreeState::NotBuilt;
    }

    /// Сохраняет новую ошибку, не уничтожая предыдущий успешно полученный ответ.
    pub fn set_error(&mut self, err: ExecutionError) {
        self.last_error = Some(err);
    }

    /// Очищает ошибку перед новым запуском.
    pub fn clear_error(&mut self) {
        self.last_error = None;
    }

    /// Проверяет, имеет ли узел дерева дочерние элементы (для раскрытия/сворачивания).
    pub fn tree_has_expandable(&self, node_id: usize) -> bool {
        matches!(&self.tree, TreeState::Ready(tree) if tree.visible_rows().iter().any(|r| r.node_id == node_id && r.expandable))
    }
}

/// Состояние UI-компонентов панели Response, общее для окна (синхронизируется при смене запроса).
pub struct ResponsePanelUi {
    pub mode: ResponseViewMode,
    pub pretty_editor: Entity<EditorState>,
    pub raw_editor: Entity<EditorState>,
    pub tree_scroll: UniformListScrollHandle,
    /// Пара `(request_id, response_gen, язык)` для исключения лишних `set_value`.
    synced_pretty_key: Option<(RequestId, u64, &'static str)>,
    synced_raw_key: Option<(RequestId, u64)>,
}

impl ResponsePanelUi {
    /// Создаёт read-only редакторы `Pretty` и `Raw` с ленивой подсветкой.
    pub fn new(window: &mut Window, cx: &mut Context<super::app::CurlForgeApp>) -> Self {
        let pretty_editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .folding(false)
                .searchable(true)
                .soft_wrap(true);
            state.set_highlighter_factory(response_highlighter_factory(), cx);
            state.set_highlighter("json", cx);
            state
        });
        let raw_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .folding(false)
                .searchable(true)
                .soft_wrap(true)
        });
        Self {
            mode: ResponseViewMode::Pretty,
            pretty_editor,
            raw_editor,
            tree_scroll: UniformListScrollHandle::new(),
            synced_pretty_key: None,
            synced_raw_key: None,
        }
    }

    /// Сбрасывает синхронизированные ключи при переключении запроса.
    pub fn invalidate_sync(&mut self) {
        self.synced_pretty_key = None;
        self.synced_raw_key = None;
    }

    /// Поддерживает текст `pretty_editor` актуальным без пересоздания при каждом кадре.
    pub fn sync_pretty_editor(
        &mut self,
        request_id: RequestId,
        response_gen: u64,
        payload: &PrettyPayload,
        window: &mut Window,
        cx: &mut Context<super::app::CurlForgeApp>,
    ) {
        let key = (request_id, response_gen, payload.language);
        if self.synced_pretty_key.as_ref() == Some(&key) {
            return;
        }
        let text = payload.text.clone();
        let lang = payload.language;
        self.pretty_editor.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_highlighter(lang, cx);
        });
        self.synced_pretty_key = Some(key);
    }

    /// Поддерживает текст `raw_editor` актуальным без пересоздания при каждом кадре.
    pub fn sync_raw_editor(
        &mut self,
        request_id: RequestId,
        response_gen: u64,
        raw_text: &str,
        window: &mut Window,
        cx: &mut Context<super::app::CurlForgeApp>,
    ) {
        let key = (request_id, response_gen);
        if self.synced_raw_key.as_ref() == Some(&key) {
            return;
        }
        let text = raw_text.to_string();
        self.raw_editor.update(cx, |state, cx| {
            state.set_value(text, window, cx);
        });
        self.synced_raw_key = Some(key);
    }
}

/// Строит форматированный `PrettyPayload` (JSON / XML / Text) в фоновом потоке.
pub fn build_pretty_payload(resp: &HttpResponse) -> PrettyPayload {
    let Some(text) = resp.body_as_utf8() else {
        return PrettyPayload {
            text: String::new(),
            language: "text",
            warning: None,
        };
    };
    match resp.format {
        BodyFormat::Empty => PrettyPayload {
            text: String::new(),
            language: "text",
            warning: None,
        },
        BodyFormat::Binary => PrettyPayload {
            text: String::new(),
            language: "text",
            warning: None,
        },
        BodyFormat::Json => match pretty_print_json_with_info(text) {
            Ok((formatted, has_dups)) => PrettyPayload {
                text: formatted,
                language: "json",
                warning: has_dups.then(|| {
                    "This JSON contains duplicate object keys. All entries are preserved in order; check Raw view if exact original formatting matters.".to_string()
                }),
            },
            Err(err) => PrettyPayload {
                text: text.to_string(),
                language: "text",
                warning: Some(format!(
                    "Content-Type indicates JSON, but body could not be parsed ({} at offset {}). Showing original text.",
                    err.message, err.offset
                )),
            },
        },
        BodyFormat::Xml => match pretty_print_xml(text) {
            Ok(formatted) => PrettyPayload {
                text: formatted,
                language: "xml",
                warning: None,
            },
            Err(err) => PrettyPayload {
                text: text.to_string(),
                language: "text",
                warning: Some(format!(
                    "Content-Type indicates XML, but body could not be parsed ({} at offset {}). Showing original text.",
                    err.message, err.offset
                )),
            },
        },
        BodyFormat::Text => PrettyPayload {
            text: text.to_string(),
            language: "text",
            warning: None,
        },
    }
}

/// Строит ленивое дерево `TreeState` для JSON / XML в фоновом потоке.
pub fn build_tree_state(resp: &HttpResponse) -> TreeState {
    match resp.format {
        BodyFormat::Empty => TreeState::Unsupported("Response body is empty.".to_string()),
        BodyFormat::Binary => {
            TreeState::Unsupported("Binary response cannot be displayed as a tree.".to_string())
        }
        BodyFormat::Text => TreeState::Unsupported(
            "Tree view is available for valid JSON and XML responses.".to_string(),
        ),
        BodyFormat::Json => {
            let Some(text) = resp.body_as_utf8() else {
                return TreeState::Unsupported("Response is not valid UTF-8.".to_string());
            };
            match parse_json_doc(text) {
                Ok(doc) => TreeState::Ready(ResponseTree::from_json(&doc.value)),
                Err(err) => TreeState::Unsupported(format!(
                    "Invalid JSON ({} at offset {}). Check Raw or Pretty view.",
                    err.message, err.offset
                )),
            }
        }
        BodyFormat::Xml => {
            let Some(text) = resp.body_as_utf8() else {
                return TreeState::Unsupported("Response is not valid UTF-8.".to_string());
            };
            match parse_xml(text) {
                Ok(nodes) => TreeState::Ready(ResponseTree::from_xml(&nodes)),
                Err(err) => TreeState::Unsupported(format!(
                    "Invalid XML ({} at offset {}). Check Raw or Pretty view.",
                    err.message, err.offset
                )),
            }
        }
    }
}

/// Контекст, необходимый для рендера панели Response.
pub struct ResponseRenderInput<'a> {
    pub colors: &'a SurfaceColors,
    pub density: &'a DensityMetrics,
    pub active_request_id: RequestId,
    pub is_running_this_request: bool,
    pub running_elapsed: Option<Duration>,
    pub slot: Option<&'a RequestResponseSlot>,
    pub ui: &'a ResponsePanelUi,
    pub history_count: usize,
}

/// Отрисовывает панель Response целиком, сохраняя компоновку Stage 1.
pub fn render_response_panel(
    input: ResponseRenderInput<'_>,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement + use<> {
    let colors = input.colors;
    let dm = input.density;
    let mode = input.ui.mode;
    let resp = input.slot.and_then(|s| s.response.as_ref());
    let last_error = input.slot.and_then(|s| s.last_error.as_ref());
    let has_response = resp.is_some();

    let status_meta = resp.map(|r| {
        let color = status_color(r.status_code, colors);
        (
            r.status_label(),
            color,
            format_duration_display(r.elapsed),
            format_byte_size(r.body_size),
            r.num_redirects,
            r.diagnostics.clone(),
        )
    });

    let can_copy_body = resp.is_some_and(|r| r.body_as_utf8().is_some() && !r.body.is_empty());
    let can_search = matches!(mode, ResponseViewMode::Pretty | ResponseViewMode::Raw)
        && resp.is_some_and(|r| r.body_as_utf8().is_some() && !r.body.is_empty());

    let content: gpui_kit::AnyElement = if let Some(resp_arc) = resp {
        match mode {
            ResponseViewMode::Pretty => render_pretty_body(colors, resp_arc, input.slot, input.ui),
            ResponseViewMode::Tree => render_tree_body(
                colors,
                dm,
                input.active_request_id,
                input.slot,
                input.ui,
                cx,
            ),
            ResponseViewMode::Raw => render_raw_body(colors, resp_arc, input.ui),
            ResponseViewMode::Headers => render_headers_body(colors, dm, resp_arc, cx),
        }
    } else if input.is_running_this_request {
        render_loading_empty(colors, input.running_elapsed.unwrap_or_default(), cx)
    } else if last_error.is_some() {
        div()
            .flex_1()
            .p(px(16.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(dm.font_caption))
                    .text_color(colors.text_muted)
                    .child("No previous HTTP response to display."),
            )
            .into_any_element()
    } else {
        render_idle_empty(colors)
    };

    div()
        .size_full()
        .bg(colors.app_bg)
        .flex()
        .flex_col()
        // Верхняя строка: переключатель Response | History, статус/время/размер, вкладки и действия.
        .child(
            div()
                .h(px(dm.panel_header_h))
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
                        .gap(px(dm.gap_md))
                        .min_w_0()
                        .child(super::history_view::render_pane_mode_toggle(
                            colors,
                            dm,
                            super::history_view::ResponsePaneMode::Response,
                            input.history_count,
                            cx,
                        ))
                        .when_some(
                            status_meta.clone(),
                            |el, (label, color, time, size, redir, _)| {
                                el.child(status_badge(label, color, None))
                                    .child(
                                        div()
                                            .text_size(px(Metrics::FONT_SECONDARY))
                                            .text_color(colors.text_secondary)
                                            .child(time),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(Metrics::FONT_SECONDARY))
                                            .text_color(colors.text_muted)
                                            .child(size),
                                    )
                                    .when(redir > 0, |e| {
                                        e.child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(Metrics::RADIUS_SM))
                                                .bg(colors.elevated_bg)
                                                .text_size(px(Metrics::FONT_CAPTION))
                                                .text_color(colors.text_secondary)
                                                .child(format!(
                                                    "{redir} {}",
                                                    if redir == 1 { "redirect" } else { "redirects" }
                                                )),
                                        )
                                    })
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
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
                                .child(mode_tab(
                                    "resp-tab-pretty",
                                    "Pretty",
                                    ResponseViewMode::Pretty,
                                    mode,
                                    colors,
                                    dm,
                                    cx,
                                ))
                                .child(mode_tab(
                                    "resp-tab-tree",
                                    "Tree",
                                    ResponseViewMode::Tree,
                                    mode,
                                    colors,
                                    dm,
                                    cx,
                                ))
                                .child(mode_tab(
                                    "resp-tab-raw",
                                    "Raw",
                                    ResponseViewMode::Raw,
                                    mode,
                                    colors,
                                    dm,
                                    cx,
                                ))
                                .child(mode_tab(
                                    "resp-tab-headers",
                                    "Headers",
                                    ResponseViewMode::Headers,
                                    mode,
                                    colors,
                                    dm,
                                    cx,
                                )),
                        )
                        .when(has_response, |el| {
                            el.child(
                                icon_button_d(
                                    "resp-find-btn",
                                    IconName::Search,
                                    "Find in response (Ctrl+F)",
                                    dm,
                                )
                                .disabled(!can_search)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_response_search(window, cx);
                                })),
                            )
                            .child(
                                icon_button_d(
                                    "resp-copy-btn",
                                    IconName::Copy,
                                    match mode {
                                        ResponseViewMode::Headers => "Copy all headers",
                                        ResponseViewMode::Pretty => "Copy pretty body",
                                        _ => "Copy raw body",
                                    },
                                    dm,
                                )
                                .disabled(!can_copy_body && mode != ResponseViewMode::Headers)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_active_response(cx);
                                })),
                            )
                        }),
                ),
        )
        // Полоска активного выполнения (не скрывает предыдущий ответ).
        .when(input.is_running_this_request && has_response, |el| {
            let elapsed_str = format_duration_display(input.running_elapsed.unwrap_or_default());
            el.child(
                div()
                    .px(px(Metrics::SPACE_3))
                    .py(px(6.0))
                    .bg(colors.accent_soft)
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
                                Icon::new(LucideIcon::LoaderCircle)
                                    .size(px(Metrics::ICON_SM))
                                    .text_color(colors.accent_text),
                            )
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_SECONDARY))
                                    .text_color(colors.text_primary)
                                    .child(format!(
                                        "Sending request… ({elapsed_str}). Previous response shown below."
                                    )),
                            ),
                    )
                    .child(
                        Button::new("resp-banner-cancel")
                            .danger()
                            .h(px(Metrics::CONTROL_H))
                            .icon(LucideIcon::Square)
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_active_request(cx);
                            })),
                    ),
            )
        })
        // Баннер ошибки нового выполнения (отдельно от предыдущего успешного ответа).
        .when_some(last_error.cloned(), |el, err| {
            let is_cancel = err.kind == ExecutionErrorKind::Cancelled;
            let banner_bg = if is_cancel {
                colors.warning_bg
            } else {
                colors.danger_bg
            };
            let banner_border = if is_cancel {
                colors.warning_border
            } else {
                colors.danger_border
            };
            let accent = if is_cancel {
                colors.warning
            } else {
                colors.danger
            };
            el.child(
                div()
                    .id("response-error-banner")
                    .px(px(Metrics::SPACE_3))
                    .py(px(Metrics::SPACE_2))
                    .bg(banner_bg)
                    .border_b_1()
                    .border_color(banner_border)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(Metrics::SPACE_2))
                                    .child(
                                        if is_cancel {
                                            Icon::new(LucideIcon::Ban)
                                        } else {
                                            Icon::new(IconName::CircleAlert)
                                        }
                                        .size(px(Metrics::ICON_SM))
                                        .text_color(accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(Metrics::FONT_SECONDARY))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(accent)
                                            .child(err.kind.title()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_CAPTION))
                                    .text_color(colors.text_secondary)
                                    .child(format_duration_display(err.elapsed)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_SECONDARY))
                            .text_color(colors.text_primary)
                            .child(err.message),
                    )
                    .when(has_response, |e| {
                        e.child(
                            div()
                                .text_size(px(Metrics::FONT_CAPTION))
                                .text_color(colors.text_muted)
                                .child("Showing the previous successful response below."),
                        )
                    }),
            )
        })
        // Диагностические предупреждения (например, --globoff для URL со скобками).
        .when_some(
            status_meta
                .and_then(|(_, _, _, _, _, diag)| if diag.is_empty() { None } else { Some(diag) }),
            |el, diags| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .children(diags.into_iter().map(|d| warning_banner(d, colors))),
                )
            },
        )
        // Основное содержимое выбранного режима.
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(content),
        )
}

fn mode_tab(
    id: &'static str,
    label: &'static str,
    target: ResponseViewMode,
    current: ResponseViewMode,
    colors: &SurfaceColors,
    dm: &DensityMetrics,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> impl IntoElement {
    let active = target == current;
    segmented_tab_d(id, label, active, colors, dm).on_click(cx.listener(
        move |this, _, window, cx| {
            this.set_response_view_mode(target, window, cx);
        },
    ))
}

fn render_idle_empty(colors: &SurfaceColors) -> gpui_kit::AnyElement {
    empty_state(
        LucideIcon::Send,
        "Request not sent yet",
        "Press Send or Ctrl+Enter to execute the cURL command via system curl.",
        colors,
    )
    .into_any_element()
}

fn render_loading_empty(
    colors: &SurfaceColors,
    elapsed: Duration,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> gpui_kit::AnyElement {
    loading_state(
        format!("Sending request… ({})", format_duration_display(elapsed)),
        "Waiting for response from the server.",
        colors,
    )
    .child(
        div().pt(px(Metrics::SPACE_2)).child(
            Button::new("resp-loading-cancel")
                .danger()
                .h(px(Metrics::PRIMARY_BTN_H))
                .icon(LucideIcon::Square)
                .label("Cancel request")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_active_request(cx);
                })),
        ),
    )
    .into_any_element()
}

fn render_pretty_body(
    colors: &SurfaceColors,
    resp: &HttpResponse,
    slot: Option<&RequestResponseSlot>,
    ui: &ResponsePanelUi,
) -> gpui_kit::AnyElement {
    if resp.format == BodyFormat::Empty {
        return render_message_state(
            colors,
            "Empty response body",
            "The server returned no content (0 bytes).",
        );
    }
    if resp.format == BodyFormat::Binary {
        return render_binary_state(colors, resp);
    }
    let Some(slot) = slot else {
        return render_idle_empty(colors);
    };
    match &slot.pretty {
        PrettyState::NotBuilt | PrettyState::Building => render_message_state(
            colors,
            "Formatting response…",
            "Running in the background to keep the UI responsive.",
        ),
        PrettyState::Ready(payload) => div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(payload.warning.clone(), |el, msg| {
                el.child(warning_banner(msg, colors))
            })
            .child(
                div().flex_1().min_h_0().w_full().child(
                    Editor::new(&ui.pretty_editor)
                        .size_full()
                        .bordered(false)
                        .readonly(true)
                        .aria_label("Formatted HTTP response"),
                ),
            )
            .into_any_element(),
    }
}

fn render_raw_body(
    colors: &SurfaceColors,
    resp: &HttpResponse,
    ui: &ResponsePanelUi,
) -> gpui_kit::AnyElement {
    if resp.format == BodyFormat::Empty {
        return render_message_state(
            colors,
            "Empty response body",
            "The server returned no content (0 bytes).",
        );
    }
    if resp.format == BodyFormat::Binary {
        return render_binary_state(colors, resp);
    }
    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            Editor::new(&ui.raw_editor)
                .size_full()
                .bordered(false)
                .readonly(true)
                .aria_label("Raw HTTP response"),
        )
        .into_any_element()
}

fn render_tree_body(
    colors: &SurfaceColors,
    dm: &DensityMetrics,
    request_id: RequestId,
    slot: Option<&RequestResponseSlot>,
    ui: &ResponsePanelUi,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> gpui_kit::AnyElement {
    let Some(slot) = slot else {
        return render_idle_empty(colors);
    };
    match &slot.tree {
        TreeState::NotBuilt | TreeState::Building => render_message_state(
            colors,
            "Building tree view…",
            "Preparing expandable nodes in the background.",
        ),
        TreeState::Unsupported(msg) => render_message_state(colors, "Tree view unavailable", msg),
        TreeState::Ready(tree) => {
            let row_count = tree.visible_rows().len();
            let syntax = active_syntax_palette();
            let text_muted = colors.text_muted;
            let text_secondary = colors.text_secondary;
            let hover_row = colors.hover_row;
            let dm_copy = *dm;

            let req_for_collapse = request_id.clone();
            let req_for_list = request_id;
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .bg(colors.editor_bg)
                .child(
                    div()
                        .h(px(dm.filter_bar_h))
                        .flex_none()
                        .px(px(dm.pad_md))
                        .border_b_1()
                        .border_color(colors.separator)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .text_color(colors.text_secondary)
                                .child(format!("{row_count} visible nodes")),
                        )
                        .child(
                            Button::new("tree-collapse-all")
                                .ghost()
                                .h(px(dm.btn_h))
                                .label("Collapse all")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.collapse_response_tree(req_for_collapse.clone(), cx);
                                })),
                        ),
                )
                .child(
                    uniform_list(
                        "response-tree-list",
                        row_count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let Some(rows) = this.response_slots.get(&req_for_list).and_then(|s| {
                                match &s.tree {
                                    TreeState::Ready(t) => Some(t.visible_rows()),
                                    _ => None,
                                }
                            }) else {
                                return Vec::new();
                            };
                            let end = range.end.min(rows.len());
                            let start = range.start.min(end);
                            (start..end)
                                .map(|idx| {
                                    let row = &rows[idx];
                                    let node_id = row.node_id;
                                    let expandable = row.expandable;
                                    let expanded = row.expanded;
                                    let indent_px = (row.depth.min(20) as f32) * 16.0 + 8.0;
                                    let req_for_toggle = req_for_list.clone();
                                    let req_for_copy = req_for_list.clone();
                                    let value_color = match row.kind {
                                        TreeValueKind::String => syntax.string,
                                        TreeValueKind::Number => syntax.number,
                                        TreeValueKind::Boolean => syntax.json_bool,
                                        TreeValueKind::Null => syntax.json_null,
                                        TreeValueKind::Attribute => syntax.xml_attr,
                                        TreeValueKind::Text => syntax.string,
                                        TreeValueKind::Comment => syntax.comment,
                                        _ => text_muted,
                                    };
                                    let label_color = match row.kind {
                                        TreeValueKind::Element => syntax.xml_tag,
                                        TreeValueKind::Attribute => syntax.xml_attr,
                                        _ => syntax.json_key,
                                    };

                                    div()
                                        .id(("tree-row", idx))
                                        .h(px(dm_copy.response_tree_row_h))
                                        .w_full()
                                        .pl(px(indent_px))
                                        .pr(px(dm_copy.pad_sm))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .hover(|s| s.bg(hover_row))
                                        .when(expandable, |el| {
                                            el.cursor_pointer().on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.toggle_response_tree_node(
                                                        req_for_toggle.clone(),
                                                        node_id,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .w(px(18.0))
                                                        .flex_none()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .when(expandable, |el| {
                                                            el.child(
                                                                Icon::new(if expanded {
                                                                    LucideIcon::ChevronDown
                                                                } else {
                                                                    LucideIcon::ChevronRight
                                                                })
                                                                .size(px(15.0))
                                                                .text_color(text_secondary),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(dm_copy.font_secondary))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(label_color)
                                                        .child(row.label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(dm_copy.font_secondary))
                                                        .text_color(value_color)
                                                        .truncate()
                                                        .child(row.value_preview.clone()),
                                                ),
                                        )
                                        .child(
                                            icon_button_d(
                                                ("tree-copy", idx),
                                                IconName::Copy,
                                                "Copy value",
                                                &dm_copy,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_response_tree_value(
                                                        req_for_copy.clone(),
                                                        node_id,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                })
                                .collect()
                        }),
                    )
                    .flex_1()
                    .w_full()
                    .track_scroll(&ui.tree_scroll),
                )
                .into_any_element()
        }
    }
}

fn render_headers_body(
    colors: &SurfaceColors,
    dm: &DensityMetrics,
    resp: &HttpResponse,
    cx: &mut Context<super::app::CurlForgeApp>,
) -> gpui_kit::AnyElement {
    let headers = resp.headers.clone();
    let final_url = resp.final_url.clone();
    let content_type = resp.content_type.clone().unwrap_or_else(|| "—".to_string());
    let exit_code = resp.curl_exit_code;
    let is_http_err = resp.is_http_error();
    let header_name_color = active_syntax_palette().header_name;

    div()
        .id("response-headers-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .bg(colors.editor_bg)
        .p(px(dm.pad_md))
        .flex()
        .flex_col()
        .gap(px(dm.gap_md))
        // Сводка URL и Content-Type.
        .child(
            div()
                .p(px(dm.pad_sm))
                .rounded(px(Metrics::RADIUS_MD))
                .bg(colors.panel_header_bg)
                .border_1()
                .border_color(colors.separator)
                .flex()
                .flex_col()
                .gap(px(dm.gap_sm))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(dm.gap_md))
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text_muted)
                                .child("Final URL:"),
                        )
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .text_color(colors.text_secondary)
                                .truncate()
                                .child(final_url),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(dm.gap_md))
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text_muted)
                                .child("Content-Type:"),
                        )
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .text_color(colors.text_secondary)
                                .child(content_type),
                        )
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .text_color(if is_http_err {
                                    colors.warning
                                } else {
                                    colors.text_muted
                                })
                                .child(format!("· curl exit {exit_code}")),
                        ),
                ),
        )
        // Заголовки ответа с сохранением порядка и дубликатов.
        .when(headers.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(dm.font_caption))
                    .text_color(colors.text_muted)
                    .child("No response headers received."),
            )
        })
        .children(headers.into_iter().enumerate().map(|(idx, header)| {
            let value_to_copy = header.value.clone();
            div()
                .id(("resp-header-row", idx))
                .px(px(dm.pad_sm))
                .py(px(Metrics::SPACE_1))
                .rounded(px(Metrics::RADIUS_SM))
                .bg(if idx % 2 == 0 {
                    colors.app_bg
                } else {
                    colors.panel_header_bg
                })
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
                        .flex_1()
                        .child(
                            div()
                                .min_w(px(140.0))
                                .text_size(px(dm.font_caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(header_name_color)
                                .child(header.name),
                        )
                        .child(
                            div()
                                .text_size(px(dm.font_caption))
                                .text_color(colors.text_primary)
                                .truncate()
                                .child(header.value),
                        ),
                )
                .child(
                    icon_button_d(
                        ("copy-header-val", idx),
                        IconName::Copy,
                        "Copy header value",
                        dm,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(value_to_copy.clone()));
                        this.set_status("Header value copied.", cx);
                        cx.notify();
                    })),
                )
        }))
        .into_any_element()
}

fn render_binary_state(colors: &SurfaceColors, resp: &HttpResponse) -> gpui_kit::AnyElement {
    let ct = resp.content_type.as_deref().unwrap_or("unknown");
    let size = format_byte_size(resp.body_size);
    render_message_state(
        colors,
        "Binary or unsupported text encoding",
        &format!(
            "Received {size} ({ct}). Original bytes are preserved in memory without lossy conversion."
        ),
    )
}

fn render_message_state(
    colors: &SurfaceColors,
    title: &str,
    subtitle: &str,
) -> gpui_kit::AnyElement {
    empty_state(
        LucideIcon::Info,
        title.to_string(),
        subtitle.to_string(),
        colors,
    )
    .into_any_element()
}

fn status_color(code: u16, colors: &SurfaceColors) -> gpui_kit::Hsla {
    match code {
        200..=299 => colors.success,
        300..=399 => colors.accent,
        400..=499 => colors.warning,
        _ => colors.danger,
    }
}
