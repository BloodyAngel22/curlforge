//! Правая панель переменных с компактным переключателем профилей,
//! меню управления профилями и предупреждением о состоянии защищённого хранилища.

use std::collections::HashMap;

use gpui_kit::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        Icon, IconName, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder,
    px, rgb,
};

use crate::model::{ProfileId, RequestTemplate, SecretStoreStatus, VariableType};

use super::app::CurlForgeApp;
use super::theme::SurfaceColors;

/// Контекстные данные для рендера панели `VARIABLES`.
pub struct VariablesPanelInput<'a> {
    pub colors: &'a SurfaceColors,
    pub active_request: Option<&'a RequestTemplate>,
    pub var_inputs: &'a HashMap<String, Entity<InputState>>,
    pub secret_status: &'a SecretStoreStatus,
}

/// Отрисовывает правую панель переменных и компактный переключатель профилей.
pub fn render_variables_panel(
    input: VariablesPanelInput<'_>,
    cx: &mut Context<CurlForgeApp>,
) -> impl IntoElement + use<> {
    let colors = *input.colors;
    let Some(req) = input.active_request else {
        return div()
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
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child("VARIABLES"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.text_muted)
                            .text_center()
                            .child("Select or create a request to edit profiles and variables."),
                    ),
            )
            .into_any_element();
    };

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
    let has_secrets = active_vars
        .iter()
        .any(|(_, t, _)| *t == VariableType::Secret);

    let profiles_list: Vec<(ProfileId, String)> = req
        .profiles()
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    let active_profile_id = req.active_profile_id().clone();
    let active_profile_name = req.active_profile().name.clone();
    let secrets_loading = req.active_profile().secrets_loading;
    let can_delete_profile = profiles_list.len() > 1;
    let keyring_unavailable = match input.secret_status {
        SecretStoreStatus::Available => None,
        SecretStoreStatus::Unavailable(reason) => Some(reason.clone()),
    };

    let var_inputs = input.var_inputs.clone();
    let app_weak = cx.entity().downgrade();
    let app_for_switch = app_weak.clone();
    let app_for_menu = app_weak.clone();
    let profiles_for_switch = profiles_list.clone();
    let active_pid_for_switch = active_profile_id.clone();
    let active_pid_for_menu = active_profile_id;
    let active_name_for_menu = active_profile_name.clone();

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
                                .font_weight(FontWeight::SEMIBOLD)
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
        // Компактный переключатель профилей и меню действий над профилями.
        .child(
            div()
                .flex_none()
                .px(px(10.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(colors.border)
                .bg(colors.panel_header_bg)
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(colors.text_muted)
                        .child("Profile"),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Button::new("profile-switcher-btn")
                            .secondary()
                            .xsmall()
                            .w_full()
                            .icon(LucideIcon::Layers)
                            .label(active_profile_name)
                            .tooltip("Switch variable profile for this request")
                            .dropdown_menu(move |mut menu, _, _| {
                                for (pid, pname) in profiles_for_switch.clone() {
                                    let is_active = pid == active_pid_for_switch;
                                    let app = app_for_switch.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(pname).checked(is_active).on_click(
                                            move |_, window, cx| {
                                                let _ = app.update(cx, |this, cx| {
                                                    this.select_profile(pid.clone(), window, cx);
                                                });
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    ),
                )
                .child(
                    Button::new("profile-actions-btn")
                        .ghost()
                        .xsmall()
                        .icon(LucideIcon::Ellipsis)
                        .tooltip("Manage profiles")
                        .dropdown_menu(move |menu, _, _| {
                            let a1 = app_for_menu.clone();
                            let a2 = app_for_menu.clone();
                            let a3 = app_for_menu.clone();
                            let a4 = app_for_menu.clone();
                            let pid_dup = active_pid_for_menu.clone();
                            let pid_ren = active_pid_for_menu.clone();
                            let pid_del = active_pid_for_menu.clone();
                            let name_ren = active_name_for_menu.clone();
                            menu.item(
                                PopupMenuItem::new("New profile…")
                                    .icon(IconName::Plus)
                                    .on_click(move |_, window, cx| {
                                        let _ = a1.update(cx, |this, cx| {
                                            this.open_create_profile(window, cx);
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Duplicate profile…")
                                    .icon(LucideIcon::CopyPlus)
                                    .on_click(move |_, window, cx| {
                                        let _ = a2.update(cx, |this, cx| {
                                            this.open_duplicate_profile(pid_dup.clone(), window, cx);
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Rename profile…")
                                    .icon(LucideIcon::Pencil)
                                    .on_click(move |_, window, cx| {
                                        let _ = a3.update(cx, |this, cx| {
                                            this.open_rename_profile(
                                                pid_ren.clone(),
                                                name_ren.clone(),
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new("Delete profile")
                                    .icon(LucideIcon::Trash)
                                    .danger()
                                    .disabled(!can_delete_profile)
                                    .on_click(move |_, window, cx| {
                                        let _ = a4.update(cx, |this, cx| {
                                            this.delete_profile(pid_del.clone(), window, cx);
                                        });
                                    }),
                            )
                        }),
                ),
        )
        .when(secrets_loading, |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(colors.border)
                    .bg(colors.app_bg)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(LucideIcon::LoaderCircle)
                            .size(px(12.0))
                            .text_color(colors.accent),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.text_secondary)
                            .child("Loading secrets from keyring…"),
                    ),
            )
        })
        .when_some(keyring_unavailable, |el, reason| {
            el.child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(rgb(0x2a2114))
                    .border_b_1()
                    .border_color(rgb(0x4b3818))
                    .flex()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        Icon::new(LucideIcon::ShieldAlert)
                            .size(px(13.0))
                            .text_color(colors.warning),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.warning)
                            .child(format!(
                                "Keyring unavailable — Secret values stay in memory only and will not persist after restart. ({reason})"
                            )),
                    ),
            )
        })
        .when(has_secrets && input.secret_status.is_available(), |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(colors.border)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        Icon::new(LucideIcon::Lock)
                            .size(px(11.0))
                            .text_color(colors.text_muted),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.text_muted)
                            .child("Secret values are stored in the system keyring."),
                    ),
            )
        })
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
                    active_vars.is_empty() && unused_vars.is_empty() && undefined_vars.is_empty(),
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
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(colors.text_secondary)
                                        .child("No variables yet"),
                                )
                                .child(div().text_xs().text_color(colors.text_muted).child(
                                    "1. Select a token, ID, or date in the cURL editor.",
                                ))
                                .child(div().text_xs().text_color(colors.text_muted).child(
                                    "2. Right-click and choose \"Create variable…\".",
                                ))
                                .child(div().text_xs().text_color(colors.text_muted).child(
                                    "3. Switch profiles above to test different values.",
                                )),
                        )
                    },
                )
                .children(active_vars.into_iter().enumerate().map(
                    |(idx, (name, var_type, value))| {
                        let validation_err = var_type.validate_value(&value).err();
                        let name_for_rename = name.clone();
                        let input_entity = var_inputs.get(&name).cloned();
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
                                                    .font_weight(FontWeight::SEMIBOLD)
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.warning)
                            .child("UNDEFINED IN TEMPLATE"),
                    )
                    .children(undefined_vars.into_iter().enumerate().map(|(idx, name)| {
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
                    }))
                })
                .when(!unused_vars.is_empty(), |el| {
                    el.child(
                        div()
                            .mt(px(4.0))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_muted)
                            .child("UNUSED (KEPT FOR REDO)"),
                    )
                    .children(
                        unused_vars
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (name, var_type))| {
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
                                            .tooltip("Remove unused variable from all profiles")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_unused_variable(&name_for_remove, cx);
                                            })),
                                    )
                            }),
                    )
                }),
        )
        .into_any_element()
}

/// Подбирает подходящую иконку для типа переменной.
pub fn icon_for_type(var_type: VariableType) -> LucideIcon {
    match var_type {
        VariableType::Text => LucideIcon::Type,
        VariableType::Number => LucideIcon::Hash,
        VariableType::Date => LucideIcon::Calendar,
        VariableType::Secret => LucideIcon::Lock,
    }
}
