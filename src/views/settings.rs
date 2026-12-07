//! The Settings page. It holds preferences that belong to the app as a whole
//! rather than to one automation family.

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

use crate::app::Automations;
use crate::ui;

impl Automations {
    pub(crate) fn settings_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let login = self.launch_at_login.clone();
        let menu_bar_icon = self.store.menu_bar_icon;
        let launch_in_menu_bar = self.store.launch_in_menu_bar;

        let (menu_status_label, menu_status_color) = if menu_bar_icon {
            ("On", theme.success)
        } else {
            ("Off", theme.muted_foreground)
        };

        let menu_description = if menu_bar_icon {
            "Show the Automations lightning icon in the menu bar. Use it to reopen this window or quit the app."
        } else {
            "The Automations icon is hidden. If you close this window, reopen the app from Applications, or use the Orca icon as a fallback."
        };

        let (status_label, status_color) = if login.requires_approval {
            ("Needs approval", theme.warning)
        } else if login.enabled {
            ("On", theme.success)
        } else if login.supported {
            ("Off", theme.muted_foreground)
        } else {
            ("Unavailable", theme.muted_foreground)
        };

        let description = if !login.bundled {
            "Start at login is available when Automations runs from its app bundle. Build it with `make app` and open it from Applications."
        } else if !login.supported {
            "macOS 13 or later is required to add Automations as a login item."
        } else {
            "Open Automations automatically after you log in to this Mac, so mouse mappings and speaker keep-alive are ready without launching it by hand."
        };

        let mut menu_bar_card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .child(ui::icon_tile(
                    IconName::Zap,
                    34.0,
                    if menu_bar_icon {
                        theme.primary.opacity(0.10)
                    } else {
                        theme.muted
                    },
                    if menu_bar_icon {
                        theme.primary
                    } else {
                        theme.muted_foreground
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
                                        .child("Automations menu bar icon"),
                                )
                                .child(
                                    div()
                                        .px(px(6.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(menu_status_color.opacity(0.12))
                                        .text_size(px(9.))
                                        .font_semibold()
                                        .text_color(menu_status_color)
                                        .child(menu_status_label),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child(menu_description),
                        ),
                )
                .child(
                    div().flex_shrink_0().pt(px(1.)).child(
                        Switch::new("menu-bar-icon")
                            .checked(menu_bar_icon)
                            .accessibility_label("Show the Automations icon in the menu bar")
                            .on_change(cx.listener(|this, visible: &bool, _, cx| {
                                this.set_menu_bar_icon(*visible, cx)
                            })),
                    ),
                ),
        );

        if !menu_bar_icon {
            menu_bar_card = menu_bar_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .p(px(14.))
                    .items_start()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(14.))
                            .mt(px(2.))
                            .flex_shrink_0()
                            .text_color(theme.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(theme.muted_foreground)
                            .whitespace_normal()
                            .child("With this off, closing the window leaves Automations running without its own menu bar icon. Reopen it from Applications, or turn the Orca icon on as a fallback."),
                    ),
            );
        }

        let mut startup_card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .child(ui::icon_tile(
                    IconName::Power,
                    34.0,
                    if login.enabled {
                        theme.success.opacity(0.10)
                    } else {
                        theme.muted
                    },
                    if login.enabled {
                        theme.success
                    } else {
                        theme.muted_foreground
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
                                        .child("Start at login"),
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
                                .child(description),
                        ),
                )
                .when(login.supported, |this| {
                    this.child(
                        div().flex_shrink_0().pt(px(1.)).child(
                            Switch::new("start-at-login")
                                .checked(login.enabled)
                                .accessibility_label("Start Automations at login")
                                .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                    this.set_launch_at_login(*enabled, cx)
                                })),
                        ),
                    )
                }),
        );

        if login.supported && login.enabled {
            let launch_in_menu_bar_description = if launch_in_menu_bar && !menu_bar_icon {
                "Keep the main window closed after logging in. Since the Automations menu bar icon is off, reopen it from Applications or the Orca icon."
            } else if launch_in_menu_bar {
                "Open only in the menu bar after logging in without showing the main window. Click the menu bar icon anytime to open it."
            } else {
                "Keep the main window closed after logging in and start only in the menu bar. With this off, the main window opens at login."
            };
            startup_card = startup_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(16.))
                    .p(px(16.))
                    .pl(px(64.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(12.))
                                    .font_medium()
                                    .text_color(theme.foreground)
                                    .child("Open in menu bar only"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(theme.muted_foreground)
                                    .whitespace_normal()
                                    .child(launch_in_menu_bar_description),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().pt(px(1.)).child(
                            Switch::new("launch-in-menu-bar")
                                .checked(launch_in_menu_bar)
                                .accessibility_label(
                                    "Open Automations in the menu bar only at login",
                                )
                                .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                    this.set_launch_in_menu_bar(*enabled, cx)
                                })),
                        ),
                    ),
            );
        }

        if login.supported && login.requires_approval {
            startup_card = startup_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .p(px(14.))
                    .items_start()
                    .child(
                        Icon::new(IconName::Info)
                            .size(px(14.))
                            .mt(px(2.))
                            .flex_shrink_0()
                            .text_color(theme.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(theme.muted_foreground)
                            .whitespace_normal()
                            .child("macOS is waiting for approval. Allow Automations in System Settings → General → Login Items, and it will start after your next login."),
                    )
                    .child(
                        Button::new("open-login-items")
                            .secondary()
                            .compact()
                            .icon(IconName::ExternalLink)
                            .label("Open Login Items")
                            .on_click(cx.listener(|this, _, _, cx| this.open_login_items(cx))),
                    ),
            );
        }

        if login.error.is_some() {
            let message = login.error.clone().unwrap_or_else(|| {
                "macOS could not update the login item. Try again from Applications.".to_string()
            });
            startup_card = startup_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .p(px(14.))
                    .items_start()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(14.))
                            .mt(px(2.))
                            .flex_shrink_0()
                            .text_color(theme.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(theme.muted_foreground)
                            .whitespace_normal()
                            .child(message),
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
                            .child("MENU BAR"),
                    )
                    .child(ui::status_dot(menu_status_color)),
            )
            .child(menu_bar_card)
            .child(ui::tip(
                "The Orca agent icon has its own switch on the Orca page. Turning this off only hides the Automations icon.",
                cx,
            ))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("STARTUP"),
                    )
                    .child(ui::status_dot(status_color)),
            )
            .child(startup_card)
            .child(ui::tip(
                "Start at login uses macOS Login Items. You can always turn it off here or in System Settings.",
                cx,
            ));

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
                            "Settings",
                            "How Automations behaves on this Mac.",
                            div(),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("settings-scroll")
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

fn divider(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}
