//! The Microphone page: global real-time fast-dpdfnet speech denoiser & virtual mic panel.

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
    pub(crate) fn microphone_page(&mut self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let enabled = self.microphone.enabled();
        let on_demand = self.microphone.on_demand();
        let preferred_uid = self.microphone.preferred_device().map(ToString::to_string);
        let bridge = self.microphone.bridge_status().clone();
        let telemetry = self.microphone.telemetry();
        let busy = self.microphone.busy();
        let installing = self.microphone.installing_driver();
        let error_msg = self.microphone.last_error().map(ToString::to_string);

        let mic_denied = bridge.mic_permission == "denied" || bridge.mic_permission == "restricted";
        let mic_unasked = bridge.mic_permission == "not_determined";

        let (status_label, status_color) = if installing {
            (
                if bridge.driver_installed {
                    "Updating driver…"
                } else {
                    "Installing driver…"
                },
                theme.info,
            )
        } else if busy {
            ("Switching…", theme.info)
        } else if !bridge.driver_loaded && bridge.driver_installed {
            ("Restart audio needed", theme.warning)
        } else if !bridge.driver_loaded {
            ("Driver missing", theme.warning)
        } else if mic_denied {
            ("Mic permission needed", theme.warning)
        } else if enabled && telemetry.passthrough_active {
            ("Passthrough fallback", theme.warning)
        } else if enabled && bridge.streams_running {
            ("Denoising live", theme.success)
        } else if enabled && bridge.running && bridge.driver_v2 && on_demand {
            ("Standby", theme.success)
        } else if enabled && bridge.running {
            ("Active", theme.success)
        } else if enabled {
            ("Starting…", theme.info)
        } else {
            ("Off", theme.muted_foreground)
        };

        let virtual_name = if bridge.virtual_mic_name.is_empty() {
            "fast-dpdfnet Clean Mic".to_string()
        } else {
            bridge.virtual_mic_name.clone()
        };

        let phys = if bridge.active_physical_mic_name.is_empty() {
            "your physical microphone"
        } else {
            bridge.active_physical_mic_name.as_str()
        };

        let description = if installing {
            "Installing AutomationsCleanMic.driver into /Library/Audio/Plug-Ins/HAL/ and restarting CoreAudio…"
                .to_string()
        } else if !bridge.driver_loaded && bridge.driver_installed {
            "AutomationsCleanMic.driver is in /Library/Audio/Plug-Ins/HAL/, but macOS CoreAudio has not loaded it yet. Click Refresh or update below."
                .to_string()
        } else if !bridge.driver_loaded {
            "Automations Clean Mic Driver is required to expose a virtual clean microphone system-wide without extra third-party drivers."
                .to_string()
        } else if mic_denied {
            "Microphone permission is required so Automations can capture your physical mic and denoise speech in real time."
                .to_string()
        } else if enabled && bridge.streams_running {
            if telemetry.passthrough_active {
                format!(
                    "Streaming {phys} via {virtual_name} in raw passthrough fallback while denoiser recovers."
                )
            } else {
                format!(
                    "Capturing {phys}, removing background noise with fast-dpdfnet on CPU, and routing to {virtual_name} globally."
                )
            }
        } else if enabled && bridge.running && bridge.driver_v2 && on_demand {
            format!(
                "Armed as system default ({virtual_name}) for {phys}. Physical mic stays off until an app or dictation begins recording."
            )
        } else {
            format!(
                "Route macOS default input through {virtual_name}, denoising speech on CPU with fast-dpdfnet (QInt8) for every app and meeting."
            )
        };

        let can_toggle = bridge.driver_loaded && !mic_denied && !busy && !installing;

        let mut card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(14.))
                .p(px(16.))
                .child(ui::icon_tile(
                    IconName::MicVocal,
                    34.0,
                    if enabled && bridge.running {
                        theme.success.opacity(0.12)
                    } else if enabled {
                        theme.primary.opacity(0.10)
                    } else {
                        theme.muted
                    },
                    if enabled && bridge.running {
                        theme.success
                    } else if enabled {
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
                                        .child("Global Clean Mic"),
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
                .child(
                    div().flex_shrink_0().pt(px(1.)).child(
                        Switch::new("mic-clean-enabled")
                            .checked(enabled)
                            .disabled(!can_toggle && !enabled)
                            .accessibility_label("Enable global fast-dpdfnet Clean Mic")
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.set_mic_enabled(*on, cx)
                            })),
                    ),
                ),
        );

        // Sub-row: On-demand capture
        let on_demand_sub = if bridge.driver_loaded && !bridge.driver_v2 {
            "Only opens your physical mic while an app is actively recording. Update to Driver v2 below to activate zero-idle-indicator standby."
        } else {
            "Only opens your physical mic and CPU denoiser when an app records audio, eliminating the persistent orange mic dot while idle."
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
                                .child("On-demand mic capture"),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child(on_demand_sub),
                        ),
                )
                .child(
                    div().flex_shrink_0().pt(px(1.)).child(
                        Switch::new("mic-on-demand")
                            .checked(on_demand)
                            .disabled(busy || installing)
                            .accessibility_label("Capture physical microphone only on demand")
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                this.set_mic_on_demand(*on, cx)
                            })),
                    ),
                ),
        );

        // Live telemetry row while active streams are running
        if enabled && bridge.streams_running {
            let in_level = if telemetry.chunks_processed == 0 {
                "—".to_string()
            } else {
                format!("{:.1} dBFS", telemetry.input_db)
            };
            let out_level = if telemetry.chunks_processed == 0 {
                "—".to_string()
            } else {
                format!("{:.1} dBFS", telemetry.output_db)
            };
            let (cpu_label, cpu_color) = if telemetry.passthrough_active {
                ("Passthrough".to_string(), theme.warning)
            } else if telemetry.chunks_processed == 0 {
                ("Warming…".to_string(), theme.info)
            } else {
                (
                    format!("{:.1}× RT ({:.1} ms)", telemetry.realtime_x, telemetry.last_proc_ms),
                    theme.foreground,
                )
            };
            let in_rate_khz = bridge.active_physical_sample_rate / 1000.0;
            let out_rate_khz = bridge.virtual_mic_sample_rate / 1000.0;

            card = card.child(divider(theme.border)).child(
                v_flex()
                    .w_full()
                    .gap(px(10.))
                    .p(px(16.))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.))
                            .child(status_cell("INPUT MIC", in_level, theme.foreground, cx))
                            .child(status_cell("CLEAN OUTPUT", out_level, theme.success, cx))
                            .child(status_cell("CPU DENOISER", cpu_label, cpu_color, cx))
                            .child(status_cell(
                                "SAMPLE RATES",
                                format!("{in_rate_khz:.1} → 16 → {out_rate_khz:.1} kHz"),
                                theme.muted_foreground,
                                cx,
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(10.))
                            .child(level_meter_bar("Raw mic", telemetry.input_db, theme.muted_foreground, cx))
                            .child(level_meter_bar("Clean mic", telemetry.output_db, theme.success, cx)),
                    ),
            );
        }

        if enabled && bridge.streams_running && telemetry.passthrough_active {
            if let Some(reason) = telemetry.fallback_reason.as_deref() {
                card = card.child(divider(theme.border)).child(callout(
                    IconName::TriangleAlert,
                    theme.warning,
                    reason,
                    None,
                    cx,
                ));
            }
        }

        // Driver install / v2 update / permission callouts
        if !bridge.driver_loaded {
            if bridge.driver_installed {
                let action_btn = if bridge.bundled_driver_available {
                    Button::new("mic-reinstall-driver")
                        .primary()
                        .compact()
                        .disabled(installing)
                        .icon(IconName::MicVocal)
                        .label(if installing {
                            "Reinstalling…"
                        } else {
                            "Reinstall Clean Mic Driver"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.install_clean_mic_driver(cx)))
                } else {
                    Button::new("mic-driver-refresh")
                        .secondary()
                        .compact()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_mic_status(cx)))
                };
                card = card.child(divider(theme.border)).child(callout(
                    IconName::Info,
                    theme.warning,
                    "AutomationsCleanMic.driver is present in /Library/Audio/Plug-Ins/HAL/, but CoreAudio has not loaded it yet. Reinstall or click Refresh.",
                    Some(action_btn),
                    cx,
                ));
            } else {
                let setup_msg = if bridge.bundled_driver_available {
                    "Install our bundled custom CoreAudio HAL driver (AutomationsCleanMic.driver) to create \"fast-dpdfnet Clean Mic\" locally with no third-party audio tools needed."
                } else {
                    "AutomationsCleanMic.driver is not installed in /Library/Audio/Plug-Ins/HAL/ and no bundled copy was found. Build with `./scripts/bundle-macos.sh` then click Refresh."
                };
                let action_btn = if bridge.bundled_driver_available {
                    Button::new("mic-install-driver")
                        .primary()
                        .compact()
                        .disabled(installing)
                        .icon(IconName::MicVocal)
                        .label(if installing {
                            "Installing…"
                        } else {
                            "Install Clean Mic Driver"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.install_clean_mic_driver(cx)))
                } else {
                    Button::new("mic-refresh-missing")
                        .secondary()
                        .compact()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_mic_status(cx)))
                };
                card = card.child(divider(theme.border)).child(callout(
                    IconName::Info,
                    theme.warning,
                    setup_msg,
                    Some(action_btn),
                    cx,
                ));
            }
        } else if bridge.driver_needs_update && bridge.bundled_driver_available {
            let bundled_ver = bridge
                .bundled_driver_version
                .as_deref()
                .unwrap_or("2");
            let current_ver = bridge.driver_version.as_deref().unwrap_or("1");
            card = card.child(divider(theme.border)).child(callout(
                IconName::Info,
                theme.info,
                &format!(
                    "Clean Mic Driver v{current_ver} is active. Update to v{bundled_ver} to enable on-demand capture (zero idle orange mic indicator) and automatic hardware fallback if Automations is killed."
                ),
                Some(
                    Button::new("mic-update-driver")
                        .primary()
                        .compact()
                        .disabled(installing || busy)
                        .icon(IconName::MicVocal)
                        .label(if installing {
                            "Updating…"
                        } else {
                            "Update Clean Mic Driver"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.install_clean_mic_driver(cx))),
                ),
                cx,
            ));
        }

        if mic_denied {
            card = card.child(divider(theme.border)).child(callout(
                IconName::ShieldAlert,
                theme.warning,
                "Automations does not have Microphone permission. Allow access in System Settings → Privacy & Security → Microphone, then click Refresh.",
                Some(
                    Button::new("mic-open-settings")
                        .primary()
                        .compact()
                        .icon(IconName::ExternalLink)
                        .label("Open Mic Settings")
                        .on_click(cx.listener(|this, _, _, cx| this.open_mic_settings(cx))),
                ),
                cx,
            ));
        } else if mic_unasked {
            card = card.child(divider(theme.border)).child(callout(
                IconName::Info,
                theme.info,
                "macOS has not asked Automations for Microphone permission yet. Click Grant Mic Access or toggle Clean Mic on.",
                Some(
                    Button::new("mic-grant-access")
                        .secondary()
                        .compact()
                        .icon(IconName::Mic)
                        .label("Grant Mic Access")
                        .on_click(cx.listener(|this, _, _, cx| this.request_mic_permission(cx))),
                ),
                cx,
            ));
        }

        if let Some(err) = error_msg {
            card = card.child(divider(theme.border)).child(callout(
                IconName::TriangleAlert,
                theme.danger,
                &err,
                None,
                cx,
            ));
        }

        // Physical input device selector card
        let is_auto_selected = preferred_uid.as_deref().is_none_or(|s| s.is_empty());
        let mut source_card = ui::card(cx).child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(14.))
                .p(px(14.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_medium()
                                        .text_color(theme.foreground)
                                        .child("Auto (follow physical default)"),
                                )
                                .when(is_auto_selected, |this| {
                                    this.child(badge("Selected", theme.primary, cx))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.muted_foreground)
                                .whitespace_normal()
                                .child("Automatically captures the active hardware mic and switches when you plug in AirPods or a USB mic (skips virtual mics)."),
                        ),
                )
                .child(
                    Button::new("mic-source-auto")
                        .secondary()
                        .compact()
                        .disabled(is_auto_selected || busy)
                        .label(if is_auto_selected { "Active" } else { "Use Auto" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_mic_preferred_device(None, cx)
                        })),
                ),
        );

        for mic in &bridge.physical_mics {
            let is_pinned = preferred_uid.as_deref() == Some(mic.uid.as_str());
            let is_capturing = bridge.active_physical_mic_uid == mic.uid && !mic.uid.is_empty();
            let uid_for_click = mic.uid.clone();
            let rate_khz = mic.sample_rate / 1000.0;
            let subtitle = format!("{} · {:.1} kHz", mic.transport, rate_khz);

            source_card = source_card.child(divider(theme.border)).child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(14.))
                    .p(px(14.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_medium()
                                            .text_color(theme.foreground)
                                            .child(mic.name.clone()),
                                    )
                                    .when(is_pinned, |this| {
                                        this.child(badge("Pinned", theme.primary, cx))
                                    })
                                    .when(!is_pinned && is_capturing, |this| {
                                        this.child(badge("In use", theme.success, cx))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.muted_foreground)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        Button::new(format!("mic-source-{}", mic.id))
                            .secondary()
                            .compact()
                            .disabled(is_pinned || busy)
                            .label(if is_pinned { "Pinned" } else { "Pin" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_mic_preferred_device(Some(uid_for_click.clone()), cx)
                            })),
                    ),
            );
        }

        // Routing details card
        let phys_name = if bridge.active_physical_mic_name.is_empty() {
            "None detected".to_string()
        } else {
            format!(
                "{} ({:.1} kHz)",
                bridge.active_physical_mic_name,
                bridge.active_physical_sample_rate / 1000.0
            )
        };
        let phys_note = if is_auto_selected {
            format!(
                "Auto-following physical default ({} hardware mic(s) available)",
                bridge.physical_mics.len()
            )
        } else {
            "Pinned physical input (falls back to another hardware mic if unplugged)"
                .to_string()
        };

        let drv_ver = bridge.driver_version.as_deref().unwrap_or("—");
        let virt_label = if bridge.driver_loaded {
            format!(
                "{} (Custom Driver v{drv_ver} · {:.1} kHz)",
                virtual_name,
                bridge.virtual_mic_sample_rate / 1000.0
            )
        } else if bridge.driver_installed {
            format!("Installed ({}) · waiting for CoreAudio", bridge.hal_bundles.join(", "))
        } else {
            "Not installed".to_string()
        };
        let virt_sub = if bridge.driver_v2 {
            if enabled && on_demand {
                format!(
                    "On-demand active · {} external reader(s) · vanishes cleanly on disable or crash.",
                    bridge.input_readers
                )
            } else {
                "Auto-hides from macOS when off or killed so Sound Settings switches straight back to your hardware mic."
                    .to_string()
            }
        } else if bridge.driver_loaded {
            "v1 always-visible HAL driver. Update to v2 for on-demand capture & auto-hide on crash."
                .to_string()
        } else {
            "Bundled standalone AudioServerPlugIn (zero external driver setup).".to_string()
        };

        let sys_default_label = if bridge.system_default_mic_name.is_empty() {
            "Unknown".to_string()
        } else {
            bridge.system_default_mic_name.clone()
        };
        let sys_default_sub = if enabled && bridge.system_default_is_clean_mic {
            if bridge.saved_default_name.is_empty() {
                "All apps receive fast-dpdfnet denoised speech; hardware mic restored on disable."
                    .to_string()
            } else {
                format!(
                    "All apps receive denoised audio. Will restore \"{}\" when disabled or quit.",
                    bridge.saved_default_name
                )
            }
        } else {
            "Clean Mic is off — macOS uses your hardware microphone directly.".to_string()
        };

        let routing_card = ui::card(cx).child(
            v_flex()
                .w_full()
                .child(routing_row(
                    "Capture input",
                    phys_name,
                    phys_note,
                    if bridge.active_physical_mic_name.is_empty() {
                        theme.warning
                    } else {
                        theme.foreground
                    },
                    cx,
                ))
                .child(divider(theme.border))
                .child(routing_row(
                    "Speech denoiser",
                    if enabled && bridge.streams_running && telemetry.passthrough_active {
                        "Raw Passthrough Fallback".to_string()
                    } else {
                        "fast-dpdfnet (Pure-Rust · QInt8)".to_string()
                    },
                    "16 kHz causal STFT + 5-GRU deep filtering · automatic passthrough fallback on error"
                        .to_string(),
                    if enabled && bridge.streams_running && telemetry.passthrough_active {
                        theme.warning
                    } else {
                        theme.foreground
                    },
                    cx,
                ))
                .child(divider(theme.border))
                .child(routing_row(
                    "Virtual driver",
                    virt_label,
                    virt_sub,
                    if bridge.driver_loaded {
                        theme.success
                    } else {
                        theme.warning
                    },
                    cx,
                ))
                .child(divider(theme.border))
                .child(routing_row(
                    "macOS default mic",
                    sys_default_label,
                    sys_default_sub,
                    if enabled && bridge.system_default_is_clean_mic {
                        theme.success
                    } else {
                        theme.foreground
                    },
                    cx,
                )),
        );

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
                            .child("GLOBAL CLEAN MICROPHONE"),
                    )
                    .child(ui::status_dot(status_color)),
            )
            .child(card)
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        div()
                            .pt(px(6.))
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("PHYSICAL INPUT SOURCE"),
                    )
                    .child(source_card),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        div()
                            .pt(px(6.))
                            .text_size(px(11.))
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child("ROUTING & DRIVER"),
                    )
                    .child(routing_card),
            )
            .child(ui::tip(
                "fast-dpdfnet Clean Mic acts as your macOS system default input so Zoom, Meet, Slack, dictation apps, and voice tools all receive denoised speech. When On-demand is enabled with Driver v2, no mic stream opens until an app records. Disabling Clean Mic or quitting Automations removes the virtual device and falls back immediately to your hardware mic.",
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
                            "Microphone",
                            "Global real-time fast-dpdfnet speech denoiser — cleans your mic across every app without Apple Voice Isolation ducking.",
                            Button::new("mic-refresh")
                                .secondary()
                                .icon(IconName::RefreshCw)
                                .label("Refresh")
                                .on_click(cx.listener(|this, _, _, cx| this.refresh_mic_status(cx))),
                            cx,
                        )),
                ),
            )
            .child(
                div().w_full().flex_1().min_h_0().child(
                    div()
                        .id("microphone-scroll")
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

fn badge(label: &'static str, color: Hsla, cx: &App) -> AnyElement {
    let _ = cx.theme();
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(color.opacity(0.12))
        .text_size(px(9.))
        .font_semibold()
        .text_color(color)
        .child(label)
        .into_any_element()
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
        .bg(theme.background)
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
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .into_any_element()
}

fn level_meter_bar(label: &'static str, db: f32, fill_color: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let pct = ((db + 65.0) / 65.0).clamp(0.0, 1.0);
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .items_center()
        .child(
            div()
                .w(px(56.))
                .text_size(px(10.))
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .h(px(6.))
                .rounded_full()
                .bg(theme.muted)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(pct))
                        .rounded_full()
                        .bg(fill_color),
                ),
        )
        .into_any_element()
}

fn routing_row(
    label: &'static str,
    value: String,
    subtitle: String,
    color: Hsla,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap(px(16.))
        .p(px(14.))
        .child(
            div()
                .w(px(150.))
                .flex_shrink_0()
                .text_size(px(12.))
                .font_medium()
                .text_color(theme.foreground)
                .child(label),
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
                        .text_color(color)
                        .whitespace_normal()
                        .child(value),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(15.))
                        .text_color(theme.muted_foreground)
                        .whitespace_normal()
                        .child(subtitle),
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
