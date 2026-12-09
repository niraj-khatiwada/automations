//! The Pin to Top page. The window picker lives in the status menu; this page
//! owns the global shortcut that pins or unpins the focused window.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, Icon,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::ScrollableElement as _,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{Automations, KeyCaptureTarget};
use crate::model::KeyAction;
use crate::ui;

impl Automations {
    pub(crate) fn pin_to_top_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hotkey = self.store.pin_to_top_hotkey;
        let error = self.pin_hotkey_error.clone();
        let capturing = self.key_capture == Some(KeyCaptureTarget::PinToTop);

        let status_label = if error.is_some() {
            "Needs attention"
        } else {
            "On"
        };
        let status_color = if error.is_some() {
            theme.warning
        } else {
            theme.success
        };

        let show_all = self.store.pin_show_on_all_spaces;
        let spaces_description = if show_all {
            "Pinned windows stay visible on every workspace. When a window is \
             moved off-screen, the mirror stays at its last visible frame and \
             keeps updating."
        } else {
            "Pinned windows are only visible on the workspace where the window \
             is currently on screen."
        };

        let spaces_card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .child(ui::icon_tile(
                    IconName::Monitor,
                    34.0,
                    theme.primary.opacity(0.10),
                    theme.primary,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child("Show on all spaces"),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child(spaces_description),
                        ),
                )
                .child(
                    div().flex_shrink_0().pt(px(1.)).child(
                        Switch::new("pin-show-on-all-spaces")
                            .checked(show_all)
                            .accessibility_label("Show pinned windows on all spaces")
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.set_pin_show_on_all_spaces(*on, cx)
                            })),
                    ),
                ),
        );

        let card = ui::card(cx)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(14.))
                    .p(px(16.))
                    .child(ui::icon_tile(
                        IconName::Pin,
                        34.0,
                        theme.primary.opacity(0.10),
                        theme.primary,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_semibold()
                                            .text_color(theme.foreground)
                                            .child("Global shortcut"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.))
                                            .rounded(px(4.))
                                            .bg(status_color.opacity(0.12))
                                            .text_size(px(9.))
                                            .font_semibold()
                                            .text_color(status_color)
                                            .child(status_label),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(theme.muted_foreground)
                                    .whitespace_normal()
                                    .child(
                                        "Press this shortcut anywhere to pin or unpin the \
                                         window you are using. The default is ⌘⇧P.",
                                    ),
                            ),
                    ),
            )
            .child(divider(theme.border))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(16.))
                    .child(field_label("SHORTCUT", cx))
                    .child(self.pin_hotkey_field(hotkey, capturing, cx))
                    .when_some(error, |this, message| {
                        this.child(
                            h_flex()
                                .w_full()
                                .items_start()
                                .gap(px(8.))
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(13.))
                                        .mt(px(1.))
                                        .flex_shrink_0()
                                        .text_color(theme.warning),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(10.5))
                                        .line_height(px(15.))
                                        .text_color(theme.warning)
                                        .whitespace_normal()
                                        .child(message),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(10.))
                                    .line_height(px(14.))
                                    .text_color(theme.muted_foreground)
                                    .child("Click the field, then press the shortcut you want."),
                            )
                            .child(
                                Button::new("pin-reset-shortcut")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::RotateCcw)
                                    .label("Reset to ⌘⇧P")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_pin_to_top_hotkey(cx)
                                    })),
                            ),
                    ),
            );

        v_flex()
            .size_full()
            .h_full()
            .child(
                h_flex().w_full().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(980.))
                        .px(px(30.))
                        .pt(px(28.))
                        .pb(px(18.))
                        .child(ui::page_header(
                            "Pin to Top",
                            "Pin the focused window from anywhere.",
                            div(),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("pin-to-top-scroll")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(
                            h_flex().w_full().justify_center().items_start().child(
                                div()
                                    .w_full()
                                    .max_w(px(980.))
                                    .px(px(30.))
                                    .pb(px(26.))
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .gap(px(16.))
                                            .child(spaces_card)
                                            .child(card),
                                    ),
                            ),
                        ),
                ),
            )
    }

    fn pin_hotkey_field(
        &self,
        action: KeyAction,
        capturing: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();

        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .id("pin-hotkey-field")
                    .w_full()
                    .p(px(10.))
                    .rounded(px(9.))
                    .role(Role::Button)
                    .aria_label("Pin to Top global shortcut")
                    .border_1()
                    .border_color(if capturing {
                        theme.primary
                    } else {
                        theme.border
                    })
                    .bg(if capturing {
                        theme.primary.opacity(0.08)
                    } else {
                        theme.colors.list
                    })
                    .cursor_pointer()
                    .track_focus(self.capture_focus(KeyCaptureTarget::PinToTop))
                    .on_key_down(
                        cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            this.captured_key(event, cx)
                        }),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_key_capture(KeyCaptureTarget::PinToTop, window, cx)
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .children(
                                action
                                    .modifiers
                                    .labels()
                                    .into_iter()
                                    .map(|glyph| ui::keycap(glyph, cx).into_any_element()),
                            )
                            .child(ui::keycap(action.key.glyph(), cx))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(if capturing {
                                        "Press any key…"
                                    } else {
                                        "Click to change"
                                    }),
                            ),
                    ),
            )
            .when(capturing, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.))
                                .line_height(px(14.))
                                .text_color(theme.muted_foreground)
                                .child("Listening for one key press. Modifiers are included."),
                        )
                        .child(
                            Button::new("pin-hotkey-cancel")
                                .ghost()
                                .compact()
                                .label("Cancel")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.cancel_key_capture(cx)),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}

fn divider(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}

fn field_label(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(9.5))
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
