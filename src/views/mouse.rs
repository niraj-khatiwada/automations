//! The Mouse page and its mapping editor.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    input::Input,
    scroll::ScrollableElement as _,
    slider::Slider,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::{Automations, KeyCaptureTarget, Modifier, Page};
use crate::bridge::{MouseDevice, PermissionKind};
use crate::model::{
    Automation, DEFAULT_LONG_PRESS_DELAY_MS, KeyAction, MAX_POINTER_SPEED, MAX_SCROLL_SPEED,
    MIN_POINTER_SPEED, MIN_SCROLL_SPEED, MouseTrigger,
};
use crate::ui;

impl Automations {
    pub(crate) fn mouse_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let enabled = self.store.enabled_count();
        let total = self.store.automations.len();

        let can_add = !self.store.all_triggers_used();
        let mut new_button = Button::new("new-mapping")
            .primary()
            .small()
            .icon(IconName::Plus)
            .label("New mapping")
            .on_click(cx.listener(|this, _, window, cx| this.add_mapping(window, cx)));
        if !can_add {
            new_button = new_button
                .disabled(true)
                .tooltip("All six mouse buttons already have a mapping");
        }

        let mut banner = Vec::new();
        if let Some(element) = self.permission_banner(cx) {
            banner.push(element);
        }

        let cards: Vec<AnyElement> = self
            .store
            .automations
            .iter()
            .map(|automation| self.mapping_card(automation, cx))
            .collect();

