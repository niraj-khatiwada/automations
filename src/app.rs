//! The root view: sidebar navigation, page routing, the live engine tick, and
//! the actions every page shares.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme, h_flex,
    input::{InputEvent, InputState},
    slider::{SliderEvent, SliderState},
    v_flex,
};
use gpui_kit::*;

use crate::bridge::{self, LaunchAtLoginStatus, MouseDevice, OrcaMenuBarStatus, PermissionKind};
use crate::engine::Engine;
use crate::microphone::MicrophoneController;
use crate::model::{
    Automation, Key, KeyAction, MAX_LONG_PRESS_DELAY_MS, MAX_POINTER_SPEED, MAX_SCROLL_SPEED,
    MIN_LONG_PRESS_DELAY_MS, MIN_POINTER_SPEED, MIN_SCROLL_SPEED, Modifiers, Store,
    default_pin_to_top_hotkey,
};
use crate::speaker::SpeakerController;
use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Mouse,
    Speaker,
    Orca,
    Microphone,
    PinToTop,
    Permissions,
    Settings,
}

pub struct Automations {
    pub(crate) store: Store,
    pub(crate) engine: Engine,
    pub(crate) speaker: SpeakerController,
    pub(crate) microphone: MicrophoneController,
    pub(crate) page: Page,
    pub(crate) selected: Option<String>,
    pub(crate) name_input: Option<Entity<InputState>>,
    pub(crate) name_input_owner: Option<String>,
    name_subscription: Option<Subscription>,
    pub(crate) delay_input: Option<Entity<InputState>>,
    pub(crate) delay_input_owner: Option<String>,
    delay_subscription: Option<Subscription>,
    pub(crate) key_capture: Option<KeyCaptureTarget>,
    short_capture_focus: FocusHandle,
    long_capture_focus: FocusHandle,
    pin_capture_focus: FocusHandle,
    pub(crate) pin_hotkey_error: Option<String>,
    key_capture_subscription: Option<Subscription>,
    pub(crate) confirm_delete_for: Option<String>,
    pub(crate) mouse_devices: Vec<MouseDevice>,
    pub(crate) scroll_slider: Entity<SliderState>,
    _scroll_subscription: Subscription,
    pub(crate) pointer_speed_slider: Entity<SliderState>,
    _pointer_speed_subscription: Subscription,
    pub(crate) pointer_speed_available: bool,
    pub(crate) bridge_version: String,
    pub(crate) launch_at_login: LaunchAtLoginStatus,
    pub(crate) orca_menu_bar: OrcaMenuBarStatus,
    last_mouse_refresh: Instant,
    last_login_refresh: Instant,
    last_orca_refresh: Instant,
    last_engine_retry: Instant,
    _window_closed: Option<Subscription>,
    _appearance_subscription: Option<Subscription>,
}

