//! Orca agent status in the Automations menu bar.
//!
//! Orca owns its own menu bar item and macOS will not let another process
//! recolor it. When enabled, Automations creates a separate item with Orca's
//! template glyph and tints the whole glyph from Orca's CLI state.

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon,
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
    pub(crate) fn orca_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let orca = self.orca_menu_bar.clone();

        let (status_label, status_color) = if !orca.installed {
            ("Not installed", theme.warning)
        } else if !orca.enabled {
            ("Off", theme.muted_foreground)
        } else if !orca.running {
            ("Orca not running", theme.muted_foreground)
        } else {
            match orca.state.as_str() {
                "needs" => ("Needs you", theme.danger),
                "done" => ("Completed", theme.success),
                "working" => ("Working", theme.warning),
                _ => ("Idle", theme.muted_foreground),
            }
        };

        let description = if !orca.installed {
            "Orca was not found on this Mac. Install Orca, then return here to enable the status icon."
        } else if !orca.enabled {
            "Show a colored Orca icon in the menu bar while Automations is running. Open Orca or quit it from the icon's menu."
        } else if !orca.running {
            "The icon is ready. Open Orca and agent activity will appear here automatically."
        } else if orca.activity_only {
            "The icon appears when an agent starts working or needs you, and hides again after you focus Orca once nothing is running."
        } else {
            "The menu bar icon follows Orca's live agent state. Green clears when you focus Orca."
        };

        let mut card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .child(ui::icon_tile(
                    IconName::Bot,
                    34.0,
                    if orca.enabled {
                        theme.primary.opacity(0.10)
                    } else {
                        theme.muted
                    },
                    if orca.enabled {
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
                                        .child("Orca status icon"),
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
                        )
                        .when(orca.running && !orca.summary.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(10.5))
                                    .font_medium()
                                    .text_color(theme.foreground.opacity(0.8))
                                    .child(orca.summary.clone()),
                            )
                        }),
                )
                .child(
                    div().flex_shrink_0().pt(px(1.)).child(
                        Switch::new("orca-menu-bar")
                            .checked(orca.installed && orca.enabled)
                            .disabled(!orca.installed)
                            .accessibility_label("Show Orca agent status in the menu bar")
                            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                this.set_orca_menu_bar(*enabled, cx)
                            })),
                    ),
                ),
        );

        if orca.installed && orca.enabled {
            let activity_description = if orca.activity_only && orca.running && !orca.visible {
                "Currently hidden. It will appear as soon as an agent starts working or needs you."
            } else {
                "Keep the icon out of the menu bar until an agent starts working or needs you. After a run finishes, it stays visible until you focus Orca."
            };
            card = card.child(divider(theme.border)).child(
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
                                    .child("Only show on agent activity"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(theme.muted_foreground)
                                    .whitespace_normal()
                                    .child(activity_description),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().pt(px(1.)).child(
                            Switch::new("orca-activity-only")
                                .checked(orca.activity_only)
                                .accessibility_label("Only show the Orca icon on agent activity")
                                .on_change(cx.listener(|this, activity_only: &bool, _, cx| {
                                    this.set_orca_activity_only(*activity_only, cx)
                                })),
                        ),
                    ),
            );
            card = card.child(divider(theme.border)).child(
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
                                    .child("Show failed turns in red"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(theme.muted_foreground)
                                    .whitespace_normal()
                                    .child("Count a failed or interrupted turn as needing attention. Failures clear after you focus Orca. Turn this off to ignore chat errors entirely."),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().pt(px(1.)).child(
                            Switch::new("orca-show-errors")
                                .checked(orca.show_errors)
                                .accessibility_label("Show failed Orca turns in red")
                                .on_change(cx.listener(|this, show: &bool, _, cx| {
                                    this.set_orca_show_errors(*show, cx)
                                })),
                        ),
                    ),
            );
        }

        if !orca.installed {
            card = card.child(divider(theme.border)).child(callout(
                IconName::Info,
                theme.warning,
                "Orca was not found at /Applications/Orca.app. The option becomes available after installation.",
                None,
                cx,
            ));
        } else if !orca.running {
            card = card.child(divider(theme.border)).child(callout(
                IconName::Info,
                theme.muted_foreground,
                "Orca is not running. The menu bar icon can start it, and will show agent activity once it is open.",
                Some(
                    Button::new("orca-open-page")
                        .secondary()
                        .compact()
                        .icon(IconName::ExternalLink)
                        .label("Open Orca")
                        .on_click(cx.listener(|this, _, _, cx| this.open_orca(cx))),
                ),
                cx,
            ));
        }

        if let Some(error) = &orca.error {
            card = card.child(divider(theme.border)).child(callout(
                IconName::TriangleAlert,
                theme.danger,
                error,
                None,
                cx,
            ));
        }

        let red_description = if orca.show_errors {
            "An agent is waiting, blocked, or a turn failed."
        } else {
            "An agent is waiting or blocked. Failed turns are ignored."
        };

        let colors = v_flex()
            .w_full()
            .child(legend_row(theme.danger, "Red", red_description, cx))
            .child(divider(theme.border))
            .child(legend_row(
                theme.warning,
                "Yellow",
                "At least one agent is working.",
                cx,
            ))
            .child(divider(theme.border))
            .child(legend_row(
                theme.success,
                "Green",
                "An agent finished since you last focused Orca.",
                cx,
            ))
            .child(divider(theme.border))
            .child(legend_row(
                theme.muted_foreground,
                "Normal",
                "Idle, all caught up, or Orca is not running.",
                cx,
            ));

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
                    .child(ui::status_dot(status_color)),
            )
            .child(card)
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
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
                                    .child("COLORS"),
                            )
                            .child(
                                Button::new("orca-refresh")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::RefreshCw)
                                    .label("Refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_orca_status(cx)
                                    })),
                            ),
                    )
                    .child(ui::card(cx).child(colors)),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("MENU ITEMS"),
                    )
                    .child(
                        ui::card(cx)
                            .child(menu_row(
                                "Open Automations",
                                "Reopen this window from the Orca icon.",
                                cx,
                            ))
                            .child(divider(theme.border))
                            .child(menu_row("Open Orca", "Open or bring Orca to the front.", cx))
                            .child(divider(theme.border))
                            .child(menu_row(
                                "Quit Orca",
                                "Ask the running Orca app to quit.",
                                cx,
                            )),
                    ),
            )
            .child(ui::tip(
                "If Orca's own menu bar icon is still visible, turn it off in Orca → Settings → Appearance. This icon belongs to Automations and is available while the app is running.",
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
                            "Orca",
                            "Agent status without leaving the menu bar.",
                            Button::new("orca-open")
                                .secondary()
                                .icon(IconName::ExternalLink)
                                .label("Open Orca")
                                .on_click(cx.listener(|this, _, _, cx| this.open_orca(cx))),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("orca-scroll")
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

fn legend_row(color: Hsla, label: &'static str, description: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .items_start()
        .gap(px(12.))
        .p(px(14.))
        .child(div().pt(px(4.)).child(ui::status_dot(color)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(label),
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
        .into_any_element()
}

fn menu_row(title: &'static str, description: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .items_start()
        .gap(px(12.))
        .p(px(14.))
        .child(
            Icon::new(IconName::ChevronRight)
                .size(px(13.))
                .mt(px(2.))
                .text_color(theme.muted_foreground),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(title),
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
        .into_any_element()
}

fn callout(
    icon: IconName,
    color: Hsla,
    message: &str,
    action: Option<Button>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .gap(px(10.))
        .p(px(14.))
        .items_start()
        .child(
            Icon::new(icon)
                .size(px(14.))
                .mt(px(2.))
                .flex_shrink_0()
                .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.muted_foreground)
                .whitespace_normal()
                .child(message.to_string()),
        )
        .when_some(action, |this, action| this.child(action))
        .into_any_element()
}

fn divider(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}
