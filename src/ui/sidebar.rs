//! Левая панель коллекций и запросов с поиском, виртуализацией (`uniform_list`)
//! и контекстным меню правой кнопки мыши.

use gpui_kit::{
    App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
    assets::IconName as LucideIcon,
    component::{
        Icon, IconName, Sizable,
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
use super::theme::SurfaceColors;

/// Высота одной строки дерева коллекций/запросов в пикселях (для `uniform_list`).
const TREE_ROW_HEIGHT_PX: f32 = 28.0;

/// Контекстные данные для рендера левой панели `REQUESTS`.
pub struct SidebarRenderInput<'a> {
    pub colors: &'a SurfaceColors,
    pub rows: Vec<TreeRow>,
    pub collections: Vec<CollectionMeta>,
    pub active_request_id: Option<RequestId>,
    pub search_input: &'a Entity<InputState>,
    pub scroll_handle: &'a UniformListScrollHandle,
    pub request_count: usize,
    pub storage_label: SharedString,
}

/// Строит элемент левой панели с заголовком, строкой поиска и виртуализированным деревом.
pub fn render_sidebar(
    input: SidebarRenderInput<'_>,
    cx: &mut Context<CurlForgeApp>,
) -> impl IntoElement + use<> {
    let colors = *input.colors;
    let total_rows = input.rows.len();
    let active_id = input.active_request_id;
    let all_cols = input.collections;
    let search_input = input.search_input.clone();
    let scroll_handle = input.scroll_handle.clone();
    let rows_for_list = input.rows;
    let request_count = input.request_count;
    let storage_label = input.storage_label;
    let app_entity = cx.entity().downgrade();

    div()
        .size_full()
        .bg(colors.sidebar_bg)
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(36.0))
                .flex_none()
                .px(px(10.0))
                .border_b_1()
                .border_color(colors.border)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.text_muted)
                        .child("REQUESTS"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            Button::new("new-collection-btn")
                                .ghost()
                                .xsmall()
                                .icon(LucideIcon::FolderPlus)
                                .tooltip("New collection")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_create_collection(None, window, cx);
                                })),
                        )
                        .child(
                            Button::new("new-request-btn")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Plus)
                                .tooltip("New request (Ctrl+N)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_new_request_in(None, window, cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .px(px(8.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(colors.border)
                .child(Input::new(&search_input).xsmall().cleanable(true)),
        )
        .child(if total_rows == 0 {
            div()
                .flex_1()
                .p(px(14.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(colors.text_muted)
                        .child(if request_count == 0 {
                            "No saved requests yet."
                        } else {
                            "No matching requests."
                        }),
                )
                .into_any_element()
        } else {
            let view = cx.entity().clone();
            div()
                .id("requests-tree-container")
                .flex_1()
                .min_h_0()
                .px(px(4.0))
                .py(px(4.0))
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
                                    } => render_collection_row(
                                        idx,
                                        id.clone(),
                                        name.clone(),
                                        *depth,
                                        *is_expanded,
                                        *request_count,
                                        &colors,
                                        &all_cols,
                                        &view,
                                        &app_entity,
                                        cx,
                                    )
                                    .into_any_element(),
                                    TreeRow::Request {
                                        id,
                                        collection_id,
                                        name,
                                        depth,
                                    } => render_request_row(
                                        idx,
                                        id.clone(),
                                        collection_id.clone(),
                                        name.clone(),
                                        *depth,
                                        active_id.as_ref() == Some(id),
                                        &colors,
                                        &all_cols,
                                        &view,
                                        &app_entity,
                                        cx,
                                    )
                                    .into_any_element(),
                                };
                                items.push(el);
                            }
                            items
                        },
                    )
                    .size_full()
                    .track_scroll(&scroll_handle),
                )
                .into_any_element()
        })
        .child(
            div()
                .flex_none()
                .px(px(10.0))
                .py(px(7.0))
                .border_t_1()
                .border_color(colors.border)
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(colors.text_muted)
                .child(storage_label)
                .child(format!("{request_count}")),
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
    colors: &SurfaceColors,
    all_cols: &[CollectionMeta],
    view: &Entity<CurlForgeApp>,
    app_weak: &gpui_kit::WeakEntity<CurlForgeApp>,
    _cx: &App,
) -> impl IntoElement {
    let indent = px(6.0 + (depth.min(8) as f32) * 14.0);
    let id_click = id.clone();
    let id_menu = id.clone();
    let name_menu = name.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();
    let _ = view;

    div()
        .id(("col-row", idx))
        .h(px(TREE_ROW_HEIGHT_PX))
        .w_full()
        .pl(indent)
        .pr(px(6.0))
        .rounded(px(5.0))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .hover(|s| s.bg(colors.hover_row))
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
                let id_new_sub = id_menu.clone();
                let id_rename = id_menu.clone();
                let name_rename = name_menu.clone();
                let id_delete = id_menu.clone();
                let a1 = app_menu.clone();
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
                .gap(px(5.0))
                .min_w_0()
                .child(
                    Icon::new(if is_expanded {
                        LucideIcon::ChevronDown
                    } else {
                        LucideIcon::ChevronRight
                    })
                    .size(px(12.0))
                    .text_color(colors.text_muted),
                )
                .child(
                    Icon::new(if is_expanded {
                        LucideIcon::FolderOpen
                    } else {
                        LucideIcon::Folder
                    })
                    .size(px(13.0))
                    .text_color(colors.text_secondary),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .truncate()
                        .child(name),
                ),
        )
        .when(request_count > 0, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(colors.text_muted)
                    .child(request_count.to_string()),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn render_request_row(
    idx: usize,
    id: RequestId,
    current_col: Option<CollectionId>,
    name: String,
    depth: usize,
    is_active: bool,
    colors: &SurfaceColors,
    all_cols: &[CollectionMeta],
    _view: &Entity<CurlForgeApp>,
    app_weak: &gpui_kit::WeakEntity<CurlForgeApp>,
    _cx: &App,
) -> impl IntoElement {
    let indent = px(8.0 + (depth.min(8) as f32) * 14.0);
    let id_click = id.clone();
    let id_menu = id.clone();
    let name_menu = name.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();

    div()
        .id(("req-row", idx))
        .h(px(TREE_ROW_HEIGHT_PX))
        .w_full()
        .pl(indent)
        .pr(px(8.0))
        .rounded(px(5.0))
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
                .gap(px(6.0))
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if is_active {
                            colors.accent
                        } else {
                            colors.text_muted
                        })
                        .child("cURL"),
                )
                .child(
                    div()
                        .text_xs()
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
    let mut blocked = std::collections::HashSet::new();
    blocked.insert(id.clone());
    loop {
        let mut added = false;
        for c in all_cols {
            if c.parent_id.as_ref().is_some_and(|p| blocked.contains(p))
                && blocked.insert(c.id.clone())
            {
                added = true;
            }
        }
        if !added {
            break;
        }
    }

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
    let by_id: std::collections::HashMap<&CollectionId, &CollectionMeta> =
        all_cols.iter().map(|c| (&c.id, c)).collect();
    let mut out = Vec::with_capacity(all_cols.len());
    for col in all_cols {
        let mut parts = vec![col.name.as_str()];
        let mut cur = col.parent_id.as_ref();
        let mut guard = 0;
        while let Some(pid) = cur {
            if guard > 32 {
                break;
            }
            guard += 1;
            if let Some(parent) = by_id.get(pid) {
                parts.push(parent.name.as_str());
                cur = parent.parent_id.as_ref();
            } else {
                break;
            }
        }
        parts.reverse();
        out.push((col.id.clone(), parts.join(" / ")));
    }
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}
