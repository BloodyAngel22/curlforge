//! Переиспользуемые базовые элементы интерфейса CurlForge поверх GPUI Kit.
//!
//! Модуль не создаёт отдельный UI-фреймворк, а фиксирует единые размеры интерактивных
//! областей (с учётом `DensityMetrics`), отступы, контраст, категории диалогов
//! (`Small`, `Medium`, `LargeWorkspace`), индикаторы состояния и оболочку модальных окон.

use gpui_kit::{
    AnyElement, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled,
    assets::IconName as LucideIcon,
    component::{
        FocusTrapElement, Icon, IconName,
        button::{Button, ButtonVariants},
    },
    div, hsla,
    prelude::FluentBuilder,
    px,
};

use super::theme::{DensityMetrics, Metrics, SurfaceColors, transparent};

/// Тип временного уведомления (Toast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Категории размеров модальных окон, адаптирующиеся к ширине клиентской области.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum DialogSize {
    /// Короткие подтверждения, переименование, закрытие с несохранёнными изменениями.
    Small,
    /// Формы средней сложности (переменная, установка адаптера, список адаптеров).
    Medium,
    /// Сложные рабочие пространства (Import request, Settings) — 85–92% окна.
    LargeWorkspace,
}

impl DialogSize {
    /// Возвращает адаптивную ширину диалога (в логических пикселях) для текущей ширины окна.
    pub fn width_for(self, viewport_w: f32) -> f32 {
        let safe_w = (viewport_w - 32.0).max(320.0);
        match self {
            Self::Small => 440.0_f32.min(safe_w),
            Self::Medium => 720.0_f32.min(safe_w),
            Self::LargeWorkspace => (viewport_w * 0.9).clamp(640.0, 1800.0).min(safe_w),
        }
    }
}

/// Кнопка только с иконкой и гарантированной областью нажатия (`>= 28×28 px` даже в Compact).
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
) -> Button {
    let tip = tooltip.into();
    Button::new(id)
        .ghost()
        .size(px(Metrics::ICON_BTN))
        .icon(icon.into())
        .tooltip(tip.clone())
        .accessibility_label(tip)
}

/// Кнопка только с иконкой, учитывающая выбранную плотность интерфейса.
pub fn icon_button_d(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
    dm: &DensityMetrics,
) -> Button {
    let tip = tooltip.into();
    Button::new(id)
        .ghost()
        .size(px(dm.icon_btn))
        .icon(icon.into())
        .tooltip(tip.clone())
        .accessibility_label(tip)
}

/// Компактная кнопка панели инструментов с текстом и иконкой.
pub fn toolbar_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .ghost()
        .h(px(Metrics::CONTROL_H))
        .px(px(10.0))
        .icon(icon.into())
        .label(label)
        .tooltip(tooltip)
}

/// Кнопка панели инструментов, масштабируемая выбранной плотностью.
pub fn toolbar_button_d(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
    dm: &DensityMetrics,
) -> Button {
    Button::new(id)
        .ghost()
        .h(px(dm.btn_h))
        .px(px(dm.pad_sm + 2.0))
        .icon(icon.into())
        .label(label)
        .tooltip(tooltip)
}

/// Заметная основная кнопка действия (например, `Send`).
pub fn primary_action_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .primary()
        .h(px(Metrics::PRIMARY_BTN_H))
        .px(px(14.0))
        .icon(icon.into())
        .label(label)
        .tooltip(tooltip)
}

/// Кнопка отмены выполнения или опасного действия.
pub fn danger_action_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .danger()
        .h(px(Metrics::PRIMARY_BTN_H))
        .px(px(14.0))
        .icon(icon.into())
        .label(label)
        .tooltip(tooltip)
}

/// Заголовок секции боковой панели с необязательным счётчиком элементов.
pub fn section_header(
    title: &'static str,
    count: Option<usize>,
    colors: &SurfaceColors,
) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(Metrics::SPACE_2))
        .min_w_0()
        .child(
            div()
                .text_size(px(Metrics::FONT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_secondary)
                .child(title),
        )
        .when_some(count.filter(|&c| c > 0), |el, c| {
            el.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(Metrics::RADIUS_SM))
                    .bg(colors.accent_soft)
                    .text_size(px(Metrics::FONT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.accent_text)
                    .child(c.to_string()),
            )
        })
}

