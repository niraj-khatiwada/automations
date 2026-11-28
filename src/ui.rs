//! Small presentation pieces shared by the pages: navigation rows, chips,
//! keycaps and status dots. Keeping them here makes spacing and colour
//! decisions consistent across every automation section.

use crate::branding::APP_NAME;
use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, Icon,
    button::{Button, ButtonVariants},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// App mark with the product name, used at the top of the sidebar.
pub fn brand(cx: &App) -> impl IntoElement {
    h_flex()
        .gap(px(10.))
        .child(
            div()
                .size(px(28.))
                .rounded(px(8.))
                .bg(cx.theme().primary)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Zap)
                        .size(px(15.))
                        .text_color(cx.theme().primary_foreground),
                ),
        )
        .child(
            v_flex()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_semibold()
                        .text_color(cx.theme().sidebar_foreground)
                        .child(APP_NAME),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(cx.theme().muted_foreground)
                        .child("AI + everyday automations"),
                ),
        )
}

pub fn section_label(label: &'static str, cx: &App) -> impl IntoElement {
    div()
        .px(px(10.))
        .pb(px(6.))
        .text_size(px(10.))
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(label)
}

pub fn nav_item(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    active: bool,
    soon: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let text_color = if active {
        theme.sidebar_accent_foreground
    } else if soon {
        theme.muted_foreground
    } else {
        theme.sidebar_foreground
    };

    let mut item = h_flex()
        .id(id)
        .h(px(32.))
        .w_full()
        .px(px(10.))
        .gap(px(9.))
        .rounded(px(7.))
        .text_size(px(12.5))
        .font_medium()
        .text_color(text_color)
        .role(Role::Button)
        .aria_label(label)
        .when(active, |this| this.bg(theme.sidebar_accent))
        .when(!active && !soon, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(theme.sidebar_accent.opacity(0.55)))
        })
        .child(Icon::new(icon).size(px(15.)).text_color(text_color))
        .child(div().flex_1().child(label));

    if soon {
        item = item.child(
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(theme.muted.opacity(0.65))
                .text_size(px(9.))
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child("SOON"),
        );
    } else {
        item = item.on_click(on_click);
    }

    item
}

pub fn status_dot(color: Hsla) -> impl IntoElement {
    div().size(px(6.)).rounded_full().bg(color)
}

pub fn icon_tile(
    icon: IconName,
    size: f32,
    background: Hsla,
    foreground: Hsla,
) -> impl IntoElement {
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(px(size * 0.27))
        .bg(background)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(px(size * 0.46)).text_color(foreground))
}

pub fn keycap(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let text: SharedString = text.into();
    div()
        .h(px(22.))
        .min_w(px(22.))
        .px(px(6.))
        .rounded(px(5.))
        .bg(cx.theme().muted)
        .border_1()
        .border_color(cx.theme().border)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font_medium()
        .text_color(cx.theme().foreground)
        .child(text)
}

/// A keycap in an inverted, higher-contrast style for the mapping preview.
pub fn strong_keycap(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    div()
        .h(px(30.))
        .min_w(px(30.))
        .px(px(8.))
        .rounded(px(7.))
        .bg(cx.theme().foreground)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .font_semibold()
        .text_color(cx.theme().background)
        .child(text.into())
}

/// A selectable pill used for triggers, keys and modifiers.
pub fn choice_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let label: SharedString = label.into();

    let mut chip = div()
        .id(id)
        .h(px(30.))
        .px(px(10.))
        .rounded(px(7.))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .text_size(px(12.))
        .font_medium()
        .text_color(theme.foreground)
        .border_color(theme.border)
        .bg(theme.background);

    if selected {
        chip = chip
            .bg(theme.primary)
            .border_color(theme.primary)
            .text_color(theme.primary_foreground);
    } else if !disabled {
        chip = chip.cursor_pointer().hover(|style| style.bg(theme.muted));
    }

    if disabled {
        chip.opacity(0.35).child(label)
    } else {
        chip.on_click(on_click).child(label)
    }
}

/// A labelled switch row: title, description and the control on the right.
pub fn switch_row(
    id: impl Into<ElementId>,
    title: &'static str,
    description: &'static str,
    checked: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap(px(16.))
        .items_start()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .text_size(px(12.5))
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .whitespace_normal()
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(description),
                ),
        )
        .child(
            div().flex_shrink_0().pt(px(1.)).child(
                Switch::new(id)
                    .checked(checked)
                    .accessibility_label(title)
                    .on_change(on_change),
            ),
        )
}

pub fn tip(text: &'static str, cx: &App) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap(px(8.))
        .items_start()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(cx.theme().muted_foreground)
        .child(
            Icon::new(IconName::Info)
                .size(px(13.))
                .mt(px(1.))
                .flex_shrink_0(),
        )
        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
}

/// Wraps content in the standard page header.
pub fn page_header(
    title: &'static str,
    subtitle: &'static str,
    actions: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(24.))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .w_full()
                        .text_size(px(22.))
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(subtitle),
                ),
        )
        .child(div().flex_shrink_0().child(actions))
}

/// Standard bordered surface.
pub fn card(cx: &App) -> Div {
    div()
        .w_full()
        .rounded(px(12.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().colors.list)
}

#[allow(dead_code)]
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    tooltip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .compact()
        .icon(icon)
        .tooltip(tooltip)
        .on_click(on_click)
}
