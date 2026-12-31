//! Правая панель переменных с удобным переключателем профилей,
//! понятной индикацией отсутствующих/загружаемых значений и защитой секретов.

use std::collections::HashMap;

use gpui_kit::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        Icon, IconName,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder,
    px,
};

use crate::model::{ProfileId, RequestTemplate, SecretStoreStatus, VariableType};

use super::app::CurlForgeApp;
use super::components::{empty_state, icon_button_d, section_header};
use super::theme::{DensityMetrics, Metrics, SurfaceColors, active_syntax_palette};

/// Контекстные данные для рендера панели `Variables`.
pub struct VariablesPanelInput<'a> {
    pub colors: &'a SurfaceColors,
    pub density: &'a DensityMetrics,
    pub active_request: Option<&'a RequestTemplate>,
    pub var_inputs: &'a HashMap<String, Entity<InputState>>,
    pub secret_status: &'a SecretStoreStatus,
}

/// Отрисовывает правую панель переменных и переключатель профилей.
pub fn render_variables_panel(
    input: VariablesPanelInput<'_>,
    cx: &mut Context<CurlForgeApp>,
) -> impl IntoElement + use<> {
    let colors = *input.colors;
    let dm = *input.density;
    let var_name_color = active_syntax_palette().variable_fg;
    let Some(req) = input.active_request else {
        return div()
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
                    .child(section_header("VARIABLES", None, &colors)),
            )
            .child(empty_state(
                LucideIcon::Braces,
                "Variables appear here",
                "Open a request to switch profiles and edit {{variables}} or secrets.",
                &colors,
            ))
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
    let missing_count = active_vars.iter().filter(|(_, _, v)| v.is_empty()).count();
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
                .child(section_header("VARIABLES", Some(active_count), &colors))
                .when(missing_count > 0 && !secrets_loading, |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(Metrics::RADIUS_SM))
                            .bg(colors.warning_bg)
                            .border_1()
                            .border_color(colors.warning_border)
                            .text_size(px(dm.font_caption))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(colors.warning)
                            .child(format!("{missing_count} empty")),
                    )
                }),
        )
        // Профиль: удобный переключатель и меню управления.
        .child(
            div()
                .flex_none()
                .px(px(dm.pad_md))
                .py(px(dm.pad_sm))
                .border_b_1()
                .border_color(colors.separator)
                .bg(colors.app_bg)
                .flex()
                .flex_col()
                .gap(px(dm.gap_sm))
                .child(
                    div()
                        .text_size(px(dm.font_caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.text_muted)
                        .child("ACTIVE PROFILE"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(dm.gap_sm))
                        .child(
                            div().flex_1().min_w_0().child(
                                Button::new("profile-switcher-btn")
                                    .secondary()
                                    .h(px(dm.input_h))
                                    .w_full()
                                    .icon(LucideIcon::Layers)
                                    .label(active_profile_name)
                                    .dropdown_caret(true)
                                    .tooltip("Switch variable profile for this request")
                                    .dropdown_menu(move |mut menu, _, _| {
                                        for (pid, pname) in profiles_for_switch.clone() {
                                            let is_active = pid == active_pid_for_switch;
                                            let app = app_for_switch.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(pname)
                                                    .checked(is_active)
                                                    .on_click(move |_, window, cx| {
                                                        let _ = app.update(cx, |this, cx| {
                                                            this.select_profile(
                                                                pid.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }),
                            ),
                        )
                        .child(
                            icon_button_d(
                                "profile-actions-btn",
                                LucideIcon::Ellipsis,
                                "Manage profiles",
                                &dm,
                            )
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
                                                this.open_duplicate_profile(
                                                    pid_dup.clone(),
                                                    window,
                                                    cx,
                                                );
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
                ),
        )
        .when(secrets_loading, |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(Metrics::SPACE_3))
                    .py(px(Metrics::SPACE_2))
                    .border_b_1()
                    .border_color(colors.separator)
                    .bg(colors.accent_soft)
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
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_primary)
                            .child("Loading secrets from keyring…"),
                    ),
            )
        })
        .when_some(keyring_unavailable, |el, reason| {
            el.child(
                div()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .px(px(dm.pad_md))
                    .py(px(dm.pad_sm))
                    .bg(colors.warning_bg)
                    .border_b_1()
                    .border_color(colors.warning_border)
                    .flex()
                    .items_start()
                    .gap(px(dm.gap_md))
                    .child(
                        Icon::new(LucideIcon::ShieldAlert)
                            .size(px(Metrics::ICON_SM))
                            .mt(px(1.0))
                            .flex_none()
                            .text_color(colors.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(dm.font_caption))
                            .text_color(colors.warning)
                            .child(format!(
                                "Keyring unavailable — Secret values stay in memory only. ({reason})"
                            )),
                    ),
            )
        })
        .when(has_secrets && input.secret_status.is_available(), |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(Metrics::SPACE_3))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(colors.separator)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(LucideIcon::Lock)
                            .size(px(13.0))
                            .text_color(colors.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(Metrics::FONT_CAPTION))
                            .text_color(colors.text_muted)
                            .child("Secrets are stored in the system keyring."),
                    ),
            )
        })
        .child(
            div()
                .id("variables-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(dm.pad_md))
                .flex()
                .flex_col()
                .gap(px(dm.gap_md))
                .when(
                    active_vars.is_empty() && unused_vars.is_empty() && undefined_vars.is_empty(),
                    |el| {
                        el.child(
                            div()
                                .p(px(Metrics::SPACE_4))
                                .rounded(px(Metrics::RADIUS_LG))
                                .bg(colors.app_bg)
                                .border_1()
                                .border_color(colors.separator)
                                .flex()
                                .flex_col()
                                .gap(px(Metrics::SPACE_2))
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_BODY))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.text_primary)
                                        .child("No variables yet"),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors.text_secondary)
                                        .child("1. Select a token, ID, or date in the cURL editor."),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors.text_secondary)
                                        .child("2. Press Ctrl+Shift+E or click Variable."),
                                )
                                .child(
                                    div()
                                        .text_size(px(Metrics::FONT_SECONDARY))
                                        .text_color(colors.text_secondary)
                                        .child("3. Switch profiles above to compare values."),
                                ),
                        )
                    },
                )
                .children(active_vars.into_iter().enumerate().map(
                    |(idx, (name, var_type, value))| {
                        let is_secret = var_type == VariableType::Secret;
                        let is_missing = value.is_empty();
                        let validation_err = var_type.validate_value(&value).err();
                        let name_for_rename = name.clone();
                        let name_for_type = name.clone();
                        let app_for_type = app_weak.clone();
                        let input_entity = var_inputs.get(&name).cloned();

                        div()
                            .id(("var-row", idx))
                            .pb(px(dm.pad_sm))
                            .border_b_1()
                            .border_color(colors.separator)
                            .flex()
                            .flex_col()
                            .gap(px(dm.gap_sm))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(dm.gap_md))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(dm.gap_sm))
                                            .min_w_0()
                                            .child(
                                                Icon::new(icon_for_type(var_type))
                                                    .size(px(15.0))
                                                    .text_color(if is_secret {
                                                        colors.warning
                                                    } else {
                                                        colors.text_secondary
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(dm.font_secondary))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(var_name_color)
                                                    .truncate()
                                                    .child(format!("{{{{{name}}}}}")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(dm.gap_sm))
                                            .child(
                                                Button::new(("var-type-btn", idx))
                                                    .ghost()
                                                    .h(px(dm.btn_h))
                                                    .px(px(dm.pad_sm))
                                                    .label(var_type.label())
                                                    .dropdown_caret(true)
                                                    .tooltip("Change variable type")
                                                    .dropdown_menu(move |mut menu, _, _| {
                                                        for vt in VariableType::ALL {
                                                            let is_current = vt == var_type;
                                                            let app = app_for_type.clone();
                                                            let vname = name_for_type.clone();
                                                            menu = menu.item(
                                                                PopupMenuItem::new(vt.label())
                                                                    .checked(is_current)
                                                                    .disabled(is_current)
                                                                    .on_click(move |_, window, cx| {
                                                                        let _ = app.update(cx, |this, cx| {
                                                                            this.change_variable_type(
                                                                                vname.clone(),
                                                                                vt,
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }),
                                                            );
                                                        }
                                                        menu
                                                    }),
                                            )
                                            .child(
                                                icon_button_d(
                                                    ("rename-var", idx),
                                                    LucideIcon::Pencil,
                                                    "Rename variable",
                                                    &dm,
                                                )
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
                                        .h(px(dm.input_h))
                                        .when(is_secret, |inp| inp.mask_toggle())
                                        .when(!is_secret, |inp| inp.cleanable(true)),
                                )
                            })
                            .when_some(validation_err, |el, msg| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            Icon::new(IconName::CircleAlert)
                                                .size(px(13.0))
                                                .text_color(colors.danger),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(Metrics::FONT_CAPTION))
                                                .text_color(colors.danger)
                                                .child(msg),
                                        ),
                                )
                            })
                            .when(
                                validation_err.is_none()
                                    && is_missing
                                    && !(is_secret && secrets_loading),
                                |el| {
                                    el.child(
                                        div()
                                            .text_size(px(Metrics::FONT_CAPTION))
                                            .text_color(colors.warning)
                                            .child(if is_secret {
                                                "Secret value is empty in this profile."
                                            } else {
                                                "Value is empty."
                                            }),
                                    )
                                },
                            )
                    },
                ))
                .when(!undefined_vars.is_empty(), |el| {
                    el.child(
                        div()
                            .pt(px(Metrics::SPACE_1))
                            .text_size(px(Metrics::FONT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.warning)
                            .child("UNDEFINED IN TEMPLATE"),
                    )
                    .children(undefined_vars.into_iter().enumerate().map(|(idx, name)| {
                        let name_for_define = name.clone();
                        div()
                            .id(("undef-var", idx))
                            .px(px(Metrics::SPACE_2))
                            .py(px(6.0))
                            .rounded(px(Metrics::RADIUS_MD))
                            .bg(colors.warning_bg)
                            .border_1()
                            .border_color(colors.warning_border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(Metrics::SPACE_2))
                            .child(
                                div()
                                    .text_size(px(Metrics::FONT_SECONDARY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors.warning)
                                    .truncate()
                                    .child(format!("{{{{{name}}}}}")),
                            )
                            .child(
                                Button::new(("define-var", idx))
                                    .secondary()
                                    .h(px(Metrics::CONTROL_H))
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
                            .pt(px(Metrics::SPACE_1))
                            .text_size(px(Metrics::FONT_CAPTION))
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
                                    .px(px(Metrics::SPACE_2))
                                    .py(px(4.0))
                                    .rounded(px(Metrics::RADIUS_MD))
                                    .bg(colors.app_bg)
                                    .border_1()
                                    .border_color(colors.separator)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(Metrics::SPACE_2))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(Metrics::FONT_SECONDARY))
                                                    .text_color(colors.text_secondary)
                                                    .truncate()
                                                    .child(name),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(dm.font_caption))
                                                    .text_color(colors.text_muted)
                                                    .child(format!("({})", var_type.label())),
                                            ),
                                    )
                                    .child(
                                        icon_button_d(
                                            ("remove-unused", idx),
                                            LucideIcon::Trash,
                                            "Remove unused variable from all profiles",
                                            &dm,
                                        )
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
