//! The Speaker page and its keep-alive panel.

use std::time::Instant;

use gpui_kit::InteractiveElement as _;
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
use crate::speaker::{
    KEEP_ALIVE_INTERVAL_MINUTES, names_match, speaker_is_default, speaker_present,
};
use crate::ui;

impl Automations {
    pub(crate) fn speaker_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let now = Instant::now();
        let enabled = self.store.speaker_keep_alive;
        let playing = self.speaker.playing();
        let last = self.speaker.last_keep_alive_text(now);
        let next = self.speaker.next_keep_alive_text(now);
        let skip = self.speaker.last_skip_text().to_string();
        let current = self.speaker.current().cloned();
        let selected = self.store.speaker_device.clone();
        let selected_name = selected
            .clone()
            .unwrap_or_else(|| "No speaker selected".to_string());
        let has_selection = selected.is_some();

        let speaker_connected = current
            .as_ref()
            .zip(selected.as_deref())
            .is_some_and(|(status, target)| speaker_is_default(status, target));
        let present = current
            .as_ref()
            .is_some_and(|status| speaker_present(status, selected.as_deref()));
        let busy = current.as_ref().is_some_and(|status| {
            selected
                .as_deref()
                .map_or(status.any_output_running, |target| {
                    crate::speaker::speaker_running(status, target)
                })
        });
        let battery = self.speaker.battery();
        let battery_checked = self.speaker.battery_checked();
        let battery_in_flight = self.speaker.battery_checking();
        let battery_text = if !has_selection {
            "Not selected".to_string()
        } else if !present {
            "Not connected".to_string()
        } else if let Some(percent) = battery {
            format!("{percent}%")
        } else if battery_in_flight || !battery_checked {
            "Checking…".to_string()
        } else {
            "Not reported".to_string()
        };
        let (battery_icon, battery_color) = battery_display(present, battery, cx);

        let (status_text, status_color) = if !has_selection {
            ("No speaker selected", theme.muted_foreground)
        } else if !enabled {
            ("Off", theme.muted_foreground)
        } else if playing {
            ("Playing keep-alive", theme.info)
        } else if current.is_none() {
            ("Checking…", theme.muted_foreground)
        } else if !present {
            ("Speaker not connected", theme.warning)
        } else if !speaker_connected {
            ("Not the default output", theme.warning)
        } else if busy {
            ("Ready · stream active", theme.success)
        } else {
            ("Ready", theme.success)
        };

        let current_name = current
            .as_ref()
            .map(|status| status.default_output_name.clone())
            .filter(|name| !name.is_empty());
        let current_text = match current_name.as_deref() {
            Some(name) => format!("Current output: {name}"),
            None if current.is_some() => "No audio output device".to_string(),
            None => "Checking the current output…".to_string(),
        };

        let skip_color = if skip == "None" {
            theme.muted_foreground
        } else if skip == "speaker not connected"
            || skip == "speaker is not the default output"
            || skip == "no speaker selected"
        {
            theme.warning
        } else if skip == "audio playing" {
            theme.info
        } else {
            theme.danger
        };

        let needs_setup =
            enabled && has_selection && current.is_some() && present && !speaker_connected;
        let missing = has_selection && current.is_some() && !present;

        // Build the runtime output list. Nothing is preselected or filtered by
        // a model name: whatever CoreAudio reports can be chosen here.
        let mut output_names: Vec<String> = Vec::new();
        if let Some(status) = current.as_ref() {
            let mut candidates: Vec<String> = Vec::new();
            if !status.default_output_name.is_empty() {
                candidates.push(status.default_output_name.clone());
            }
            for output in &status.outputs {
                if output.alive && !output.name.is_empty() {
                    candidates.push(output.name.clone());
                }
            }
            for name in candidates {
                if !output_names
                    .iter()
                    .any(|existing| names_match(existing, &name))
                {
                    output_names.push(name);
                }
            }
        }
        if let Some(selected) = selected.as_deref() {
            if !output_names.iter().any(|name| names_match(name, selected)) {
                output_names.push(selected.to_string());
            }
        }

        // One card per macOS output. The chosen speaker's card expands into
        // the keep-alive panel; the others stay as compact "Use" cards.
        let mut ordered_names = output_names.clone();
        ordered_names.sort_by_key(|name| {
            let is_selected = selected
                .as_deref()
                .is_some_and(|target| names_match(target, name));
            let is_default = current
                .as_ref()
                .is_some_and(|status| names_match(&status.default_output_name, name));
            (!is_selected, !is_default, name.clone())
        });