impl Automations {
    pub fn new(mut store: Store, cx: &mut Context<Self>) -> Self {
        let short_capture_focus = cx.focus_handle();
        let long_capture_focus = cx.focus_handle();
        let pin_capture_focus = cx.focus_handle();
        let mut engine = Engine::new();
        engine.apply(&store.automations, store.scroll_speed);
        let speaker =
            SpeakerController::new(store.speaker_keep_alive, store.speaker_device.clone());
        let mut microphone = MicrophoneController::new(&store);
        microphone.bootstrap_if_enabled();

        let bridge_version = bridge::version();
        let pin_hotkey_ok = bridge::set_pin_to_top_hotkey(
            store.pin_to_top_hotkey.key.virtual_key(),
            store.pin_to_top_hotkey.modifiers.flags(),
        );
        let pin_hotkey_error = if pin_hotkey_ok {
            None
        } else {
            Some("That shortcut is already in use. Choose another one.".to_string())
        };
        bridge::set_pin_show_on_all_spaces(store.pin_show_on_all_spaces);
        bridge::pin_to_top_show_all_spaces_callback(
            crate::microphone::on_menu_bar_set_pin_show_all_spaces,
        );
        let mouse_devices = bridge::mouse_devices();
        let launch_at_login = bridge::launch_at_login();
        let orca_menu_bar =
            bridge::set_orca_menu_bar(store.orca_menu_bar, store.orca_menu_bar_activity_only);
        bridge::set_menu_bar_icon(store.menu_bar_icon);

        let scroll_slider = cx.new(|_| {
            SliderState::new()
                .min(MIN_SCROLL_SPEED as f32)
                .max(MAX_SCROLL_SPEED as f32)
                .step(0.05)
                .default_value(store.scroll_speed as f32)
        });
        let scroll_subscription =
            cx.subscribe(&scroll_slider, |this, _slider, event: &SliderEvent, cx| {
                if let SliderEvent::Release(value) = event {
                    this.set_scroll_speed(value.end(), cx);
                }
            });

        let pointer_snapshot = bridge::pointer_speed();
        let pointer_speed = store.pointer_speed.unwrap_or(pointer_snapshot.value);
        let pointer_speed_available = pointer_snapshot.available;
        if store.pointer_speed.is_some() && pointer_speed_available {
            bridge::set_pointer_speed(pointer_speed);
        }
        let pointer_speed_slider = cx.new(|_| {
            SliderState::new()
                .min(MIN_POINTER_SPEED as f32)
                .max(MAX_POINTER_SPEED as f32)
                .step(0.05)
                .default_value(pointer_speed as f32)
        });
        let pointer_speed_subscription = cx.subscribe(
            &pointer_speed_slider,
            |this, _slider, event: &SliderEvent, cx| {
                if let SliderEvent::Release(value) = event {
                    this.set_pointer_speed(value.end(), cx);
                }
            },
        );

        let page = Page::Mouse;

        // Keep the footer stats alive without asking the user to interact.
        let mut next_delay = if microphone.busy() {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(1)
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(next_delay).await;
                let maybe_delay = this
                    .update(cx, |this, cx| {
                        if this.tick() {
                            cx.notify();
                        }
                        if this.microphone.busy() || this.microphone.installing_driver() {
                            Duration::from_millis(100)
                        } else {
                            Duration::from_secs(1)
                        }
                    })
                    .ok();
                match maybe_delay {
                    Some(delay) => next_delay = delay,
                    None => break,
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            loop {
                crate::microphone::wait_for_menu_bar_action().await;
                let ok = this
                    .update(cx, |this, cx| {
                        if this.microphone.drain_menu_bar_actions(&mut this.store) {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();

        // Touch the store once at startup so a first-run save happens before
        // any interaction, even if the engine is not trusted yet.
        if store.automations.is_empty() {
            store.save();
        }

        // A closed window means the user can no longer see or stop the engine.
        // Shut it down with the UI instead of leaving a hidden tap behind.
        let window_closed = cx.on_window_closed(|cx, _| {
            // Only the app's main window matters; tooltip/popup windows can
            // close without ending the session.
            if cx.windows().is_empty() {
                crate::microphone::shutdown_sync();
                bridge::stop();
                cx.quit();
            }
        });

        Self {
            store,
            engine,
            speaker,
            microphone,
            page,
            selected: None,
            name_input: None,
            name_input_owner: None,
            name_subscription: None,
            delay_input: None,
            delay_input_owner: None,
            delay_subscription: None,
            key_capture: None,
            short_capture_focus,
            long_capture_focus,
            pin_capture_focus,
            pin_hotkey_error,
            key_capture_subscription: None,
            confirm_delete_for: None,
            mouse_devices,
            scroll_slider,
            _scroll_subscription: scroll_subscription,
            pointer_speed_slider,
            _pointer_speed_subscription: pointer_speed_subscription,
            pointer_speed_available,
            bridge_version,
            launch_at_login,
            orca_menu_bar,
            last_mouse_refresh: Instant::now(),
            last_login_refresh: Instant::now(),
            last_orca_refresh: Instant::now(),
            last_engine_retry: Instant::now(),
            _window_closed: Some(window_closed),
            _appearance_subscription: None,
        }
    }

    pub(crate) fn set_appearance_subscription(&mut self, subscription: Subscription) {
        self._appearance_subscription = Some(subscription);
    }

    fn tick(&mut self) -> bool {
        let visible = bridge::is_window_visible();
        let observe_speaker = visible && self.page == Page::Speaker;
        let speaker_changed = self.speaker.tick(Instant::now(), observe_speaker);
        let mic_changed = self.microphone.tick(
            Instant::now(),
            visible && self.page == Page::Microphone,
            &mut self.store,
        );

        let mut mouse_changed = false;
        if self.page == Page::Mouse && self.last_mouse_refresh.elapsed() >= Duration::from_secs(5) {
            self.last_mouse_refresh = Instant::now();
            let devices = bridge::mouse_devices();
            if devices != self.mouse_devices {
                self.mouse_devices = devices;
                let snapshot = bridge::pointer_speed();
                self.pointer_speed_available = snapshot.available;
                if let Some(speed) = self.store.pointer_speed {
                    self.pointer_speed_available = bridge::set_pointer_speed(speed).available;
                }
                mouse_changed = true;
            }
        }

        let refresh = self.engine.refresh();
        let mut settings_changed = false;
        if self.page == Page::Settings
            && self.last_login_refresh.elapsed() >= Duration::from_secs(2)
        {
            self.last_login_refresh = Instant::now();
            let status = bridge::launch_at_login();
            if status != self.launch_at_login {
                self.launch_at_login = status;
                settings_changed = true;
            }
        }
        let mut orca_changed = false;
        if self.page == Page::Orca && self.last_orca_refresh.elapsed() >= Duration::from_secs(2) {
            self.last_orca_refresh = Instant::now();
            let status = bridge::orca_menu_bar_status();
            if status != self.orca_menu_bar {
                self.orca_menu_bar = status;
                orca_changed = true;
            }
        }
        let mut changed = refresh.permissions_changed
            || refresh.status_changed
            || speaker_changed
            || mic_changed
            || mouse_changed
            || settings_changed
            || orca_changed;

        if refresh.became_trusted {
            self.sync_engine();
            changed = true;
        }

        // If the tap failed for a transient reason, give it another chance.
        // 5s keeps a persistent failure quiet while still self-healing.
        if self.engine.permissions.can_remap()
            && !self.engine.running()
            && (self.store.enabled_count() > 0 || (self.store.scroll_speed - 1.0).abs() > 0.0001)
            && self.last_engine_retry.elapsed() >= Duration::from_secs(5)
        {
            self.last_engine_retry = Instant::now();
            self.sync_engine();
            changed = true;
        }

        changed
    }

    fn sync_engine(&mut self) {
        self.engine
            .apply(&self.store.automations, self.store.scroll_speed);
    }

    pub(crate) fn set_pointer_speed(&mut self, speed: f32, cx: &mut Context<Self>) {
        let speed =
            ((speed as f64 * 20.0).round() / 20.0).clamp(MIN_POINTER_SPEED, MAX_POINTER_SPEED);
        let result = bridge::set_pointer_speed(speed);
        self.pointer_speed_available = result.available;
        self.store.pointer_speed = Some(speed);
        self.store.save();
        cx.notify();
    }

    pub(crate) fn set_scroll_speed(&mut self, speed: f32, cx: &mut Context<Self>) {
        let speed =
            ((speed as f64 * 20.0).round() / 20.0).clamp(MIN_SCROLL_SPEED, MAX_SCROLL_SPEED);
        if (self.store.scroll_speed - speed).abs() < 1e-9 {
            return;
        }
        self.store.scroll_speed = speed;
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    // ----- selection & editing -------------------------------------------------

    pub(crate) fn open_editor(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(automation) = self.store.get(&id).cloned() else {
            return;
        };
        if self.selected.as_deref() == Some(id.as_str()) {
            return;
        }

        self.selected = Some(id.clone());
        self.confirm_delete_for = None;
        self.key_capture = None;
        self.key_capture_subscription = None;
        self.name_input_owner = Some(id.clone());

        let input = cx.new(|cx| InputState::new(window, cx).default_value(automation.name));

        let subscription = cx.subscribe(&input, |this, _input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let (Some(owner), Some(input)) =
                (this.name_input_owner.clone(), this.name_input.clone())
            else {
                return;
            };
            let name = input.read(cx).value().to_string();
            if name.trim().is_empty() {
                return;
            }
            if let Some(automation) = this.store.get_mut(&owner) {
                if automation.name != name {
                    automation.name = name;
                    this.store.save();
                    cx.notify();
                }
            }
        });

        self.name_input = Some(input);
        self.name_subscription = Some(subscription);

        let delay_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(automation.long_press_delay_ms.to_string())
        });
        let delay_subscription =
            cx.subscribe(&delay_input, |this, _input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let (Some(owner), Some(input)) =
                    (this.delay_input_owner.clone(), this.delay_input.clone())
                else {
                    return;
                };
                let raw = input.read(cx).value().to_string();
                let Ok(value) = raw.trim().parse::<u32>() else {
                    return;
                };
                if !(MIN_LONG_PRESS_DELAY_MS..=MAX_LONG_PRESS_DELAY_MS).contains(&value) {
                    return;
                }
                if let Some(automation) = this.store.get_mut(&owner) {
                    if automation.long_press_delay_ms != value {
                        automation.long_press_delay_ms = value;
                        this.store.save();
                        this.sync_engine();
                        cx.notify();
                    }
                }
            });
        self.delay_input = Some(delay_input);
        self.delay_input_owner = Some(id);
        self.delay_subscription = Some(delay_subscription);
        cx.notify();
    }

    pub(crate) fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.name_input = None;
        self.name_input_owner = None;
        self.name_subscription = None;
        self.delay_input = None;
        self.delay_input_owner = None;
        self.delay_subscription = None;
        self.key_capture = None;
        self.key_capture_subscription = None;
        self.confirm_delete_for = None;
        cx.notify();
    }

    pub(crate) fn add_mapping(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.all_triggers_used() {
            return;
        }
        let trigger = self.store.first_unused_trigger();
        let automation = Automation::new(trigger, KeyAction::returning());
        let id = automation.id.clone();
        self.store.add(automation);
        self.sync_engine();
        self.open_editor(id, window, cx);
    }

    pub(crate) fn set_speaker_keep_alive(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let enabled = enabled && self.store.speaker_device.is_some();
        self.store.speaker_keep_alive = enabled;
        self.store.save();
        self.speaker.set_enabled(enabled);
        cx.notify();
    }

    pub(crate) fn select_speaker(&mut self, name: String, cx: &mut Context<Self>) {
        self.store.speaker_device = Some(name.clone());
        self.store.save();
        self.speaker.set_target(Some(name));
        cx.notify();
    }

    pub(crate) fn clear_speaker(&mut self, cx: &mut Context<Self>) {
        self.store.speaker_device = None;
        self.store.speaker_keep_alive = false;
        self.store.save();
        self.speaker.set_target(None);
        cx.notify();
    }

    pub(crate) fn set_launch_at_login(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.launch_at_login = bridge::set_launch_at_login(enabled);
        self.last_login_refresh = Instant::now();
        cx.notify();
    }

    pub(crate) fn set_launch_in_menu_bar(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.store.launch_in_menu_bar = enabled;
        self.store.save();
        cx.notify();
    }

    pub(crate) fn set_menu_bar_icon(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.store.menu_bar_icon = visible;
        self.store.save();
        bridge::set_menu_bar_icon(visible);
        cx.notify();
    }

    pub(crate) fn set_orca_menu_bar(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.store.orca_menu_bar = enabled;
        self.store.save();
        self.orca_menu_bar =
            bridge::set_orca_menu_bar(enabled, self.store.orca_menu_bar_activity_only);
        self.last_orca_refresh = Instant::now();
        cx.notify();
    }

    pub(crate) fn set_orca_activity_only(&mut self, activity_only: bool, cx: &mut Context<Self>) {
        self.store.orca_menu_bar_activity_only = activity_only;
        self.store.save();
        self.orca_menu_bar = bridge::set_orca_menu_bar(self.store.orca_menu_bar, activity_only);
        self.last_orca_refresh = Instant::now();
        cx.notify();
    }

    pub(crate) fn refresh_orca_status(&mut self, cx: &mut Context<Self>) {
        self.orca_menu_bar = bridge::orca_menu_bar_status();
        self.last_orca_refresh = Instant::now();
        cx.notify();
    }

    pub(crate) fn open_orca(&mut self, cx: &mut Context<Self>) {
        bridge::open_orca();
        cx.notify();
    }

    pub(crate) fn set_mic_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.store.mic_enabled = enabled;
        self.store.save();
        self.microphone.set_enabled(enabled);
        cx.notify();
    }

    pub(crate) fn set_mic_on_demand(&mut self, on_demand: bool, cx: &mut Context<Self>) {
        self.microphone.set_on_demand(on_demand, &mut self.store);
        cx.notify();
    }

    pub(crate) fn set_mic_preferred_device(&mut self, uid: Option<String>, cx: &mut Context<Self>) {
        self.microphone.set_preferred_device(uid, &mut self.store);
        cx.notify();
    }

    pub(crate) fn install_clean_mic_driver(&mut self, cx: &mut Context<Self>) {
        self.microphone.install_driver();
        cx.notify();
    }

    pub(crate) fn request_mic_permission(&mut self, cx: &mut Context<Self>) {
        self.microphone.request_mic_permission();
        cx.notify();
    }

    pub(crate) fn open_mic_settings(&mut self, cx: &mut Context<Self>) {
        self.microphone.open_mic_settings();
        cx.notify();
    }

    pub(crate) fn refresh_mic_status(&mut self, cx: &mut Context<Self>) {
        self.microphone.trigger_refresh();
        cx.notify();
    }

    pub(crate) fn open_login_items(&mut self, cx: &mut Context<Self>) {
        bridge::open_login_items_settings();
        cx.notify();
    }

    pub(crate) fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::Settings {
            self.launch_at_login = bridge::launch_at_login();
            self.last_login_refresh = Instant::now();
        }
        if page == Page::Orca {
            self.orca_menu_bar = bridge::orca_menu_bar_status();
            self.last_orca_refresh = Instant::now();
        }
        if page == Page::Microphone {
            self.microphone.trigger_refresh();
        }
        if page != Page::Mouse {
            self.selected = None;
            self.name_input = None;
            self.name_input_owner = None;
            self.name_subscription = None;
            self.delay_input = None;
            self.delay_input_owner = None;
            self.delay_subscription = None;
            self.key_capture = None;
            self.key_capture_subscription = None;
        }
        cx.notify();
    }

