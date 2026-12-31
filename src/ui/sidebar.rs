//! Левая панель коллекций и запросов с поиском, виртуализацией (`uniform_list`),
//! понятными пустыми состояниями и контекстным меню.

use gpui_kit::{
    App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
    assets::IconName as LucideIcon,
    component::{
        Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        menu::{ContextMenuExt, PopupMenu, PopupMenuItem},
    },
    div, hsla,
    prelude::FluentBuilder,
    px, uniform_list,
};

use crate::model::{CollectionId, CollectionMeta, RequestId, TreeRow};

use super::app::CurlForgeApp;
use super::commands::build_collection_paths;
use super::components::{empty_state, icon_button, section_header};
use super::theme::{Metrics, SurfaceColors};

/// Контекстные данные для рендера левой панели `Requests`.
pub struct SidebarRenderInput<'a> {
    pub colors: &'a SurfaceColors,
    pub rows: Vec<TreeRow>,
    pub collections: Vec<CollectionMeta>,
    pub active_request_id: Option<RequestId>,
    pub search_input: &'a Entity<InputState>,
    pub scroll_handle: &'a UniformListScrollHandle,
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
    let total_rows = input.rows.len();
    let active_id = input.active_request_id;
    let all_cols = input.collections;
    let search_input = input.search_input.clone();
    let scroll_handle = input.scroll_handle.clone();
    let rows_for_list = input.rows;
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
                .child(section_header("REQUESTS", Some(request_count), &colors))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_1))
                        .child(
                            icon_button(
                                "import-request-btn",
                                LucideIcon::Download,
                                "Import request with adapter",
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_import_modal(None, None, window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button(
                                "new-collection-btn",
                                LucideIcon::FolderPlus,
                                "New collection",
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_create_collection(None, window, cx);
                                },
                            )),
                        )
                        .child(
                            icon_button("new-request-btn", IconName::Plus, "New request (Ctrl+N)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_new_request_in(None, window, cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .px(px(Metrics::SPACE_2))
                .py(px(Metrics::SPACE_2))
                .border_b_1()
                .border_color(colors.separator)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(Input::new(&search_input).cleanable(true))
                .child(
                    Button::new("sidebar-import-request-btn")
                        .secondary()
                        .w_full()
                        .h(px(Metrics::CONTROL_H))
                        .icon(LucideIcon::Download)
                        .label("Import request")
                        .tooltip("Convert an external config into a cURL request using an adapter")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_import_modal(None, None, window, cx);
                        })),
                ),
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
                        "Create a request or organize your work into collections.",
                        &colors,
                    )
                    .child(
                        div()
                            .pt(px(Metrics::SPACE_2))
                            .flex()
                            .items_center()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                Button::new("sidebar-empty-new-req")
                                    .primary()
                                    .h(px(Metrics::CONTROL_H))
                                    .icon(IconName::Plus)
                                    .label("New request")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_request_in(None, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("sidebar-empty-import-req")
                                    .ghost()
                                    .h(px(Metrics::CONTROL_H))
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
            div()
                .id("requests-tree-container")
                .flex_1()
                .min_h_0()
                .px(px(Metrics::SPACE_1))
                .py(px(Metrics::SPACE_1))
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
                .h(px(Metrics::STATUS_BAR_H))
                .flex_none()
                .px(px(Metrics::SPACE_3))
                .border_t_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(Metrics::FONT_CAPTION))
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
    colors: &SurfaceColors,
    all_cols: &[CollectionMeta],
    _view: &Entity<CurlForgeApp>,
    app_weak: &gpui_kit::WeakEntity<CurlForgeApp>,
    _cx: &App,
) -> impl IntoElement {
    let indent = px(8.0 + (depth.min(8) as f32) * 16.0);
    let id_click = id.clone();
    let id_menu = id.clone();
    let name_menu = name.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();

    div()
        .id(("col-row", idx))
        .h(px(Metrics::TREE_ROW_H))
        .w_full()
        .pl(indent)
        .pr(px(Metrics::SPACE_2))
        .rounded(px(Metrics::RADIUS_MD))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(Metrics::SPACE_2))
        .cursor_pointer()
        .hover(|s| s.bg(colors.hover_row))
        .active(|s| s.bg(colors.pressed_row))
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
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text_primary)
                        .truncate()
                        .child(name),
                ),
        )
        .when(request_count > 0, |el| {
            el.child(
                div()
                    .px(px(5.0))
                    .rounded(px(Metrics::RADIUS_SM))
                    .bg(colors.app_bg)
                    .text_size(px(11.0))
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
    let indent = px(10.0 + (depth.min(8) as f32) * 16.0);
    let id_click = id.clone();
    let id_menu = id.clone();
    let name_menu = name.clone();
    let app_click = app_weak.clone();
    let app_menu = app_weak.clone();
    let cols_for_menu = all_cols.to_vec();

    div()
        .id(("req-row", idx))
        .h(px(Metrics::TREE_ROW_H))
        .w_full()
        .pl(indent)
        .pr(px(Metrics::SPACE_2))
        .rounded(px(Metrics::RADIUS_MD))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .border_l_2()
        .border_color(if is_active {
            colors.accent
        } else {
            hsla(0.0, 0.0, 0.0, 0.0)
        })
        .bg(if is_active {
            colors.active_row
        } else {
            hsla(0.0, 0.0, 0.0, 0.0)
        })
        .when(!is_active, |el| el.hover(|s| s.bg(colors.hover_row)))
        .active(|s| s.bg(colors.pressed_row))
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
                        .text_size(px(10.0))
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
                        .text_size(px(Metrics::FONT_SECONDARY))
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
    let mut out: Vec<(CollectionId, String)> =
        build_collection_paths(all_cols).into_iter().collect();
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}