        let mut device_cards = Vec::new();
        for name in &ordered_names {
            let is_selected = selected
                .as_deref()
                .is_some_and(|target| names_match(target, name));
            let is_default = current
                .as_ref()
                .is_some_and(|status| names_match(&status.default_output_name, name));
            let card = ui::card(cx);

            let mut header_right = h_flex().gap(px(8.)).items_center();
            if is_selected {
                header_right = header_right
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child("Keep-alive"),
                    )
                    .child(
                        Switch::new("speaker-enabled")
                            .checked(enabled)
                            .accessibility_label("Keep the selected speaker awake")
                            .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                this.set_speaker_keep_alive(*enabled, cx)
                            })),
                    );
            } else {
                let use_name = name.clone();
                header_right = header_right.child(
                    Button::new(format!("use-speaker-{name}"))
                        .secondary()
                        .compact()
                        .label("Use")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_speaker(use_name.clone(), cx)
                        })),
                );
            }

            let subline = if is_selected {
                if speaker_connected {
                    "Default output"
                } else if present {
                    "Not the default output"
                } else {
                    "Not connected"
                }
            } else if is_default {
                "Default output"
            } else {
                "Available output"
            };

            let header = h_flex()
                .w_full()
                .gap(px(14.))
                .p(px(16.))
                .items_center()
                .child(ui::icon_tile(
                    IconName::AudioLines,
                    40.0,
                    if is_selected {
                        theme.muted
                    } else {
                        theme.background
                    },
                    if is_selected {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    },
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().text_size(px(14.)).font_semibold().child(name.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.muted_foreground)
                                .child(subline),
                        )
                        .when(is_selected, |this| {
                            this.child(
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
                                            .child(format!("Battery · {battery_text}")),
                                    ),
                            )
                        }),
                )
                .child(header_right);

            let mut body = v_flex().w_full().child(header);
            if is_selected {
                body = body
                    .child(div().w_full().h(px(1.)).bg(theme.border))
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(14.))
                            .p(px(16.))
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(11.5))
                                    .line_height(px(17.))
                                    .text_color(theme.muted_foreground)
                                    .whitespace_normal()
                                    .child(
                                        "Plays a near-silent clip every 3 minutes while the speaker is idle, so its firmware never reaches the 5 minute auto-off. If anything is playing, this turn is skipped without interrupting it.",
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(status_cell(
                                        "LAST KEEP-ALIVE",
                                        last.clone(),
                                        theme.foreground,
                                        cx,
                                    ))
                                    .child(status_cell(
                                        "NEXT KEEP-ALIVE",
                                        next.clone(),
                                        if enabled {
                                            theme.foreground
                                        } else {
                                            theme.muted_foreground
                                        },
                                        cx,
                                    ))
                                    .child(status_cell(
                                        "LAST SKIP",
                                        skip.clone(),
                                        skip_color,
                                        cx,
                                    )),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .items_center()
                                    .child(ui::status_dot(if speaker_connected {
                                        theme.success
                                    } else {
                                        theme.warning
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(10.5))
                                            .text_color(theme.muted_foreground)
                                            .whitespace_normal()
                                            .child(current_text.clone()),
                                    )
                                    .when(current.is_some(), |this| {
                                        this.child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(if speaker_connected {
                                                    theme.muted_foreground
                                                } else {
                                                    theme.warning
                                                })
                                                .child(if speaker_connected {
                                                    "Default output ✓"
                                                } else {
                                                    "Not the default output"
                                                }),
                                        )
                                    }),
                            )
                            .when(missing, |this| {
                                this.child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(8.))
                                        .items_start()
                                        .p(px(10.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(theme.warning.opacity(0.25))
                                        .bg(theme.warning.opacity(0.07))
                                        .child(
                                            Icon::new(IconName::Info)
                                                .size(px(13.))
                                                .mt(px(1.))
                                                .text_color(theme.warning),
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
                                                    "Connect {selected_name} or choose another speaker card. Keep-alive stays paused until then."
                                                )),
                                        ),
                                )
                            })
                            .when(needs_setup, |this| {
                                this.child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(8.))
                                        .items_start()
                                        .p(px(10.))
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(theme.warning.opacity(0.25))
                                        .bg(theme.warning.opacity(0.07))
                                        .child(
                                            Icon::new(IconName::Info)
                                                .size(px(13.))
                                                .mt(px(1.))
                                                .text_color(theme.warning),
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
                                                    "Set {selected_name} as the default output. Keep-alive stays paused until then."
                                                )),
                                        ),
                                )
                            })
                            .when(enabled && speaker_connected && busy, |this| {
                                this.child(ui::tip(
                                    "Something is playing right now. This turn is skipped, and the next check comes in 3 minutes.",
                                    cx,
                                ))
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground)
                                            .child(format!(
                                                "Every {KEEP_ALIVE_INTERVAL_MINUTES} minutes · runs only while Automations is open"
                                            )),
                                    )
                                    .child(
                                        Button::new("clear-speaker")
                                            .ghost()
                                            .compact()
                                            .label("Clear selection")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clear_speaker(cx)
                                            })),
                                    ),
                            ),
                    );
            }

            device_cards.push(card.child(body).into_any_element());
        }

        if device_cards.is_empty() {
            device_cards.push(
                ui::card(cx)
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(12.))
                            .p(px(16.))
                            .items_center()
                            .child(ui::icon_tile(
                                IconName::AudioLines,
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
                                            .child("No audio outputs found"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.muted_foreground)
                                            .whitespace_normal()
                                            .child(
                                                "Connect a speaker, then this list will update.",
                                            ),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let section = v_flex()
            .w_full()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("SPEAKERS"),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(ui::status_dot(status_color))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(status_text),
                            ),
                    ),
            )
            .children(device_cards);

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
                            "Speaker",
                            "Keep paired speakers awake while you work.",
                            div(),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("speaker-scroll")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(
                            h_flex().w_full().justify_center().items_start().child(
                                div()
                                    .w_full()
                                    .max_w(px(980.))
                                    .px(px(30.))
                                    .pb(px(26.))
                                    .child(section),
                            ),
                        ),
                ),
            )
    }

    pub(crate) fn speaker_details(&mut self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let now = Instant::now();
        let enabled = self.store.speaker_keep_alive;
        let current = self.speaker.current().cloned();
        let selected = self.store.speaker_device.clone();
        let selected_name = selected
            .clone()
            .unwrap_or_else(|| "No speaker selected".to_string());
        let has_selection = selected.is_some();
        let speaker_connected = current
            .as_ref()
            .zip(selected.as_deref())
            .is_some_and(|(status, target)| speaker_is_default(status, target));
        let present = current
            .as_ref()
            .is_some_and(|status| speaker_present(status, selected.as_deref()));
        let busy = current.as_ref().is_some_and(|status| {
            selected
                .as_deref()
                .map_or(status.any_output_running, |target| {
                    crate::speaker::speaker_running(status, target)
                })
        });
        let playing = self.speaker.playing();
        let current_name = current
            .as_ref()
            .map(|status| status.default_output_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "No output device".to_string());
        let current_state = if !has_selection {
            "No speaker selected".to_string()
        } else if playing {
            "Playing keep-alive".to_string()
        } else if current.is_none() {
            "Checking…".to_string()
        } else if !present {
            "Selected speaker not connected".to_string()
        } else if !speaker_connected {
            "Not the default output".to_string()
        } else if busy {
            "Audio playing".to_string()
        } else {
            "Idle".to_string()
        };
        let current_color = if !has_selection || !speaker_connected {
            theme.warning
        } else if busy || playing {
            theme.info
        } else {
            theme.success
        };

        let battery = self.speaker.battery();
        let battery_checked = self.speaker.battery_checked();
        let battery_in_flight = self.speaker.battery_checking();
        let battery_text = if !has_selection {
            "Not selected".to_string()
        } else if !present {
            "Not connected".to_string()
        } else if let Some(percent) = battery {
            format!("{percent}%")
        } else if battery_in_flight || !battery_checked {
            "Checking…".to_string()
        } else {
            "Not reported".to_string()
        };
        let (_, battery_color) = battery_display(present, battery, cx);

        let status_color = if !enabled {
            theme.muted_foreground
        } else if !present || !speaker_connected {
            theme.warning
        } else if busy || playing {
            theme.info
        } else {
            theme.success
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
                                    .child("Speaker"),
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
                    .id("speaker-details-scroll")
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
                                                IconName::AudioLines,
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
                                                            .child(selected_name.clone()),
                                                    )
                                                    .child(
                                                        h_flex()
                                                            .gap(px(6.))
                                                            .child(ui::status_dot(status_color))
                                                            .child(
                                                                div()
                                                                    .text_size(px(10.5))
                                                                    .text_color(
                                                                        theme.muted_foreground,
                                                                    )
                                                                    .child(if enabled {
                                                                        "Keep-alive on"
                                                                    } else {
                                                                        "Keep-alive off"
                                                                    }),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme.muted_foreground)
                                            .whitespace_normal()
                                            .child("Every 3 minutes, a near-silent clip keeps the selected speaker's firmware awake."),
                                    ),
                            )
                            .child(
                                ui::card(cx).child(
                                    v_flex()
                                        .w_full()
                                        .child(detail_row(
                                            "Last keep-alive",
                                            self.speaker.last_keep_alive_text(now),
                                            theme.foreground,
                                            cx,
                                        ))
                                        .child(divider(theme.border))
                                        .child(detail_row(
                                            "Next keep-alive",
                                            self.speaker.next_keep_alive_text(now),
                                            if enabled {
                                                theme.foreground
                                            } else {
                                                theme.muted_foreground
                                            },
                                            cx,
                                        ))
                                        .child(divider(theme.border))
                                        .child(detail_row(
                                            "Last skip",
                                            self.speaker.last_skip_text().to_string(),
                                            theme.muted_foreground,
                                            cx,
                                        ))
                                        .child(divider(theme.border))
                                        .child(detail_row(
                                            "Battery",
                                            battery_text,
                                            battery_color,
                                            cx,
                                        ))
                                        .child(divider(theme.border))
                                        .child(detail_row(
                                            "Interval",
                                            format!("{KEEP_ALIVE_INTERVAL_MINUTES} minutes"),
                                            theme.foreground,
                                            cx,
                                        )),
                                ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(field_label("CURRENT OUTPUT", cx))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .gap(px(10.))
                                            .p(px(14.))
                                            .rounded(px(10.))
                                            .border_1()
                                            .border_color(theme.border)
                                            .bg(theme.colors.list)
                                            .child(ui::status_dot(current_color))
                                            .child(
                                                v_flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap(px(1.))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .font_medium()
                                                            .whitespace_normal()
                                                            .child(current_name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.))
                                                            .text_color(theme.muted_foreground)
                                                            .child(current_state),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(12.))
                                    .child(field_label("HOW IT WORKS", cx))
                                    .child(step(
                                        "1",
                                        "Wait for the next 3 minute turn",
                                        "The timer only runs while Automations is open.",
                                        cx,
                                    ))
                                    .child(step(
                                        "2",
                                        "Check before playing",
                                        if has_selection {
                                            format!(
                                                "{} must be the default output and every audio output must be idle.",
                                                selected_name
                                            )
                                        } else {
                                            "Pick a speaker and make it the default output; every audio output must be idle.".to_string()
                                        },
                                        cx,
                                    ))
                                    .child(step(
                                        "3",
                                        "Play a near-silent clip",
                                        "If something is playing, skip without touching it and try again later.",
                                        cx,
                                    )),
                            )
                            .when(present && battery.is_none() && battery_checked, |this| {
                                this.child(ui::tip(
                                    "macOS does not report a battery level for this Bluetooth device.",
                                    cx,
                                ))
                            })
                            .child(ui::tip(
                                "Battery is read from macOS' Bluetooth report when the speaker exposes it.",
                                cx,
                            ))
                            .child(ui::tip(
                                "No launch agent and no background helper: closing Automations stops the timer.",
                                cx,
                            )),
                    ),
            )
            .into_any_element()
    }
}

fn battery_display(present: bool, battery: Option<u8>, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match (present, battery) {
        (false, _) | (true, None) => (IconName::Battery, theme.muted_foreground),
        (true, Some(percent)) if percent >= 75 => (IconName::BatteryFull, theme.success),
        (true, Some(percent)) if percent >= 30 => (IconName::BatteryMedium, theme.success),
        (true, Some(_)) => (IconName::BatteryLow, theme.danger),
    }
}

fn status_cell(label: &'static str, value: String, color: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.colors.list)
        .child(
            div()
                .text_size(px(12.))
                .font_semibold()
                .text_color(color)
                .whitespace_normal()
                .child(value),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .into_any_element()
}

fn detail_row(label: &'static str, value: String, color: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(14.))
        .py(px(9.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.))
                .font_medium()
                .text_color(color)
                .text_right()
                .whitespace_normal()
                .child(value),
        )
        .into_any_element()
}

fn field_label(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(9.5))
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn divider(color: Hsla) -> AnyElement {
    div().w_full().h(px(1.)).bg(color).into_any_element()
}

fn step(
    number: &'static str,
    title: &'static str,
    body: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> AnyElement {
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
                        .child(body.into()),
                ),
        )
        .into_any_element()
}