/// Пилюля статуса с цветом и опциональной иконкой (цвет никогда не единственный сигнал).
pub fn status_badge(
    label: impl Into<SharedString>,
    color: Hsla,
    icon: Option<LucideIcon>,
) -> gpui_kit::Div {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(Metrics::RADIUS_SM))
        .bg(hsla(color.h, color.s, color.l, 0.14))
        .border_1()
        .border_color(hsla(color.h, color.s, color.l, 0.34))
        .flex()
        .items_center()
        .gap(px(5.0))
        .when_some(icon, |el, ic| {
            el.child(Icon::new(ic).size(px(13.0)).text_color(color))
        })
        .child(
            div()
                .text_size(px(Metrics::FONT_CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(label.into()),
        )
}

/// Единый баннер предупреждения, использующий семантические токены активной темы.
pub fn warning_banner(message: impl Into<SharedString>, colors: &SurfaceColors) -> gpui_kit::Div {
    div()
        .w_full()
        .min_w_0()
        .px(px(Metrics::SPACE_3))
        .py(px(6.0))
        .bg(colors.warning_bg)
        .border_b_1()
        .border_color(colors.warning_border)
        .flex()
        .items_start()
        .gap(px(Metrics::SPACE_2))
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
                .text_size(px(Metrics::FONT_CAPTION))
                .text_color(colors.warning)
                .child(message.into()),
        )
}

/// Вкладка сегментированного переключателя с чёткой границей активного состояния.
pub fn segmented_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    colors: &SurfaceColors,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    segmented_tab_d(
        id,
        label,
        active,
        colors,
        &DensityMetrics::for_density(Default::default()),
    )
}

/// Вкладка сегментированного переключателя с учётом плотности интерфейса.
pub fn segmented_tab_d(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    colors: &SurfaceColors,
    dm: &DensityMetrics,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .h(px(dm.tab_h))
        .px(px(dm.pad_sm + 2.0))
        .rounded(px(Metrics::RADIUS_MD))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if active { colors.border } else { transparent() })
        .bg(if active {
            colors.active_row
        } else {
            transparent()
        })
        .text_size(px(dm.font_secondary))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            colors.text_primary
        } else {
            colors.text_secondary
        })
        .hover(|s| {
            if active {
                s.text_color(colors.text_primary)
            } else {
                s.text_color(colors.text_primary).bg(colors.hover_row)
            }
        })
        .active(|s| s.bg(colors.pressed_row))
        .child(label.into())
}

/// Строка с флажком и удобной областью нажатия на всю высоту (`>= 32 px`).
pub fn checkbox_row(
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
    danger: bool,
    colors: &SurfaceColors,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let accent = if danger {
        colors.danger
    } else {
        colors.accent_text
    };
    let border_color = if checked {
        if danger { colors.danger } else { colors.accent }
    } else {
        colors.border
    };
    let fill = if checked {
        if danger {
            colors.danger_bg
        } else {
            colors.accent_soft
        }
    } else {
        colors.input_bg
    };

    div()
        .id(id)
        .min_h(px(32.0))
        .px(px(Metrics::SPACE_2))
        .py(px(Metrics::SPACE_1))
        .rounded(px(Metrics::RADIUS_MD))
        .flex()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .hover(|s| s.bg(colors.hover_row))
        .child(
            div()
                .w(px(18.0))
                .h(px(18.0))
                .flex_none()
                .rounded(px(Metrics::RADIUS_SM))
                .border_1()
                .border_color(border_color)
                .bg(fill)
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |el| {
                    el.child(Icon::new(IconName::Check).size(px(12.0)).text_color(accent))
                }),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_BODY))
                .text_color(colors.text_primary)
                .child(label),
        )
}

/// Единое пустое состояние с иконкой, заголовком и пояснением.
pub fn empty_state(
    icon: LucideIcon,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    colors: &SurfaceColors,
) -> gpui_kit::Div {
    div()
        .flex_1()
        .p(px(Metrics::SPACE_6))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(Metrics::SPACE_2))
        .text_center()
        .child(
            div()
                .w(px(40.0))
                .h(px(40.0))
                .rounded(px(Metrics::RADIUS_LG))
                .bg(colors.elevated_bg)
                .border_1()
                .border_color(colors.separator)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(icon)
                        .size(px(Metrics::ICON_LG))
                        .text_color(colors.text_secondary),
                ),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_primary)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(380.0))
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_muted)
                .child(subtitle.into()),
        )
}