    // ----- mutations -----------------------------------------------------------

    pub(crate) fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if let Some(automation) = self.store.get_mut(id) {
            automation.enabled = enabled;
        }
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn set_trigger(
        &mut self,
        id: &str,
        trigger: crate::model::MouseTrigger,
        cx: &mut Context<Self>,
    ) {
        if self.store.trigger_used_by_other(trigger, id) {
            return;
        }
        if let Some(automation) = self.store.get_mut(id) {
            automation.trigger = trigger;
        }
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn begin_key_capture(
        &mut self,
        target: KeyCaptureTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.key_capture = Some(target);
        let focus = self.capture_focus(target).clone();
        self.key_capture_subscription = Some(cx.on_blur(&focus, window, |this, _, cx| {
            if this.key_capture.take().is_some() {
                this.key_capture_subscription = None;
                cx.notify();
            }
        }));
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn capture_focus(&self, target: KeyCaptureTarget) -> &FocusHandle {
        match target {
            KeyCaptureTarget::Short => &self.short_capture_focus,
            KeyCaptureTarget::LongPress => &self.long_capture_focus,
            KeyCaptureTarget::PinToTop => &self.pin_capture_focus,
        }
    }

    pub(crate) fn cancel_key_capture(&mut self, cx: &mut Context<Self>) {
        self.key_capture = None;
        self.key_capture_subscription = None;
        cx.notify();
    }

    /// Assign the key that was pressed while a capture field was armed. The
    /// modifiers come from the same keystroke, so a shortcut can be recorded in
    /// one press instead of toggling chips afterwards.
    pub(crate) fn captured_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(target) = self.key_capture else {
            return;
        };
        let Some((key, implied_shift)) = Key::from_keystroke(&event.keystroke.key) else {
            return;
        };

        let modifiers = Modifiers {
            command: event.keystroke.modifiers.platform,
            option: event.keystroke.modifiers.alt,
            control: event.keystroke.modifiers.control,
            shift: event.keystroke.modifiers.shift || implied_shift,
        };

        if target == KeyCaptureTarget::PinToTop {
            self.key_capture = None;
            self.key_capture_subscription = None;
            self.set_pin_to_top_hotkey(KeyAction { key, modifiers }, cx);
            return;
        }

        let Some(id) = self.selected.clone() else {
            return;
        };

        if let Some(automation) = self.store.get_mut(&id) {
            match target {
                KeyCaptureTarget::Short => {
                    automation.key = KeyAction { key, modifiers };
                }
                KeyCaptureTarget::LongPress => {
                    if let Some(action) = automation.long_press.as_mut() {
                        action.key = key;
                        action.modifiers = modifiers;
                    }
                }
                KeyCaptureTarget::PinToTop => {}
            }
        }

        self.key_capture = None;
        self.key_capture_subscription = None;
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn set_pin_to_top_hotkey(&mut self, action: KeyAction, cx: &mut Context<Self>) {
        if !action.modifiers.command && !action.modifiers.option && !action.modifiers.control {
            self.pin_hotkey_error =
                Some("Use at least one modifier (⌘, ⌥, or ⌃).".into());
            cx.notify();
            return;
        }

        let ok = bridge::set_pin_to_top_hotkey(action.key.virtual_key(), action.modifiers.flags());
        if ok {
            self.store.pin_to_top_hotkey = action;
            self.store.save();
            self.pin_hotkey_error = None;
        } else {
            self.pin_hotkey_error =
                Some("That shortcut is already in use. Choose another one.".into());
        }
        cx.notify();
    }

    pub(crate) fn reset_pin_to_top_hotkey(&mut self, cx: &mut Context<Self>) {
        self.set_pin_to_top_hotkey(default_pin_to_top_hotkey(), cx);
    }

    pub(crate) fn set_pin_show_on_all_spaces(&mut self, on: bool, cx: &mut Context<Self>) {
        self.store.pin_show_on_all_spaces = on;
        self.store.save();
        bridge::set_pin_show_on_all_spaces(on);
        cx.notify();
    }

    pub(crate) fn toggle_modifier(&mut self, id: &str, modifier: Modifier, cx: &mut Context<Self>) {
        if let Some(automation) = self.store.get_mut(id) {
            let modifiers = &mut automation.key.modifiers;
            let slot = match modifier {
                Modifier::Command => &mut modifiers.command,
                Modifier::Option => &mut modifiers.option,
                Modifier::Control => &mut modifiers.control,
                Modifier::Shift => &mut modifiers.shift,
            };
            *slot = !*slot;
        }
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn set_long_press_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(automation) = self.store.get_mut(id) {
            if enabled {
                if automation.long_press.is_none() {
                    // Start from the short action; the editor immediately asks
                    // for the real long-press key. Nothing is baked in.
                    automation.long_press = Some(automation.key);
                }
            } else {
                automation.long_press = None;
            }
        }
        self.store.save();
        self.sync_engine();
        if !enabled {
            self.key_capture = None;
            self.key_capture_subscription = None;
        }
        cx.notify();
    }

    pub(crate) fn toggle_long_press_modifier(
        &mut self,
        id: &str,
        modifier: Modifier,
        cx: &mut Context<Self>,
    ) {
        if let Some(automation) = self.store.get_mut(id) {
            if let Some(action) = automation.long_press.as_mut() {
                let modifiers = &mut action.modifiers;
                let slot = match modifier {
                    Modifier::Command => &mut modifiers.command,
                    Modifier::Option => &mut modifiers.option,
                    Modifier::Control => &mut modifiers.control,
                    Modifier::Shift => &mut modifiers.shift,
                };
                *slot = !*slot;
            }
        }
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn set_swallow(&mut self, id: &str, swallow: bool, cx: &mut Context<Self>) {
        if let Some(automation) = self.store.get_mut(id) {
            automation.swallow = swallow;
        }
        self.store.save();
        self.sync_engine();
        cx.notify();
    }

    pub(crate) fn request_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.confirm_delete_for.as_deref() == Some(id) {
            self.store.remove(id);
            self.sync_engine();
            self.close_editor(cx);
        } else {
            self.confirm_delete_for = Some(id.to_string());
            cx.notify();
        }
    }

    // ----- permissions ---------------------------------------------------------

    pub(crate) fn grant(&mut self, kind: PermissionKind, cx: &mut Context<Self>) {
        bridge::request_permission(kind);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(450));
            bridge::open_settings(kind);
        });
        cx.notify();
    }

    pub(crate) fn check_permissions(&mut self, cx: &mut Context<Self>) {
        let trusted_before = self.engine.permissions.accessibility;
        self.engine.refresh();
        if !trusted_before && self.engine.permissions.accessibility {
            self.sync_engine();
        }
        cx.notify();
    }

    pub(crate) fn restart_engine(&mut self, cx: &mut Context<Self>) {
        self.engine.stop();
        self.sync_engine();
        cx.notify();
    }

    // ----- chrome --------------------------------------------------------------

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mouse_active = self.page == Page::Mouse;
        let speaker_active = self.page == Page::Speaker;
        let orca_active = self.page == Page::Orca;
        let mic_active = self.page == Page::Microphone;
        let pin_active = self.page == Page::PinToTop;
        let permissions_active = self.page == Page::Permissions;
        let settings_active = self.page == Page::Settings;
        let enabled = self.store.enabled_count();
        let total = self.store.automations.len();

        let issue = self.issue_summary(cx);

        v_flex()
            .w(px(232.))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                v_flex().px(px(12.)).pt(px(46.)).pb(px(20.)).child(
                    div()
                        .w_full()
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .child(ui::brand(cx)),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .px(px(12.))
                    .gap(px(22.))
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(ui::section_label("AUTOMATIONS", cx))
                            .child(ui::nav_item(
                                "nav-mouse",
                                "Mouse",
                                IconName::Mouse,
                                mouse_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Mouse, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-speaker",
                                "Speaker",
                                IconName::AudioLines,
                                speaker_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Speaker, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-orca",
                                "Orca",
                                IconName::Bot,
                                orca_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Orca, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-microphone",
                                "Microphone",
                                IconName::MicVocal,
                                mic_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Microphone, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-pin-to-top",
                                "Pin to Top",
                                IconName::Pin,
                                pin_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::PinToTop, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-keyboard",
                                "Keyboard",
                                IconName::Keyboard,
                                false,
                                true,
                                |_, _, _| {},
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-shortcuts",
                                "Shortcuts",
                                IconName::Command,
                                false,
                                true,
                                |_, _, _| {},
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(ui::section_label("SYSTEM", cx))
                            .child(ui::nav_item(
                                "nav-permissions",
                                "Permissions",
                                IconName::ShieldCheck,
                                permissions_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Permissions, cx)),
                                cx,
                            ))
                            .child(ui::nav_item(
                                "nav-settings",
                                "Settings",
                                IconName::Settings,
                                settings_active,
                                false,
                                cx.listener(|this, _, _, cx| this.set_page(Page::Settings, cx)),
                                cx,
                            )),
                    ),
            )
            .children(
                issue.map(|(color, title, detail, needs_permission, show_counts)| {
                    v_flex()
                        .p(px(12.))
                        .gap(px(8.))
                        .child(
                            v_flex()
                                .w_full()
                                .p(px(11.))
                                .gap(px(7.))
                                .rounded(px(9.))
                                .bg(theme.sidebar_accent.opacity(0.55))
                                .child(
                                    h_flex()
                                        .gap(px(7.))
                                        .child(ui::status_dot(color))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .font_medium()
                                                .text_color(theme.sidebar_foreground)
                                                .child(title),
                                        )
                                        .child(div().flex_1())
                                        .children(show_counts.then(|| {
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.muted_foreground)
                                                .child(format!("{enabled}/{total}"))
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.muted_foreground)
                                        .child(detail),
                                ),
                        )
                        .children(needs_permission.then(|| {
                            div()
                                .px(px(2.))
                                .text_size(px(9.5))
                                .text_color(theme.muted_foreground.opacity(0.8))
                                .child("Permissions handled in this app")
                        }))
                }),
            )
    }

    fn status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let enabled = self.store.enabled_count();
        let total = self.store.automations.len();
        let version = self.bridge_version.clone();
        let issue = self.issue_summary(cx);

        h_flex()
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .px(px(16.))
            .gap(px(14.))
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .text_size(px(10.5))
            .text_color(theme.muted_foreground)
            .children(issue.map(|(color, title, _, _, _)| {
                h_flex()
                    .gap(px(7.))
                    .child(ui::status_dot(color))
                    .child(title)
            }))
            .child(div().flex_1())
            .child(format!("{enabled} of {total} mappings on"))
            .child(div().h(px(10.)).w(px(1.)).bg(theme.border))
            .child(if version.is_empty() || version == "unavailable" {
                "Mouse engine unavailable".to_string()
            } else {
                format!("Swift mouse engine {version}")
            })
    }

    fn page_content(&mut self, cx: &Context<Self>) -> AnyElement {
        match self.page {
            Page::Mouse => self.mouse_page(cx).into_any_element(),
            Page::Speaker => self.speaker_page(cx).into_any_element(),
            Page::Orca => self.orca_page(cx).into_any_element(),
            Page::Microphone => self.microphone_page(cx).into_any_element(),
            Page::PinToTop => self.pin_to_top_page(cx).into_any_element(),
            Page::Permissions => self.permissions_page(cx).into_any_element(),
            Page::Settings => self.settings_page(cx).into_any_element(),
        }
    }

    fn side_panel(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        match self.page {
            Page::Mouse if self.selected.is_some() => Some(self.inspector(cx).into_any_element()),
            Page::Mouse => Some(self.mouse_details(cx).into_any_element()),
            Page::Speaker => Some(self.speaker_details(cx).into_any_element()),
            Page::Orca | Page::Microphone | Page::PinToTop => None,
            Page::Permissions => None,
            Page::Settings => None,
        }
    }

    fn issue_summary(&self, cx: &App) -> Option<(Hsla, String, String, bool, bool)> {
        let enabled = self.store.enabled_count();
        if !self.engine.permissions.can_remap() || self.engine.status.error.is_some() {
            let detail = self
                .engine
                .error()
                .unwrap_or("Grant permissions to enable automations")
                .to_string();
            return Some((
                self.status_color(cx),
                self.engine.summary(enabled).to_string(),
                detail,
                !self.engine.permissions.can_remap(),
                true,
            ));
        }
        if let Some(err) = self.microphone.last_error() {
            return Some((
                cx.theme().danger,
                "Clean Mic needs attention".to_string(),
                err.to_string(),
                false,
                false,
            ));
        }
        None
    }

    pub(crate) fn status_color(&self, cx: &App) -> Hsla {
        if self.engine.running() {
            cx.theme().success
        } else if !self.engine.permissions.can_remap() {
            cx.theme().warning
        } else if self.engine.status.error.is_some() {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyCaptureTarget {
    Short,
    LongPress,
    PinToTop,
}

#[derive(Clone, Copy)]
pub(crate) enum Modifier {
    Command,
    Option,
    Control,
    Shift,
}

impl Render for Automations {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.page_content(cx);
        let side_panel = self.side_panel(cx);

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                // The titlebar is transparent, so give the top strip a drag
                // target that does not interfere with the page header below.
                div()
                    .id("window-drag")
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(30.))
                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    }),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.sidebar(cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_stretch()
                            .justify_center()
                            .child(
                                h_flex()
                                    .w_full()
                                    .max_w(px(1460.))
                                    .items_stretch()
                                    .child(div().flex_1().min_w_0().h_full().child(content))
                                    .children(side_panel),
                            ),
                    ),
            )
            .child(self.status_bar(cx))
    }
}