        let list: AnyElement = if cards.is_empty() {
            v_flex()
                .w_full()
                .items_center()
                .gap(px(10.))
                .py(px(56.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .child(ui::icon_tile(
                    IconName::Mouse,
                    46.0,
                    theme.muted,
                    theme.muted_foreground,
                ))
                .child(
                    div()
                        .pt(px(4.))
                        .text_size(px(14.))
                        .font_semibold()
                        .child("No mouse mappings yet"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child("Turn a mouse button into a key press."),
                )
                .child(
                    Button::new("empty-new")
                        .secondary()
                        .label("New mapping")
                        .on_click(cx.listener(|this, _, window, cx| this.add_mapping(window, cx))),
                )
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .gap(px(8.))
                .children(cards)
                .into_any_element()
        };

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
                            "Mouse",
                            "Turn a mouse button into a key press, anywhere on your Mac.",
                            new_button,
                            cx,
                        )),
                ),
            )
            .child(
                h_flex().w_full().flex_1().min_h_0().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(980.))
                        .h_full()
                        .px(px(30.))
                        .pb(px(26.))
                        .child(
                            div()
                                .id("mouse-scroll")
                                .h_full()
                                .overflow_y_scrollbar()
                                .child(
                                    v_flex()
                                        .w_full()
                                        .gap(px(16.))
                                        .pb(px(4.))
                                        .children(banner)
                                        .child(self.mouse_device_section(cx))
                                        .child(self.mouse_speed_section(cx))
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .font_semibold()
                                                        .text_color(theme.muted_foreground)
                                                        .child("MAPPINGS"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "{enabled} enabled · {total} total"
                                                        )),
                                                ),
                                        )
                                        .child(list),
                                ),
                        ),
                ),
            )
    }

    fn mouse_speed_section(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let pointer = self.pointer_speed_slider.read(cx).value().end();
        let scroll = self.scroll_slider.read(cx).value().end();
        let pointer_value = if self.pointer_speed_available {
            format!("{pointer:.2}")
        } else {
            "—".to_string()
        };
        let scroll_value = format!("{scroll:.2}×");

        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("SPEED"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child("External mouse only"),
                    ),
            )
            .child(
                ui::card(cx).child(
                    v_flex()
                        .w_full()
                        .gap(px(14.))
                        .p(px(16.))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_semibold()
                                                .child("Pointer speed"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child(pointer_value),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .whitespace_normal()
                                        .child("Cursor movement. Trackpad acceleration is untouched."),
                                )
                                .child(
                                    Slider::new(&self.pointer_speed_slider)
                                        .horizontal()
                                        .w_full()
                                        .disabled(!self.pointer_speed_available)
                                        .accessibility_label("External mouse pointer speed"),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .text_size(px(9.5))
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{MIN_POINTER_SPEED:.2}  Slowest"))
                                        .child(format!("{MAX_POINTER_SPEED:.2}  Fastest")),
                                )
                                .when(!self.pointer_speed_available, |this| {
                                    this.child(ui::tip(
                                        "Connect an external mouse to change pointer speed.",
                                        cx,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(1.))
                                .bg(theme.border),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(6.))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_semibold()
                                                .child("Scroll speed"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .font_semibold()
                                                .text_color(theme.foreground)
                                                .child(scroll_value),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .whitespace_normal()
                                        .child("Wheel scrolling. Trackpad and Magic Mouse pass through unchanged."),
                                )
                                .child(
                                    Slider::new(&self.scroll_slider)
                                        .horizontal()
                                        .w_full()
                                        .accessibility_label("External mouse scroll speed"),
                                )
                                .child(
                                    h_flex()
                                        .w_full()
                                        .justify_between()
                                        .text_size(px(9.5))
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{MIN_SCROLL_SPEED:.2}×  Slower"))
                                        .child("1.00×  Normal")
                                        .child(format!("{MAX_SCROLL_SPEED:.2}×  Faster")),
                                ),
                        )
                        .child(ui::tip(
                            "Changes apply live. Trackpad scrolling and acceleration are left alone.",
                            cx,
                        )),
                ),
            )
            .into_any_element()
    }

    fn mouse_device_section(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let devices = &self.mouse_devices;
        let count = match devices.len() {
            0 => "No external mouse".to_string(),
            1 => "1 connected".to_string(),
            n => format!("{n} connected"),
        };

        let mut rows = Vec::new();
        for (index, device) in devices.iter().enumerate() {
            if index > 0 {
                rows.push(hairline(theme.border));
            }
            rows.push(mouse_device_row(device, cx));
        }

        let body: AnyElement = if rows.is_empty() {
            h_flex()
                .w_full()
                .gap(px(12.))
                .p(px(16.))
                .items_center()
                .child(ui::icon_tile(
                    IconName::Mouse,
                    34.0,
                    theme.muted,
                    theme.muted_foreground,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_semibold()
                                .child("No external mouse detected"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child("Mappings still apply to whatever pointer you connect."),
                        ),
                )
                .into_any_element()
        } else {
            v_flex().w_full().children(rows).into_any_element()
        };

        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("CONNECTED MOUSE"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.muted_foreground)
                            .child(count),
                    ),
            )
            .child(
                ui::card(cx).child(
                    v_flex()
                        .w_full()
                        .child(body)
                        .child(hairline(theme.border))
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(6.))
                                .p(px(12.))
                                .items_center()
                                .child(
                                    Icon::new(IconName::Info)
                                        .size(px(12.))
                                        .text_color(theme.muted_foreground),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(10.5))
                                        .text_color(theme.muted_foreground)
                                        .whitespace_normal()
                                        .child("Mappings are global — the same button mapping applies to every connected mouse."),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }

    fn permission_banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();

        let (icon, title, body, primary_label, primary_action, danger) = if !self
            .engine
            .permissions
            .accessibility
        {
            (
                IconName::ShieldAlert,
                "Accessibility access is needed",
                "macOS needs your permission before Automations can watch a mouse button and press the key for you. Nothing you type is recorded.",
                "Open System Settings",
                BannerAction::Grant(PermissionKind::Accessibility),
                false,
            )
        } else if !self.engine.permissions.post_events {
            (
                IconName::ShieldAlert,
                "Key sending is blocked",
                "Accessibility is on, but macOS is still blocking synthetic key presses. Grant post-event access to let mappings type for you.",
                "Request access",
                BannerAction::Grant(PermissionKind::PostEvents),
                true,
            )
        } else if let Some(error) = self.engine.error() {
            if self.engine.running() {
                return None;
            }
            (
                IconName::CircleAlert,
                "The mouse engine is not running",
                error,
                "Restart engine",
                BannerAction::Restart,
                true,
            )
        } else {
            return None;
        };

        let tint = if danger { theme.danger } else { theme.warning };

        let primary = match primary_action {
            BannerAction::Grant(kind) => Button::new("banner-grant")
                .primary()
                .icon(IconName::ExternalLink)
                .label(primary_label)
                .on_click(cx.listener(move |this, _, _, cx| this.grant(kind, cx))),
            BannerAction::Restart => Button::new("banner-restart")
                .primary()
                .icon(IconName::RefreshCw)
                .label(primary_label)
                .on_click(cx.listener(|this, _, _, cx| this.restart_engine(cx))),
        };

        Some(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .rounded(px(12.))
                .border_1()
                .border_color(tint.opacity(0.35))
                .bg(tint.opacity(0.07))
                .child(ui::icon_tile(icon, 34.0, tint.opacity(0.14), tint))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_semibold()
                                .text_color(theme.foreground)
                                .child(title),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child(body),
                        ),
                )
                .child(
                    v_flex()
                        .flex_shrink_0()
                        .gap(px(6.))
                        .items_end()
                        .child(primary)
                        .child(
                            Button::new("banner-check")
                                .ghost()
                                .label("Check again")
                                .on_click(cx.listener(|this, _, _, cx| this.check_permissions(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn mapping_card(&self, automation: &Automation, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let id = automation.id.clone();
        let selected = self.selected.as_deref() == Some(id.as_str());
        let enabled = automation.enabled;
        let count = self.engine.fire_count(&id);
        let last = self.engine.last_fired(&id).map(relative_time);

        let trigger_icon = match automation.trigger {
            MouseTrigger::Middle => IconName::Mouse,
            MouseTrigger::Back => IconName::MouseLeft,
            MouseTrigger::Forward => IconName::MouseRight,
            _ => IconName::Mouse,
        };

        let open_id = id.clone();
        let switch_id = id.clone();
        let edit_id = id.clone();

        let subtitle = h_flex()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child(automation.trigger.label()),
            )
            .child(
                Icon::new(IconName::ArrowRight)
                    .size(px(12.))
                    .text_color(theme.muted_foreground.opacity(0.7)),
            )
            .child(action_keycaps(automation.key, cx));

        let meta = match (count, last) {
            (0, _) => "Not fired yet".to_string(),
            (count, Some(last)) => format!("{count} fires · {last}"),
            (count, None) => format!("{count} fires"),
        };

        div()
            .id(format!("mapping-card-{id}"))
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(if selected {
                theme.primary
            } else {
                theme.border
            })
            .bg(theme.colors.list)
            .hover(|style| style.bg(theme.colors.list_hover))
            .child(
                h_flex()
                    .w_full()
                    .p(px(13.))
                    .gap(px(12.))
                    .items_center()
                    .child(
                        h_flex()
                            .id(format!("open-mapping-{id}"))
                            .flex_1()
                            .min_w_0()
                            .gap(px(12.))
                            .items_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_editor(open_id.clone(), window, cx)
                            }))
                            .child(ui::icon_tile(
                                trigger_icon,
                                38.0,
                                theme.muted,
                                theme.foreground,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(5.))
                                    .child(
                                        h_flex()
                                            .gap(px(7.))
                                            .child(
                                                div()
                                                    .text_size(px(13.))
                                                    .font_semibold()
                                                    .text_color(if enabled {
                                                        theme.foreground
                                                    } else {
                                                        theme.muted_foreground
                                                    })
                                                    .child(automation.name.clone()),
                                            )
                                            .when(!enabled, |this| {
                                                this.child(
                                                    div()
                                                        .px(px(5.))
                                                        .py(px(1.))
                                                        .rounded(px(4.))
                                                        .bg(theme.muted)
                                                        .text_size(px(8.5))
                                                        .font_semibold()
                                                        .text_color(theme.muted_foreground)
                                                        .child("OFF"),
                                                )
                                            }),
                                    )
                                    .child(subtitle)
                                    .when_some(automation.long_press, |this, action| {
                                        this.child(
                                            h_flex()
                                                .gap(px(4.))
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "Hold {} ms",
                                                            automation.long_press_delay_ms
                                                        )),
                                                )
                                                .child(
                                                    Icon::new(IconName::ArrowRight)
                                                        .size(px(10.))
                                                        .text_color(
                                                            theme.muted_foreground.opacity(0.7),
                                                        ),
                                                )
                                                .child(action_keycaps(action, cx)),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.))
                            .text_color(theme.muted_foreground)
                            .child(meta),
                    )
                    .child(
                        div().flex_shrink_0().child(
                            Switch::new(format!("mapping-switch-{switch_id}"))
                                .checked(enabled)
                                .accessibility_label(format!("Enable {}", automation.name))
                                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                    this.set_enabled(&switch_id, *checked, cx)
                                })),
                        ),
                    )
                    .child(
                        Button::new(format!("edit-mapping-{edit_id}"))
                            .ghost()
                            .compact()
                            .icon(IconName::ChevronRight)
                            .tooltip("Edit mapping")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_editor(edit_id.clone(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn mouse_details(&mut self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let enabled = self.store.enabled_count();
        let total = self.store.automations.len();
        let fired: u64 = self
            .store
            .automations
            .iter()
            .map(|automation| self.engine.fire_count(&automation.id))
            .sum();
        let status = self.engine.summary(enabled);
        let color = self.status_color(cx);
        let accessibility = self.engine.permissions.accessibility;
        let post_events = self.engine.permissions.post_events;

        v_flex()
            .w(px(352.))
            .h_full()
            .flex_shrink_0()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .h(px(58.))
                    .flex_shrink_0()
                    .px(px(18.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .child("Mouse"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground)
                                    .child("Section overview"),
                            ),
                    ),
            )
            .child(
                div()
                    .id("mouse-details-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .p(px(18.))
                            .gap(px(20.))
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(10.))
                                    .p(px(16.))
                                    .rounded(px(12.))
                                    .bg(theme.group_box)
                                    .child(
                                        h_flex()
                                            .gap(px(12.))
                                            .child(ui::icon_tile(
                                                IconName::Mouse,
                                                36.0,
                                                theme.background,
                                                theme.foreground,
                                            ))
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap(px(2.))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_semibold()
                                                            .child("Mouse engine"),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .gap(px(6.))
                                                            .child(ui::status_dot(color))
                                                            .child(
                                                                div()
                                                                    .text_size(px(10.5))
                                                                    .text_color(
                                                                        theme.muted_foreground,
                                                                    )
                                                                    .child(status),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.muted_foreground)
                                            .whitespace_normal()
                                            .child(
                                                "Mappings are global: they work in every app while Automations is open.",
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(detail_stat(total.to_string(), "Mappings", cx))
                                    .child(detail_stat(enabled.to_string(), "Enabled", cx))
                                    .child(detail_stat(fired.to_string(), "Fired", cx)),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(field_label("HOW IT WORKS", cx))
                                    .child(step(
                                        "1",
                                        "Map a button",
                                        "Pick a mouse button and the key it should send.",
                                        cx,
                                    ))
                                    .child(step(
                                        "2",
                                        "Press it anywhere",
                                        "The original click is swallowed, so only the key goes through.",
                                        cx,
                                    ))
                                    .child(step(
                                        "3",
                                        "The key lands in the active app",
                                        "No app-specific setup, and nothing leaves this Mac.",
                                        cx,
                                    )),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(field_label("PERMISSIONS", cx))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(10.))
                                            .p(px(14.))
                                            .rounded(px(10.))
                                            .border_1()
                                            .border_color(theme.border)
                                            .bg(theme.colors.list)
                                            .child(ui::status_dot(if accessibility
                                                && post_events
                                            {
                                                theme.success
                                            } else {
                                                theme.warning
                                            }))
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .gap(px(1.))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .font_medium()
                                                            .child(if accessibility && post_events {
                                                                "Access granted"
                                                            } else {
                                                                "Access needed"
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.))
                                                            .text_color(theme.muted_foreground)
                                                            .child("Accessibility & key sending"),
                                                    ),
                                            )
                                            .child(
                                                Button::new("details-permissions")
                                                    .ghost()
                                                    .compact()
                                                    .label("Manage")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.set_page(Page::Permissions, cx)
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                ui::tip(
                                    "Tip: open a mapping, click its key field, then press the key you want.",
                                    cx,
                                ),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn inspector(&mut self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let Some(id) = self.selected.clone() else {
            return div().into_any_element();
        };
        let Some(automation) = self.store.get(&id).cloned() else {
            return div().into_any_element();
        };

        let enabled = automation.enabled;
        let trigger = automation.trigger;
        let key = automation.key;
        let long_press = automation.long_press;
        let swallow = automation.swallow;
        let count = self.engine.fire_count(&id);
        let last = self.engine.last_fired(&id).map(relative_time);
        let confirming = self.confirm_delete_for.as_deref() == Some(id.as_str());

        let mut trigger_rows = Vec::new();
        for row in MouseTrigger::ALL.chunks(2) {
            let mut chips = Vec::new();
            for candidate in row {
                let candidate = *candidate;
                let used = self.store.trigger_used_by_other(candidate, &id);
                let chip_id = id.clone();
                chips.push(div().flex_1().child(ui::choice_chip(
                    format!("trigger-{}-{}", id, candidate.button()),
                    candidate.short_label(),
                    candidate == trigger,
                    used,
                    cx.listener(move |this, _, _, cx| this.set_trigger(&chip_id, candidate, cx)),
                    cx,
                )));
            }
            trigger_rows.push(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .children(chips)
                    .into_any_element(),
            );
        }

        let short_key_field = self.key_capture_field(&id, KeyCaptureTarget::Short, key, cx);
        let long_key_field = long_press
            .map(|action| self.key_capture_field(&id, KeyCaptureTarget::LongPress, action, cx));

        let modifier_chips = [
            (Modifier::Control, "ctrl", key.modifiers.control),
            (Modifier::Option, "opt", key.modifiers.option),
            (Modifier::Shift, "shift", key.modifiers.shift),
            (Modifier::Command, "cmd", key.modifiers.command),
        ]
        .into_iter()
        .map(|(modifier, glyph, selected)| {
            let chip_id = id.clone();
            div().flex_1().child(ui::choice_chip(
                format!("modifier-{id}-{glyph}"),
                glyph,
                selected,
                false,
                cx.listener(move |this, _, _, cx| this.toggle_modifier(&chip_id, modifier, cx)),
                cx,
            ))
        })
        .collect::<Vec<_>>();

        let trigger_label = trigger.label();
        let trigger_icon = match trigger {
            MouseTrigger::Middle => IconName::Mouse,
            MouseTrigger::Back => IconName::MouseLeft,
            MouseTrigger::Forward => IconName::MouseRight,
            _ => IconName::Mouse,
        };

        let close_id = id.clone();
        let delete_id = id.clone();
        let delete_confirm_id = id.clone();
        let delete_cancel_id = id.clone();

        let stats = match (count, last) {
            (0, _) => "Has not fired this session.".to_string(),
            (count, Some(last)) => format!("{count} fires this session · last {last}"),
            (count, None) => format!("{count} fires this session"),
        };

        v_flex()
            .w(px(352.))
            .h_full()
            .flex_shrink_0()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .h(px(58.))
                    .flex_shrink_0()
                    .px(px(18.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_semibold()
                                    .child("Edit mapping"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.muted_foreground)
                                    .child("Changes apply instantly"),
                            ),
                    )
                    .child(
                        Button::new("close-inspector")
                            .ghost()
                            .compact()
                            .icon(IconName::X)
                            .tooltip("Close")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = &close_id;
                                this.close_editor(cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .p(px(18.))
                            .gap(px(20.))
                            // Preview
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(10.))
                                    .p(px(16.))
                                    .rounded(px(12.))
                                    .bg(theme.group_box)
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .justify_center()
                                            .gap(px(14.))
                                            .child(
                                                v_flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(ui::icon_tile(
                                                        trigger_icon,
                                                        34.0,
                                                        theme.background,
                                                        theme.foreground,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(9.5))
                                                            .text_color(theme.muted_foreground)
                                                            .child(trigger_label),
                                                    ),
                                            )
                                            .child(
                                                Icon::new(IconName::ArrowRight)
                                                    .size(px(16.))
                                                    .text_color(theme.muted_foreground),
                                            )
                                            .child(
                                                v_flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        h_flex()
                                                            .gap(px(3.))
                                                            .children(
                                                                modifier_glyphs(key.modifiers)
                                                                    .into_iter()
                                                                    .map(|glyph| {
                                                                        ui::strong_keycap(glyph, cx)
                                                                            .into_any_element()
                                                                    }),
                                                            )
                                                            .child(ui::strong_keycap(
                                                                key.key.glyph(),
                                                                cx,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(9.5))
                                                            .text_color(theme.muted_foreground)
                                                            .child("Action"),
                                                    ),
                                            ),
                                    )
                                    .when_some(long_press, |this, action| {
                                        this.child(
                                            h_flex()
                                                .w_full()
                                                .justify_center()
                                                .gap(px(6.))
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(theme.muted_foreground)
                                                        .child(format!(
                                                            "Hold {} ms",
                                                            automation.long_press_delay_ms
                                                        )),
                                                )
                                                .child(
                                                    Icon::new(IconName::ArrowRight)
                                                        .size(px(10.))
                                                        .text_color(theme.muted_foreground),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap(px(3.))
                                                        .children(
                                                            modifier_glyphs(action.modifiers)
                                                                .into_iter()
                                                                .map(|glyph| {
                                                                    ui::strong_keycap(glyph, cx)
                                                                        .into_any_element()
                                                                }),
                                                        )
                                                        .child(ui::strong_keycap(
                                                            action.key.glyph(),
                                                            cx,
                                                        )),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .text_center()
                                            .child(stats),
                                    ),
                            )
                            // Name
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(7.))
                                    .child(field_label("NAME", cx))
                                    .child(
                                        if let Some(input) = &self.name_input {
                                            Input::new(input)
                                                .w_full()
                                                .h(px(32.))
                                                .into_any_element()
                                        } else {
                                            div().into_any_element()
                                        },
                                    ),
                            )
                            // Trigger
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(7.))
                                    .child(field_label("MOUSE BUTTON", cx))
                                    .children(trigger_rows)
                                    .child(ui::tip(
                                        "Each button can drive one mapping. Buttons already used by another mapping are dimmed.",
                                        cx,
                                    )),
                            )
                            // Action
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(field_label("SHORT PRESS", cx))
                                    .child(field_label("MODIFIERS", cx))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(6.))
                                            .children(modifier_chips),
                                    )
                                    .child(field_label("KEY", cx))
                                    .child(short_key_field)
                                    .child(ui::tip(
                                        "Click the field, then press any key. Modifiers are recorded with it.",
                                        cx,
                                    )),
                            )
                            // Long press
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(10.))
                                    .child(field_label("LONG PRESS", cx))
                                    .child(ui::switch_row(
                                        format!("editor-long-press-{id}"),
                                        "Long press",
                                        "Hold the button to send a second shortcut instead of the short action. The shortcut stays down until you release, so dictation apps record for the whole hold.",
                                        long_press.is_some(),
                                        cx.listener({
                                            let id = id.clone();
                                            move |this, checked: &bool, _, cx| {
                                                this.set_long_press_enabled(&id, *checked, cx)
                                            }
                                        }),
                                        cx,
                                    ))
                                    .when_some(long_press, |this, action| {
                                        let modifiers = [
                                            (Modifier::Control, "ctrl", action.modifiers.control),
                                            (Modifier::Option, "opt", action.modifiers.option),
                                            (Modifier::Shift, "shift", action.modifiers.shift),
                                            (Modifier::Command, "cmd", action.modifiers.command),
                                        ]
                                        .into_iter()
                                        .map(|(modifier, glyph, selected)| {
                                            let chip_id = id.clone();
                                            div().flex_1().child(ui::choice_chip(
                                                format!("long-modifier-{id}-{glyph}"),
                                                glyph,
                                                selected,
                                                false,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.toggle_long_press_modifier(&chip_id, modifier, cx)
                                                }),
                                                cx,
                                            ))
                                        })
                                        .collect::<Vec<_>>();

                                        this.child(field_label("DELAY", cx))
                                            .child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(8.))
                                                    .items_center()
                                                    .child(
                                                        div().w(px(112.)).child(
                                                            if let Some(input) = &self.delay_input {
                                                                Input::new(input)
                                                                    .w_full()
                                                                    .h(px(32.))
                                                                    .suffix(
                                                                        div()
                                                                            .text_size(px(9.5))
                                                                            .text_color(theme.muted_foreground)
                                                                            .child("ms"),
                                                                    )
                                                                    .into_any_element()
                                                            } else {
                                                                div().into_any_element()
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_size(px(10.5))
                                                            .line_height(px(15.))
                                                            .text_color(theme.muted_foreground)
                                                            .whitespace_normal()
                                                            .child(format!(
                                                                "Default {} ms · 50–5000 ms",
                                                                DEFAULT_LONG_PRESS_DELAY_MS
                                                            )),
                                                    ),
                                            )
                                            .child(field_label("LONG PRESS MODIFIERS", cx))
                                            .child(
                                                h_flex()
                                                    .w_full()
                                                    .gap(px(6.))
                                                    .children(modifiers),
                                            )
                                            .child(field_label("LONG PRESS KEY", cx))
                                            .children(long_key_field)
                                            .child(ui::tip(
                                                "Release after the long press does not send the short action again.",
                                                cx,
                                            ))
                                    }),
                            )
                            // Options
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(14.))
                                    .child(field_label("OPTIONS", cx))
                                    .child(ui::switch_row(
                                        format!("editor-enabled-{id}"),
                                        "Enabled",
                                        "Runs while Automations is open.",
                                        enabled,
                                        cx.listener({
                                            let id = id.clone();
                                            move |this, checked: &bool, _, cx| {
                                                this.set_enabled(&id, *checked, cx)
                                            }
                                        }),
                                        cx,
                                    ))
                                    .child(ui::switch_row(
                                        format!("editor-swallow-{id}"),
                                        "Block the original click",
                                        "Only send the key press; the mouse button is swallowed.",
                                        swallow,
                                        cx.listener({
                                            let id = id.clone();
                                            move |this, checked: &bool, _, cx| {
                                                this.set_swallow(&id, *checked, cx)
                                            }
                                        }),
                                        cx,
                                    )),
                            )
                            // Delete
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .h(px(1.))
                                            .w_full()
                                            .bg(theme.border),
                                    )
                                    .when(confirming, |this| {
                                        this.child(
                                            v_flex()
                                                .w_full()
                                                .gap(px(8.))
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .text_color(theme.muted_foreground)
                                                        .child(
                                                            "Delete this mapping? It stops immediately.",
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .w_full()
                                                        .gap(px(6.))
                                                        .child(
                                                            div().flex_1().child(
                                                                Button::new(format!("delete-confirm-{delete_confirm_id}"))
                                                                .danger()
                                                                .label("Delete")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.request_delete(
                                                                            &delete_confirm_id,
                                                                            cx,
                                                                        )
                                                                    },
                                                                )),
                                                            ),
                                                        )
                                                        .child(
                                                            div().flex_1().child(
                                                                Button::new(format!("delete-cancel-{delete_cancel_id}"))
                                                                .ghost()
                                                                .label("Cancel")
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.confirm_delete_for =
                                                                            None;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            ),
                                                        ),
                                                ),
                                        )
                                    })
                                    .when(!confirming, |this| {
                                        this.child(
                                            Button::new(format!("delete-mapping-{delete_id}"))
                                            .ghost()
                                            .icon(IconName::Trash)
                                            .label("Delete mapping")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_delete(&delete_id, cx)
                                            })),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn key_capture_field(
        &self,
        id: &str,
        target: KeyCaptureTarget,
        action: KeyAction,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let capturing = self.key_capture == Some(target);
        let suffix = match target {
            KeyCaptureTarget::Short => "short",
            KeyCaptureTarget::LongPress => "long",
            KeyCaptureTarget::PinToTop => "pin",
        };
        let field_id = format!("key-capture-{id}-{suffix}");
        let cancel_id = format!("key-capture-cancel-{id}-{suffix}");

        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .id(field_id)
                    .w_full()
                    .p(px(10.))
                    .rounded(px(9.))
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
                    .track_focus(self.capture_focus(target))
                    .on_key_down(
                        cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            this.captured_key(event, cx)
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_key_capture(target, window, cx)
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(6.))
                            .children(
                                modifier_glyphs(action.modifiers)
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
                            Button::new(cancel_id)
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

enum BannerAction {
    Grant(PermissionKind),
    Restart,
}

fn field_label(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(9.5))
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn modifier_glyphs(modifiers: crate::model::Modifiers) -> Vec<&'static str> {
    modifiers.labels()
}

fn action_keycaps(action: KeyAction, cx: &App) -> impl IntoElement {
    h_flex()
        .gap(px(3.))
        .children(
            modifier_glyphs(action.modifiers)
                .into_iter()
                .map(|glyph| ui::keycap(glyph, cx).into_any_element()),
        )
        .child(ui::keycap(action.key.glyph(), cx))
}

fn relative_time(timestamp_ms: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let seconds = now.saturating_sub(timestamp_ms) / 1000;
    match seconds {
        0..=3 => "just now".to_string(),
        4..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86_399 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn detail_stat(value: String, label: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .gap(px(1.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.colors.list)
        .child(
            div()
                .text_size(px(17.))
                .font_semibold()
                .text_color(theme.foreground)
                .child(value),
        )
        .child(
            div()
                .text_size(px(9.5))
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .into_any_element()
}

fn step(number: &'static str, title: &'static str, body: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .gap(px(10.))
        .items_start()
        .child(
            div()
                .size(px(20.))
                .flex_shrink_0()
                .rounded_full()
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.5))
                .font_semibold()
                .text_color(theme.foreground)
                .child(number),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(theme.foreground)
                        .whitespace_normal()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(15.))
                        .text_color(theme.muted_foreground)
                        .whitespace_normal()
                        .child(body),
                ),
        )
        .into_any_element()
}

fn mouse_device_row(device: &MouseDevice, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (connection_icon, connection_color) = if device.bluetooth {
        (IconName::Bluetooth, theme.muted_foreground)
    } else {
        (IconName::Usb, theme.muted_foreground)
    };
    let bluetooth = device.bluetooth;
    let show_battery = bluetooth || device.battery.is_some();

    let mut details = v_flex().flex_1().min_w_0().gap(px(4.)).child(
        h_flex()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .text_size(px(12.5))
                    .font_semibold()
                    .text_color(theme.foreground)
                    .child(device.name.clone()),
            )
            .child(
                h_flex()
                    .gap(px(4.))
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme.muted)
                    .items_center()
                    .child(
                        Icon::new(connection_icon)
                            .size(px(9.))
                            .text_color(connection_color),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_medium()
                            .text_color(connection_color)
                            .child(device.connection.clone()),
                    ),
            ),
    );

    if show_battery {
        let (battery_icon, battery_color) = mouse_battery_icon(device.battery, device.charging, cx);
        let battery_text = match device.battery {
            Some(percent) if device.charging => format!("Battery {percent}% · charging"),
            Some(percent) => format!("Battery {percent}%"),
            None => "Battery not reported".to_string(),
        };
        details = details.child(
            h_flex()
                .gap(px(4.))
                .items_center()
                .child(
                    Icon::new(battery_icon)
                        .size(px(12.))
                        .text_color(battery_color),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.muted_foreground)
                        .child(battery_text),
                ),
        );
    }

    h_flex()
        .w_full()
        .gap(px(12.))
        .p(px(14.))
        .items_center()
        .child(ui::icon_tile(
            IconName::Mouse,
            34.0,
            theme.muted,
            theme.foreground,
        ))
        .child(details)
        .into_any_element()
}

fn mouse_battery_icon(percent: Option<u8>, charging: bool, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    if charging {
        return (IconName::BatteryCharging, theme.success);
    }
    match percent {
        Some(percent) if percent >= 75 => (IconName::BatteryFull, theme.success),
        Some(percent) if percent >= 30 => (IconName::BatteryMedium, theme.success),
        Some(_) => (IconName::BatteryLow, theme.danger),
        None => (IconName::Battery, theme.muted_foreground),
    }
}

fn hairline(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}
