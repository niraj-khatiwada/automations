//! The central permissions page. Every automation family shares these grants,
//! so this page is the single place to see and fix them.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, Icon,
    button::{Button, ButtonVariants},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::Automations;
use crate::bridge::PermissionKind;
use crate::ui;

impl Automations {
    pub(crate) fn permissions_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let permissions = self.engine.permissions;
        let accessibility = permissions.accessibility;
        let input_monitoring = permissions.input_monitoring;
        let post_events = permissions.post_events;
        let enabled = self.store.enabled_count();
        let fired: u64 = self
            .store
            .automations
            .iter()
            .map(|automation| self.engine.fire_count(&automation.id))
            .sum();

        let accessibility_action = if accessibility {
            "Open settings"
        } else {
            "Grant access"
        };
        let input_action = if input_monitoring {
            "Open settings"
        } else {
            "Grant access"
        };
        let post_action = if post_events {
            "Open settings"
        } else {
            "Request access"
        };

        let engine_state = if self.engine.running() {
            ("Listening", theme.success)
        } else if self.engine.status.error.is_some() {
            ("Stopped", theme.danger)
        } else {
            ("Not running", theme.muted_foreground)
        };

        let all_ready = accessibility && post_events;

        let mut rows = Vec::new();
        rows.push(permission_row(
            "permission-accessibility",
            IconName::Hand,
            "Accessibility",
            "Required. Lets Automations notice a mapped mouse button and press the key for you.",
            accessibility,
            accessibility_action,
            true,
            true,
            cx.listener(|this, _, _, cx| this.grant(PermissionKind::Accessibility, cx)),
            cx,
        ));
        rows.push(divider(theme.border));
        rows.push(permission_row(
            "permission-input",
            IconName::Mouse,
            "Input monitoring",
            "Optional on most Macs. It lets the listener observe buttons without changing them.",
            input_monitoring,
            input_action,
            false,
            true,
            cx.listener(|this, _, _, cx| this.grant(PermissionKind::InputMonitoring, cx)),
            cx,
        ));
        rows.push(divider(theme.border));
        rows.push(permission_row(
            "permission-post",
            IconName::Keyboard,
            "Send key presses",
            "Required. macOS checks that Automations may type the key your mapping sends.",
            post_events,
            post_action,
            false,
            !post_events,
            cx.listener(|this, _, _, cx| this.grant(PermissionKind::PostEvents, cx)),
            cx,
        ));

        let mut engine_card = v_flex()
            .w_full()
            .child(engine_row("Mouse listener", engine_state.0, engine_state.1))
            .child(divider(theme.border))
            .child(engine_row(
                "Mappings applied",
                &format!("{enabled} active"),
                theme.foreground,
            ))
            .child(divider(theme.border))
            .child(engine_row(
                "Fired this session",
                &format!("{fired} key presses"),
                theme.foreground,
            ))
            .child(divider(theme.border))
            .child(engine_row(
                "Swift bridge",
                if self.bridge_version.is_empty() {
                    "unknown"
                } else {
                    self.bridge_version.as_str()
                },
                theme.foreground,
            ));

        if self.engine.status.error.is_some() {
            engine_card = engine_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .p(px(14.))
                    .items_start()
                    .child(
                        Icon::new(IconName::Info)
                            .size(px(14.))
                            .mt(px(2.))
                            .text_color(theme.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(self.engine.error().unwrap_or("The engine stopped.")),
                    ),
            );
        }

        let content = v_flex()
            .w_full()
            .gap(px(16.))
            .pb(px(4.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("REQUIRED ACCESS"),
                    )
                    .child(ui::status_dot(if all_ready {
                        theme.success
                    } else {
                        theme.warning
                    }))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child(if all_ready {
                                "All set"
                            } else {
                                "Action needed"
                            }),
                    ),
            )
            .child(ui::card(cx).child(v_flex().w_full().children(rows)))
            .child(
                h_flex()
                    .w_full()
                    .pt(px(6.))
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("ENGINE"),
                    )
                    .child(
                        Button::new("restart-engine")
                            .ghost()
                            .compact()
                            .icon(IconName::RefreshCw)
                            .label("Restart")
                            .on_click(cx.listener(|this, _, _, cx| this.restart_engine(cx))),
                    ),
            )
            .child(ui::card(cx).child(engine_card))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                Icon::new(IconName::Lock)
                                    .size(px(14.))
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_semibold()
                                    .child("What this app can see"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("Automations watches only the mouse buttons you have mapped and never records keystrokes, screens or window contents. Mappings are evaluated on this Mac and are not sent anywhere."),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child("macOS ties each grant to this app bundle. Rebuilding the app can ask again. On newer Macs, macOS groups these grants under Privacy & Security → Device Control and Data Access."),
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
                            "Permissions",
                            "One place for every grant the automations need.",
                            Button::new("permissions-check")
                                .secondary()
                                .icon(IconName::RefreshCw)
                                .label("Check again")
                                .on_click(cx.listener(|this, _, _, cx| this.check_permissions(cx))),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("permissions-scroll")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(
                            h_flex().w_full().justify_center().items_start().child(
                                div()
                                    .w_full()
                                    .max_w(px(980.))
                                    .px(px(30.))
                                    .pb(px(26.))
                                    .child(content),
                            ),
                        ),
                ),
            )
    }
}

fn permission_row(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    description: &'static str,
    granted: bool,
    action_label: &'static str,
    primary: bool,
    show_action: bool,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (pill_bg, pill_fg, pill_label) = if granted {
        (theme.success.opacity(0.12), theme.success, "Granted")
    } else {
        (theme.warning.opacity(0.14), theme.warning, "Needed")
    };

    let mut action = Button::new(id)
        .icon(if granted {
            IconName::ExternalLink
        } else {
            IconName::ArrowRight
        })
        .label(action_label)
        .on_click(on_action);
    action = if primary && !granted {
        action.primary()
    } else {
        action.secondary()
    };

    h_flex()
        .w_full()
        .items_start()
        .gap(px(14.))
        .p(px(16.))
        .child(ui::icon_tile(
            icon,
            34.0,
            if granted {
                theme.success.opacity(0.10)
            } else {
                theme.warning.opacity(0.10)
            },
            if granted {
                theme.success
            } else {
                theme.warning
            },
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
                                .child(title),
                        )
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(pill_bg)
                                .text_size(px(9.))
                                .font_semibold()
                                .text_color(pill_fg)
                                .child(pill_label),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(theme.muted_foreground)
                        .whitespace_normal()
                        .child(description),
                ),
        )
        .when(show_action, |this| {
            this.child(div().flex_shrink_0().pt(px(2.)).child(action))
        })
        .into_any_element()
}

fn engine_row(label: &'static str, value: &str, color: Hsla) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .px(px(16.))
        .py(px(10.))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(color.opacity(0.85))
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_medium()
                .text_color(color)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn divider(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}
