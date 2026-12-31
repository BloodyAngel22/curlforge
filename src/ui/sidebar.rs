//! Левая панель коллекций и запросов с поиском, виртуализацией (`uniform_list`),
//! понятными пустыми состояниями и контекстным меню.

use std::collections::HashSet;

use gpui_kit::{
    App, AppContext as _, Context, DragMoveEvent, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    UniformListScrollHandle, Window,
    assets::IconName as LucideIcon,
    component::{
        Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder,
    px, uniform_list,
};

use crate::model::{CollectionId, CollectionMeta, RequestId, TreeRow};

use super::app::CurlForgeApp;
use super::commands::build_collection_paths;
use super::components::{empty_state, icon_button_d, section_header};
use super::theme::{DensityMetrics, Metrics, SurfaceColors, transparent};

/// Задержка авто-раскрытия свёрнутой коллекции при наведении во время перетаскивания (500–700 мс).
pub const AUTO_EXPAND_DELAY_MS: u64 = 600;
/// Ширина верхней/нижней зоны списка, в которой запускается автопрокрутка при перетаскивании.
pub const AUTO_SCROLL_EDGE_PX: f32 = 36.0;
/// Интервал шага автопрокрутки (используется только пока курсор удерживается у края во время drag).
pub const AUTO_SCROLL_TICK_MS: u64 = 16;
/// Шаг автопрокрутки дерева за один кадр.
pub const AUTO_SCROLL_STEP_PX: f32 = 8.0;

/// Перетаскиваемый элемент дерева запросов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeDragItem {
    Request {
        id: RequestId,
        name: String,
        current_collection_id: Option<CollectionId>,
    },
    Collection {
        id: CollectionId,
        name: String,
        current_parent_id: Option<CollectionId>,
    },
}

/// Целевая позиция сброса в дереве запросов.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeDropTarget {
    Collection(CollectionId),
    Root,
}

/// Результат проверки допустимости операции перетаскивания.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropValidation {
    /// Перемещение разрешено.
    Valid,
    /// Элемент уже находится в этой же коллекции или корне (no-op).
    SameParent,
    /// Запрещено: попытка поместить коллекцию внутрь самой себя или потомка.
    InvalidCycle,
    /// Запрещено: целевая коллекция не существует.
    MissingTarget,
}

/// Снимок состояния перетаскивания для рендера боковой панели.
#[derive(Debug, Clone, Default)]
pub struct TreeDragSnapshot {
    pub active_item: Option<TreeDragItem>,
    pub hover_target: Option<TreeDropTarget>,
    pub hover_validation: Option<DropValidation>,
}

/// Внутреннее состояние активного перетаскивания и его временных таймеров.
#[derive(Default)]
pub struct TreeDragUiState {
    pub active_item: Option<TreeDragItem>,
    pub hover_target: Option<TreeDropTarget>,
    pub hover_validation: Option<DropValidation>,
    pub auto_expand_target: Option<CollectionId>,
    pub auto_expand_gen: u64,
    pub _auto_expand_task: Option<Task<()>>,
    pub auto_scroll_dir: i8,
    pub auto_scroll_gen: u64,
    pub _auto_scroll_task: Option<Task<()>>,
}

impl TreeDragUiState {
    /// Возвращает `true`, если сейчас отслеживается перетаскивание элемента дерева.
    pub fn is_active(&self) -> bool {
        self.active_item.is_some()
    }

    /// Создаёт лёгкий снимок состояния для передачи в `render_sidebar`.
    pub fn snapshot(&self) -> TreeDragSnapshot {
        TreeDragSnapshot {
            active_item: self.active_item.clone(),
            hover_target: self.hover_target.clone(),
            hover_validation: self.hover_validation,
        }
    }

    /// Сбрасывает состояние перетаскивания и немедленно останавливает все временные таймеры.
    pub fn clear(&mut self) {
        self.active_item = None;
        self.hover_target = None;
        self.hover_validation = None;
        self.cancel_auto_expand();
        self.cancel_auto_scroll();
    }

    /// Отменяет текущий таймер авто-раскрытия свёрнутой коллекции.
    pub fn cancel_auto_expand(&mut self) {
        self.auto_expand_target = None;
        self.auto_expand_gen = self.auto_expand_gen.wrapping_add(1);
        self._auto_expand_task = None;
    }

    /// Отменяет текущий цикл автопрокрутки у границ списка.
    pub fn cancel_auto_scroll(&mut self) {
        self.auto_scroll_dir = 0;
        self.auto_scroll_gen = self.auto_scroll_gen.wrapping_add(1);
        self._auto_scroll_task = None;
    }
}