/// Единое состояние загрузки.
pub fn loading_state(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    colors: &SurfaceColors,
) -> gpui_kit::Div {
    div()
        .flex_1()
        .p(px(Metrics::SPACE_6))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(Metrics::SPACE_2))
        .text_center()
        .child(
            Icon::new(LucideIcon::LoaderCircle)
                .size(px(Metrics::ICON_LG))
                .text_color(colors.accent_text),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_BODY))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.text_primary)
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(Metrics::FONT_SECONDARY))
                .text_color(colors.text_muted)
                .child(subtitle.into()),
        )
}

/// Единое состояние ошибки внутри панели.
pub fn error_state(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    colors: &SurfaceColors,
) -> gpui_kit::Div {
    div()
        .flex_1()
        .p(px(Metrics::SPACE_4))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(Metrics::SPACE_2))
        .text_center()
        .child(
            div()
                .max_w(px(460.0))
                .p(px(Metrics::SPACE_4))
                .rounded(px(Metrics::RADIUS_LG))
                .bg(colors.danger_bg)
                .border_1()
                .border_color(colors.danger_border)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(Metrics::SPACE_1))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(Metrics::SPACE_2))
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(Metrics::ICON_MD))
                                .text_color(colors.danger),
                        )
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.danger)
                                .child(title.into()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_primary)
                        .child(message.into()),
                ),
        )
}

/// Оболочка модального диалога с удержанием фокуса (`focus_trap`), единой шапкой и кнопкой закрытия.
#[allow(clippy::too_many_arguments)]
pub fn modal_shell(
    id: impl Into<ElementId>,
    focus_handle: &FocusHandle,
    width: f32,
    title: impl Into<SharedString>,
    icon: Option<LucideIcon>,
    icon_color: Hsla,
    colors: &SurfaceColors,
    on_close: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> AnyElement {
    div()
        .w(px(width))
        .max_w_full()
        .max_h_full()
        .p(px(Metrics::SPACE_4))
        .rounded(px(Metrics::RADIUS_DIALOG))
        .bg(colors.elevated_bg)
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(Metrics::SPACE_3))
        .child(
            div()
                .flex_none()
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
                        .when_some(icon, |el, ic| {
                            el.child(
                                Icon::new(ic)
                                    .size(px(Metrics::ICON_MD))
                                    .text_color(icon_color),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(Metrics::FONT_DIALOG_TITLE))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text_primary)
                                .truncate()
                                .child(title.into()),
                        ),
                )
                .child(
                    icon_button("modal-close-btn", IconName::Close, "Close (Esc)")
                        .on_click(on_close),
                ),
        )
        .child(div().w_full().min_w_0().min_h_0().flex_1().child(body))
        .child(
            div()
                .flex_none()
                .pt(px(Metrics::SPACE_1))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(Metrics::SPACE_2))
                .child(footer),
        )
        .focus_trap(id, focus_handle)
        .into_any_element()
}

/// Компактное всплывающее уведомление (Toast), не перекрывающее основное поле работы.
pub fn toast_banner(
    kind: ToastKind,
    message: &str,
    colors: &SurfaceColors,
    on_dismiss: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let (bg, border, fg, icon) = match kind {
        ToastKind::Info => (
            colors.elevated_bg,
            colors.border,
            colors.accent_text,
            LucideIcon::Info,
        ),
        ToastKind::Success => (
            colors.success_bg,
            colors.success_border,
            colors.success,
            LucideIcon::Check,
        ),
        ToastKind::Warning => (
            colors.warning_bg,
            colors.warning_border,
            colors.warning,
            LucideIcon::ShieldAlert,
        ),
        ToastKind::Error => (
            colors.danger_bg,
            colors.danger_border,
            colors.danger,
            LucideIcon::Ban,
        ),
    };

    div()
        .id("toast-notification")
        .min_w(px(240.0))
        .max_w(px(460.0))
        .pl(px(Metrics::SPACE_3))
        .pr(px(Metrics::SPACE_1))
        .py(px(6.0))
        .rounded(px(Metrics::RADIUS_LG))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow_md()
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
                .child(Icon::new(icon).size(px(Metrics::ICON_SM)).text_color(fg))
                .child(
                    div()
                        .text_size(px(Metrics::FONT_SECONDARY))
                        .text_color(colors.text_primary)
                        .child(message.to_string()),
                ),
        )
        .child(
            icon_button("toast-dismiss-btn", IconName::Close, "Dismiss notification")
                .on_click(on_dismiss),
        )
        .into_any_element()
}