/// Проверяет, допустим ли сброс `item` в `target`, опираясь на актуальный список коллекций.
pub fn validate_tree_drop(
    item: &TreeDragItem,
    target: &TreeDropTarget,
    all_cols: &[CollectionMeta],
) -> DropValidation {
    match (item, target) {
        (
            TreeDragItem::Request {
                current_collection_id,
                ..
            },
            TreeDropTarget::Root,
        ) => {
            if current_collection_id.is_none() {
                DropValidation::SameParent
            } else {
                DropValidation::Valid
            }
        }
        (
            TreeDragItem::Request {
                current_collection_id,
                ..
            },
            TreeDropTarget::Collection(target_id),
        ) => {
            if !all_cols.iter().any(|c| &c.id == target_id) {
                return DropValidation::MissingTarget;
            }
            if current_collection_id.as_ref() == Some(target_id) {
                DropValidation::SameParent
            } else {
                DropValidation::Valid
            }
        }
        (
            TreeDragItem::Collection {
                current_parent_id, ..
            },
            TreeDropTarget::Root,
        ) => {
            if current_parent_id.is_none() {
                DropValidation::SameParent
            } else {
                DropValidation::Valid
            }
        }
        (
            TreeDragItem::Collection {
                id,
                current_parent_id,
                ..
            },
            TreeDropTarget::Collection(target_id),
        ) => {
            if !all_cols.iter().any(|c| &c.id == target_id) {
                return DropValidation::MissingTarget;
            }
            // Проверяем саму коллекцию и всех её потомков, чтобы исключить циклы.
            let blocked = blocked_collection_targets(id, all_cols);
            if blocked.contains(target_id) {
                return DropValidation::InvalidCycle;
            }
            if current_parent_id.as_ref() == Some(target_id) {
                DropValidation::SameParent
            } else {
                DropValidation::Valid
            }
        }
    }
}

/// Возвращает множество ID самой коллекции и всех её потомков.
fn blocked_collection_targets(
    id: &CollectionId,
    all_cols: &[CollectionMeta],
) -> HashSet<CollectionId> {
    let mut blocked = HashSet::new();
    blocked.insert(id.clone());
    loop {
        let mut added = false;
        for col in all_cols {
            if col.parent_id.as_ref().is_some_and(|p| blocked.contains(p))
                && blocked.insert(col.id.clone())
            {
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    blocked
}

/// Визуальный предпросмотр перетаскиваемого элемента под курсором.
pub struct TreeDragPreview {
    item: TreeDragItem,
    colors: SurfaceColors,
    density: DensityMetrics,
}

impl Render for TreeDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let (icon_el, label) = match &self.item {
            TreeDragItem::Collection { name, .. } => (
                Icon::new(LucideIcon::Folder)
                    .size(px(Metrics::ICON_SM))
                    .text_color(self.colors.accent_text)
                    .flex_none()
                    .into_any_element(),
                name.clone(),
            ),
            TreeDragItem::Request { name, .. } => (
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(Metrics::RADIUS_SM))
                    .bg(self.colors.accent_soft)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(self.colors.accent_text)
                    .flex_none()
                    .child("cURL")
                    .into_any_element(),
                name.clone(),
            ),
        };

        div()
            .max_w(px(220.0))
            .h(px(self.density.tree_row_h))
            .px(px(self.density.pad_md))
            .rounded(px(Metrics::RADIUS_MD))
            .bg(self.colors.elevated_bg)
            .border_1()
            .border_color(self.colors.accent)
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(self.density.gap_md))
            .child(icon_el)
            .child(
                div()
                    .text_size(px(self.density.font_secondary))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(self.colors.text_primary)
                    .truncate()
                    .child(label),
            )
    }
}

/// Контекстные данные для рендера левой панели `Requests`.
pub struct SidebarRenderInput<'a> {
    pub colors: &'a SurfaceColors,
    pub density: &'a DensityMetrics,
    pub rows: Vec<TreeRow>,
    pub collections: Vec<CollectionMeta>,
    pub active_request_id: Option<RequestId>,
    pub search_input: &'a Entity<InputState>,
    pub scroll_handle: &'a UniformListScrollHandle,
    pub drag_snapshot: TreeDragSnapshot,
    pub request_count: usize,
    pub adapter_count: usize,
    pub storage_label: SharedString,
}

/// Строит элемент левой панели с заголовком, строкой поиска и виртуализированным деревом.
pub fn render_sidebar(
    input: SidebarRenderInput<'_>,
    cx: &mut Context<CurlForgeApp>,
) -> impl IntoElement + use<> {
    let colors = *input.colors;
    let dm = *input.density;
    let total_rows = input.rows.len();
    let active_id = input.active_request_id;
    let all_cols = input.collections;
    let search_input = input.search_input.clone();
    let scroll_handle = input.scroll_handle.clone();
    let rows_for_list = input.rows;
    let rows_for_drag = rows_for_list.clone();
    let drag_snapshot = input.drag_snapshot;
    let is_dragging_tree = cx.has_active_drag() && drag_snapshot.active_item.is_some();
    let request_count = input.request_count;
    let adapter_count = input.adapter_count;
    let storage_label = input.storage_label;
    let app_entity = cx.entity().downgrade();

    div()
        .size_full()
        .bg(colors.sidebar_bg)
        .flex()
        .flex_col()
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
                .child(section_header("REQUESTS", Some(request_count), &colors))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(dm.gap_sm))
                        .child(
                            icon_button_d(
                                "import-request-btn",
                                LucideIcon::Download,
                                "Import request with adapter",
                                &dm,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_import_modal(None, None, window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button_d(
                                "new-collection-btn",
                                LucideIcon::FolderPlus,
                                "New collection",
                                &dm,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_create_collection(None, window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button_d(
                                "new-request-btn",
                                IconName::Plus,
                                "New request (Ctrl+N)",
                                &dm,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.create_new_request_in(None, window, cx);
                                },
                            )),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .px(px(dm.pad_sm))
                .py(px(dm.pad_sm))
                .border_b_1()
                .border_color(colors.separator)
                .child(Input::new(&search_input).cleanable(true).h(px(dm.input_h))),
        )
        .child(if total_rows == 0 {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(if request_count == 0 {
                    empty_state(
                        LucideIcon::Folder,
                        "No saved requests",
                        "Create a request or import from an adapter to get started.",
                        &colors,
                    )
                    .child(
                        div()
                            .pt(px(dm.gap_md))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap(px(dm.gap_md))
                            .child(
                                Button::new("sidebar-empty-new-req")
                                    .primary()
                                    .h(px(dm.btn_h))
                                    .icon(IconName::Plus)
                                    .label("New")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_request_in(None, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("sidebar-empty-import-req")
                                    .secondary()
                                    .h(px(dm.btn_h))
                                    .icon(LucideIcon::Download)
                                    .label("Import")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_import_modal(None, None, window, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
                } else {
                    empty_state(
                        LucideIcon::Search,
                        "No matches found",
                        "Try another search query or clear the filter.",
                        &colors,
                    )
                    .into_any_element()
                })
                .into_any_element()
        } else {
            let view = cx.entity().clone();
            let app_root_drop = app_entity.clone();
            let app_tree_drop = app_entity.clone();
            let app_drag_move = app_entity.clone();
            let cols_for_root_style = all_cols.clone();
            let root_already_parent = matches!(
                &drag_snapshot.active_item,
                Some(TreeDragItem::Request {
                    current_collection_id: None,
                    ..
                }) | Some(TreeDragItem::Collection {
                    current_parent_id: None,
                    ..
                })
            );
            let root_bar_hovered = is_dragging_tree
                && drag_snapshot.hover_target == Some(TreeDropTarget::Root)
                && drag_snapshot.hover_validation == Some(DropValidation::Valid);

            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .when(is_dragging_tree, |el| {
                    el.child(
                        div()
                            .id("tree-root-drop-zone")
                            .flex_none()
                            .mx(px(Metrics::SPACE_1))
                            .mt(px(Metrics::SPACE_1))
                            .h(px(dm.tree_row_h))
                            .px(px(dm.pad_sm))
                            .rounded(px(Metrics::RADIUS_MD))
                            .border_1()
                            .border_color(if root_bar_hovered {
                                colors.accent
                            } else if root_already_parent {
                                colors.separator
                            } else {
                                colors.border_strong
                            })
                            .bg(if root_bar_hovered {
                                colors.accent_soft
                            } else {
                                colors.panel_header_bg
                            })
                            .flex()
                            .items_center()
                            .gap(px(dm.gap_sm))
                            .text_size(px(dm.font_caption))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if root_bar_hovered {
                                colors.accent_text
                            } else if root_already_parent {
                                colors.text_muted
                            } else {
                                colors.text_secondary
                            })
                            .can_drop(|_, _, _| true)
                            .drag_over::<TreeDragItem>(move |style, dragged, _, _| {
                                if validate_tree_drop(
                                    dragged,
                                    &TreeDropTarget::Root,
                                    &cols_for_root_style,
                                ) == DropValidation::Valid
                                {
                                    style.bg(colors.accent_soft).border_color(colors.accent)
                                } else {
                                    style
                                }
                            })
                            .on_drop::<TreeDragItem>(move |item, _, cx| {
                                let _ = app_root_drop.update(cx, |this, cx| {
                                    this.handle_tree_drop(item, TreeDropTarget::Root, cx);
                                });
                            })
                            .child(
                                Icon::new(LucideIcon::FolderInput)
                                    .size(px(Metrics::ICON_SM))
                                    .flex_none(),
                            )
                            .child(if root_already_parent {
                                "Already at Root"
                            } else {
                                "Drop here to move to Root"
                            }),
                    )
                })
                .child(
                    div()
                        .id("requests-tree-container")
                        .flex_1()
                        .min_h_0()
                        .px(px(Metrics::SPACE_1))
                        .py(px(Metrics::SPACE_1))
                        .can_drop(|_, _, _| true)
                        .on_drag_move::<TreeDragItem>(
                            move |event: &DragMoveEvent<TreeDragItem>, window, cx| {
                                let pos = event.event.position;
                                let dragged = event.drag(cx).clone();
                                let _ = app_drag_move.update(cx, |this, cx| {
                                    this.update_tree_drag_move(
                                        pos,
                                        &dragged,
                                        &rows_for_drag,
                                        dm,
                                        window,
                                        cx,
                                    );
                                });
                            },
                        )
                        .on_drop::<TreeDragItem>(move |item, _, cx| {
                            let _ = app_tree_drop.update(cx, |this, cx| {
                                this.handle_tree_drop(item, TreeDropTarget::Root, cx);
                            });
                        })
                        .child(
                            uniform_list(
                                "requests-tree-list",
                                total_rows,
                                move |range, _window, cx| {
                                    let mut items = Vec::with_capacity(range.len());
                                    for idx in range {
                                        let row = &rows_for_list[idx];
                                        let el = match row {
                                            TreeRow::Collection {
                                                id,
                                                name,
                                                depth,
                                                is_expanded,
                                                request_count,
                                            } => {
                                                let hover_validation = if is_dragging_tree
                                                    && drag_snapshot.hover_target
                                                        == Some(TreeDropTarget::Collection(
                                                            id.clone(),
                                                        )) {
                                                    drag_snapshot.hover_validation
                                                } else {
                                                    None
                                                };
                                                render_collection_row(
                                                    idx,
                                                    id.clone(),
                                                    name.clone(),
                                                    *depth,
                                                    *is_expanded,
                                                    *request_count,
                                                    hover_validation,
                                                    &colors,
                                                    &dm,
                                                    &all_cols,
                                                    &view,
                                                    &app_entity,
                                                    cx,
                                                )
                                                .into_any_element()
                                            }
                                            TreeRow::Request {
                                                id,
                                                collection_id,
                                                name,
                                                depth,
                                            } => {
                                                let hover_validation = if is_dragging_tree
                                                    && let Some(col_id) = collection_id
                                                    && drag_snapshot.hover_target
                                                        == Some(TreeDropTarget::Collection(
                                                            col_id.clone(),
                                                        )) {
                                                    // Не дублируем рамку/бейдж на каждой строке внутри папки;
                                                    // показываем лёгкую подсветку валидной/заблокированной цели.
                                                    drag_snapshot.hover_validation
                                                } else {
                                                    None
                                                };
                                                render_request_row(
                                                    idx,
                                                    id.clone(),
                                                    collection_id.clone(),
                                                    name.clone(),
                                                    *depth,
                                                    active_id.as_ref() == Some(id),
                                                    hover_validation,
                                                    &colors,
                                                    &dm,
                                                    &all_cols,
                                                    &view,
                                                    &app_entity,
                                                    cx,
                                                )
                                                .into_any_element()
                                            }
                                        };
                                        items.push(el);
                                    }
                                    items
                                },
                            )
                            .size_full()
                            .track_scroll(&scroll_handle),
                        ),
                )
                .into_any_element()
        })
        .child(
            div()
                .id("sidebar-adapters-btn")
                .h(px(36.0))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .border_t_1()
                .border_color(colors.separator)
                .bg(colors.panel_header_bg)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(Metrics::SPACE_2))
                .hover(|s| s.bg(colors.hover_row))
                .active(|s| s.bg(colors.pressed_row))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_adapters_modal(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .min_w_0()
                        .child(
                            Icon::new(LucideIcon::Puzzle)
                                .size(px(Metrics::ICON_SM))
                                .text_color(colors.accent_text)
                                .flex_none(),
                        )
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_SECONDARY))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.text_primary)
                                .truncate()
                                .child("Adapters"),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(Metrics::RADIUS_SM))
                                .bg(if adapter_count > 0 {
                                    colors.accent_soft
                                } else {
                                    colors.active_row
                                })
                                .text_size(px(Metrics::FONT_CAPTION))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if adapter_count > 0 {
                                    colors.accent_text
                                } else {
                                    colors.text_muted
                                })
                                .child(adapter_count.to_string()),
                        ),
                )
                .child(
                    Icon::new(LucideIcon::ChevronRight)
                        .size(px(14.0))
                        .text_color(colors.text_muted)
                        .flex_none(),
                ),
        )
        .child(
            div()
                .h(px(dm.status_bar_h))
                .flex_none()
                .px(px(dm.pad_md))
                .border_t_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(dm.font_caption))
                .text_color(colors.text_muted)
                .child(storage_label)
                .child(format!(
                    "{request_count} {}",
                    if request_count == 1 {
                        "request"
                    } else {
                        "requests"
                    }
                )),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_collection_row(
    idx: usize,
    id: CollectionId,
    name: String,
    depth: usize,
    is_expanded: bool,
    request_count: usize,
    hover_validation: Option<DropValidation>,
    colors: &SurfaceColors,
    dm: &DensityMetrics,
    all_cols: &[CollectionMeta],
    _view: &Entity<CurlForgeApp>,
    app_weak: &gpui_kit::WeakEntity<CurlForgeApp>,
    _cx: &App,
) -> impl IntoElement {
    let indent = px(8.0 + (depth.min(8) as f32) * 16.0);
    let current_parent_id = all_cols
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.parent_id.clone());
    let drag_item = TreeDragItem::Collection {
        id: id.clone(),
        name: name.clone(),
        current_parent_id,
    };
    let id_click = id.clone();
    let id_menu = id.clone();
    let id_drag_over = id.clone();
    let id_drop = id.clone();
    let name_menu = name.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let app_drag_start = app_weak.clone();
    let app_drop = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();
    let cols_for_drag_over = all_cols.to_vec();
    let preview_colors = *colors;
    let preview_density = *dm;

    let is_valid_hover = hover_validation == Some(DropValidation::Valid);
    let is_invalid_hover = hover_validation == Some(DropValidation::InvalidCycle);

    div()
        .id(("col-row", idx))
        .h(px(dm.tree_row_h))
        .w_full()
        .pl(indent)
        .pr(px(dm.pad_sm))
        .rounded(px(Metrics::RADIUS_MD))
        .border_1()
        .border_color(if is_invalid_hover {
            colors.danger_border
        } else if is_valid_hover {
            colors.accent
        } else {
            transparent()
        })
        .bg(if is_invalid_hover {
            colors.danger_bg
        } else if is_valid_hover {
            colors.accent_soft
        } else {
            transparent()
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_2))
        .cursor_pointer()
        .hover(|s| s.bg(colors.hover_row))
        .active(|s| s.bg(colors.pressed_row))
        .on_drag(drag_item, move |item, _offset, _window, cx| {
            let _ = app_drag_start.update(cx, |this, cx| {
                this.begin_tree_drag(item.clone(), cx);
            });
            cx.new(|_| TreeDragPreview {
                item: item.clone(),
                colors: preview_colors,
                density: preview_density,
            })
        })
        .can_drop(|_, _, _| true)
        .drag_over::<TreeDragItem>(move |style, dragged, _, _| {
            match validate_tree_drop(
                dragged,
                &TreeDropTarget::Collection(id_drag_over.clone()),
                &cols_for_drag_over,
            ) {
                DropValidation::Valid => style
                    .bg(preview_colors.accent_soft)
                    .border_color(preview_colors.accent),
                DropValidation::InvalidCycle | DropValidation::MissingTarget => style
                    .bg(preview_colors.danger_bg)
                    .border_color(preview_colors.danger_border),
                DropValidation::SameParent => style,
            }
        })
        .on_drop::<TreeDragItem>(move |item, _, cx| {
            let _ = app_drop.update(cx, |this, cx| {
                this.handle_tree_drop(item, TreeDropTarget::Collection(id_drop.clone()), cx);
            });
        })
        .on_click(move |_, _, cx| {
            let _ = app_click.update(cx, |this, cx| {
                this.toggle_collection_expanded(id_click.clone(), cx);
            });
        })
        .context_menu(
            move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                let targets = valid_collection_move_targets(&id_menu, &cols_for_menu);
                let move_submenu = build_collection_move_submenu(
                    id_menu.clone(),
                    targets,
                    app_menu.clone(),
                    window,
                    cx,
                );
                let id_new_req = id_menu.clone();
                let id_import = id_menu.clone();
                let id_new_sub = id_menu.clone();
                let id_rename = id_menu.clone();
                let name_rename = name_menu.clone();
                let id_delete = id_menu.clone();
                let a1 = app_menu.clone();
                let a_imp = app_menu.clone();
                let a2 = app_menu.clone();
                let a3 = app_menu.clone();
                let a4 = app_menu.clone();

                menu.item(
                    PopupMenuItem::new("New request")
                        .icon(IconName::Plus)
                        .on_click(move |_, window, cx| {
                            let _ = a1.update(cx, |this, cx| {
                                this.create_new_request_in(Some(id_new_req.clone()), window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Import request here…")
                        .icon(LucideIcon::Download)
                        .on_click(move |_, window, cx| {
                            let _ = a_imp.update(cx, |this, cx| {
                                this.open_import_modal(Some(id_import.clone()), None, window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("New subfolder")
                        .icon(LucideIcon::FolderPlus)
                        .on_click(move |_, window, cx| {
                            let _ = a2.update(cx, |this, cx| {
                                this.open_create_collection(Some(id_new_sub.clone()), window, cx);
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Rename")
                        .icon(LucideIcon::Pencil)
                        .on_click(move |_, window, cx| {
                            let _ = a3.update(cx, |this, cx| {
                                this.open_rename_collection(
                                    id_rename.clone(),
                                    name_rename.clone(),
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .item(
                    PopupMenuItem::submenu("Move to…", move_submenu).icon(LucideIcon::FolderInput),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Delete")
                        .icon(LucideIcon::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            let _ = a4.update(cx, |this, cx| {
                                this.request_delete_collection(id_delete.clone(), window, cx);
                            });
                        }),
                )
            },
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .flex_1()
                .child(
                    Icon::new(if is_expanded {
                        LucideIcon::ChevronDown
                    } else {
                        LucideIcon::ChevronRight
                    })
                    .size(px(15.0))
                    .text_color(colors.text_muted),
                )
                .child(
                    Icon::new(if is_expanded {
                        LucideIcon::FolderOpen
                    } else {
                        LucideIcon::Folder
                    })
                    .size(px(Metrics::ICON_SM))
                    .text_color(colors.text_secondary),
                )
                .child(
                    div()
                        .text_size(px(dm.font_secondary))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .truncate()
                        .child(name),
                ),
        )
        .when(is_invalid_hover, |el| {
            el.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(dm.font_caption))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.danger)
                    .child(Icon::new(LucideIcon::Ban).size(px(12.0)))
                    .child("Blocked"),
            )
        })
        .when(is_valid_hover, |el| {
            el.child(
                Icon::new(LucideIcon::FolderInput)
                    .size(px(14.0))
                    .text_color(colors.accent_text)
                    .flex_none(),
            )
        })
        .when(
            !is_invalid_hover && !is_valid_hover && request_count > 0,
            |el| {
                el.child(
                    div()
                        .px(px(5.0))
                        .rounded(px(Metrics::RADIUS_SM))
                        .bg(colors.app_bg)
                        .text_size(px(dm.font_caption))
                        .text_color(colors.text_muted)
                        .child(request_count.to_string()),
                )
            },
        )
}

#[allow(clippy::too_many_arguments)]
fn render_request_row(
    idx: usize,
    id: RequestId,
    current_col: Option<CollectionId>,
    name: String,
    depth: usize,
    is_active: bool,
    hover_validation: Option<DropValidation>,
    colors: &SurfaceColors,
    dm: &DensityMetrics,
    all_cols: &[CollectionMeta],
    _view: &Entity<CurlForgeApp>,
    app_weak: &gpui_kit::WeakEntity<CurlForgeApp>,
    _cx: &App,
) -> impl IntoElement {
    let indent = px(10.0 + (depth.min(8) as f32) * 16.0);
    let drag_item = TreeDragItem::Request {
        id: id.clone(),
        name: name.clone(),
        current_collection_id: current_col.clone(),
    };
    let id_click = id.clone();
    let id_menu = id.clone();
    let name_menu = name.clone();
    let drop_target_col = current_col.clone();
    let drop_target_style_col = current_col.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let app_drag_start = app_weak.clone();
    let app_drop = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();
    let cols_for_drag_over = all_cols.to_vec();
    let preview_colors = *colors;
    let preview_density = *dm;

    let is_valid_hover = hover_validation == Some(DropValidation::Valid);
    let is_invalid_hover = hover_validation == Some(DropValidation::InvalidCycle);

    div()
        .id(("req-row", idx))
        .h(px(dm.tree_row_h))
        .w_full()
        .pl(indent)
        .pr(px(dm.pad_sm))
        .rounded(px(Metrics::RADIUS_MD))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .border_l_2()
        .border_color(if is_invalid_hover {
            colors.danger_border
        } else if is_valid_hover || is_active {
            colors.accent
        } else {
            transparent()
        })
        .bg(if is_invalid_hover {
            colors.danger_bg
        } else if is_valid_hover {
            colors.accent_soft
        } else if is_active {
            colors.active_row
        } else {
            transparent()
        })
        .when(!is_active, |el| el.hover(|s| s.bg(colors.hover_row)))
        .active(|s| s.bg(colors.pressed_row))
        .on_drag(drag_item, move |item, _offset, _window, cx| {
            let _ = app_drag_start.update(cx, |this, cx| {
                this.begin_tree_drag(item.clone(), cx);
            });
            cx.new(|_| TreeDragPreview {
                item: item.clone(),
                colors: preview_colors,
                density: preview_density,
            })
        })
        .can_drop(|_, _, _| true)
        .drag_over::<TreeDragItem>(move |style, dragged, _, _| {
            let target = match &drop_target_style_col {
                Some(cid) => TreeDropTarget::Collection(cid.clone()),
                None => TreeDropTarget::Root,
            };
            match validate_tree_drop(dragged, &target, &cols_for_drag_over) {
                DropValidation::Valid => style
                    .bg(preview_colors.accent_soft)
                    .border_color(preview_colors.accent),
                DropValidation::InvalidCycle | DropValidation::MissingTarget => style
                    .bg(preview_colors.danger_bg)
                    .border_color(preview_colors.danger_border),
                DropValidation::SameParent => style,
            }
        })
        .on_drop::<TreeDragItem>(move |item, _, cx| {
            // Сброс на строку запроса помещает элемент в ту же коллекцию (или в корень).
            let target = match &drop_target_col {
                Some(cid) => TreeDropTarget::Collection(cid.clone()),
                None => TreeDropTarget::Root,
            };
            let _ = app_drop.update(cx, |this, cx| {
                this.handle_tree_drop(item, target, cx);
            });
        })
        .on_click(move |_, window, cx| {
            let _ = app_click.update(cx, |this, cx| {
                this.select_request(id_click.clone(), window, cx);
            });
        })
        .context_menu(
            move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                let move_submenu = build_request_move_submenu(
                    id_menu.clone(),
                    current_col.clone(),
                    &cols_for_menu,
                    app_menu.clone(),
                    window,
                    cx,
                );
                let id_rename = id_menu.clone();
                let name_rename = name_menu.clone();
                let id_dup = id_menu.clone();
                let id_del = id_menu.clone();
                let a1 = app_menu.clone();
                let a2 = app_menu.clone();
                let a3 = app_menu.clone();

                menu.item(
                    PopupMenuItem::new("Rename")
                        .icon(LucideIcon::Pencil)
                        .on_click(move |_, window, cx| {
                            let _ = a1.update(cx, |this, cx| {
                                this.open_rename_request(
                                    id_rename.clone(),
                                    name_rename.clone(),
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("Duplicate")
                        .icon(LucideIcon::CopyPlus)
                        .on_click(move |_, window, cx| {
                            let _ = a2.update(cx, |this, cx| {
                                this.duplicate_request(id_dup.clone(), window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::submenu("Move to…", move_submenu).icon(LucideIcon::FolderInput),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Delete")
                        .icon(LucideIcon::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            let _ = a3.update(cx, |this, cx| {
                                this.request_delete_request(id_del.clone(), window, cx);
                            });
                        }),
                )
            },
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(Metrics::SPACE_2))
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(Metrics::RADIUS_SM))
                        .bg(if is_active {
                            colors.accent_soft
                        } else {
                            colors.app_bg
                        })
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(if is_active {
                            colors.accent_text
                        } else {
                            colors.text_muted
                        })
                        .child("cURL"),
                )
                .child(
                    div()
                        .text_size(px(dm.font_secondary))
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .truncate()
                        .text_color(if is_active {
                            colors.text_primary
                        } else {
                            colors.text_secondary
                        })
                        .child(name),
                ),
        )
}

fn build_request_move_submenu(
    request_id: RequestId,
    current_col: Option<CollectionId>,
    all_cols: &[CollectionMeta],
    app_weak: gpui_kit::WeakEntity<CurlForgeApp>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> Entity<PopupMenu> {
    let items: Vec<(Option<CollectionId>, String)> = {
        let mut list = vec![(None, "Root (no collection)".to_string())];
        for col in sorted_collection_paths(all_cols) {
            list.push((Some(col.0), col.1));
        }
        list
    };
    PopupMenu::build(window, cx, move |mut sub, _, _| {
        for (target, label) in items.clone() {
            let is_current = target == current_col;
            let req_id = request_id.clone();
            let app = app_weak.clone();
            sub = sub.item(
                PopupMenuItem::new(label)
                    .checked(is_current)
                    .disabled(is_current)
                    .on_click(move |_, _, cx| {
                        let _ = app.update(cx, |this, cx| {
                            this.move_request(req_id.clone(), target.clone(), cx);
                        });
                    }),
            );
        }
        sub
    })
}

fn build_collection_move_submenu(
    collection_id: CollectionId,
    targets: Vec<(Option<CollectionId>, String)>,
    app_weak: gpui_kit::WeakEntity<CurlForgeApp>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> Entity<PopupMenu> {
    PopupMenu::build(window, cx, move |mut sub, _, _| {
        for (target, label) in targets.clone() {
            let cid = collection_id.clone();
            let app = app_weak.clone();
            sub = sub.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let _ = app.update(cx, |this, cx| {
                    this.move_collection(cid.clone(), target.clone(), cx);
                });
            }));
        }
        sub
    })
}

/// Возвращает допустимые цели перемещения коллекции (исключая саму себя и всех потомков).
fn valid_collection_move_targets(
    id: &CollectionId,
    all_cols: &[CollectionMeta],
) -> Vec<(Option<CollectionId>, String)> {
    let blocked = blocked_collection_targets(id, all_cols);

    let mut targets = vec![(None, "Root (top level)".to_string())];
    for (cid, path_label) in sorted_collection_paths(all_cols) {
        if !blocked.contains(&cid) {
            targets.push((Some(cid), path_label));
        }
    }
    targets
}

/// Формирует отсортированный список `(CollectionId, "Parent / Child")` для подменю Move.
fn sorted_collection_paths(all_cols: &[CollectionMeta]) -> Vec<(CollectionId, String)> {
    let mut out: Vec<(CollectionId, String)> =
        build_collection_paths(all_cols).into_iter().collect();
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(id: &str, parent: Option<&str>, name: &str) -> CollectionMeta {
        CollectionMeta {
            id: CollectionId(id.into()),
            parent_id: parent.map(|p| CollectionId(p.into())),
            name: name.into(),
            sort_order: 0,
            is_expanded: true,
        }
    }

    #[test]
    fn validates_request_and_collection_drag_targets() {
        let cols = vec![
            col("root-a", None, "A"),
            col("child-a", Some("root-a"), "A1"),
            col("grand-a", Some("child-a"), "A1a"),
            col("root-b", None, "B"),
        ];

        let req_in_root = TreeDragItem::Request {
            id: RequestId("r1".into()),
            name: "List".into(),
            current_collection_id: None,
        };
        assert_eq!(
            validate_tree_drop(&req_in_root, &TreeDropTarget::Root, &cols),
            DropValidation::SameParent
        );
        assert_eq!(
            validate_tree_drop(
                &req_in_root,
                &TreeDropTarget::Collection(CollectionId("root-a".into())),
                &cols,
            ),
            DropValidation::Valid
        );
        assert_eq!(
            validate_tree_drop(
                &req_in_root,
                &TreeDropTarget::Collection(CollectionId("missing".into())),
                &cols,
            ),
            DropValidation::MissingTarget
        );

        let col_a = TreeDragItem::Collection {
            id: CollectionId("root-a".into()),
            name: "A".into(),
            current_parent_id: None,
        };
        assert_eq!(
            validate_tree_drop(
                &col_a,
                &TreeDropTarget::Collection(CollectionId("root-a".into())),
                &cols,
            ),
            DropValidation::InvalidCycle
        );
        assert_eq!(
            validate_tree_drop(
                &col_a,
                &TreeDropTarget::Collection(CollectionId("child-a".into())),
                &cols,
            ),
            DropValidation::InvalidCycle
        );
        assert_eq!(
            validate_tree_drop(
                &col_a,
                &TreeDropTarget::Collection(CollectionId("grand-a".into())),
                &cols,
            ),
            DropValidation::InvalidCycle
        );
        assert_eq!(
            validate_tree_drop(
                &col_a,
                &TreeDropTarget::Collection(CollectionId("root-b".into())),
                &cols,
            ),
            DropValidation::Valid
        );

        let child_a = TreeDragItem::Collection {
            id: CollectionId("child-a".into()),
            name: "A1".into(),
            current_parent_id: Some(CollectionId("root-a".into())),
        };
        assert_eq!(
            validate_tree_drop(&child_a, &TreeDropTarget::Root, &cols),
            DropValidation::Valid
        );
        assert_eq!(
            validate_tree_drop(
                &child_a,
                &TreeDropTarget::Collection(CollectionId("root-a".into())),
                &cols,
            ),
            DropValidation::SameParent
        );
    }

    #[test]
    fn drag_constants_stay_within_ux_targets() {
        const {
            assert!(AUTO_EXPAND_DELAY_MS >= 500 && AUTO_EXPAND_DELAY_MS <= 700);
            assert!(AUTO_SCROLL_EDGE_PX >= 24.0);
        }
    }
}
