//! The Rust side of the Swift mouse engine.
//!
//! Swift owns the CGEvent tap and does the latency-sensitive work. This module
//! only marshals JSON across the C ABI and turns it into typed state for the
//! UI. On non-macOS builds the same interface reports that the engine is
//! unavailable, so the rest of the app still compiles.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Which macOS permission pane to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionKind {
    Accessibility,
    InputMonitoring,
    PostEvents,
}

impl PermissionKind {
    fn code(self) -> i32 {
        match self {
            Self::Accessibility => 0,
            Self::InputMonitoring => 1,
            Self::PostEvents => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Permissions {
    #[serde(default)]
    pub accessibility: bool,
    #[serde(default)]
    pub input_monitoring: bool,
    #[serde(default)]
    pub post_events: bool,
}

impl Permissions {
    /// Whether the engine can both observe mouse buttons and send keys.
    pub fn can_remap(&self) -> bool {
        self.accessibility && self.post_events
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct EngineStatus {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub tap_active: bool,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub input_monitoring: bool,
    #[serde(default)]
    pub post_events: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub counts: HashMap<String, u64>,
    #[serde(default)]
    pub last_fired_ms: HashMap<String, u64>,
    #[serde(default)]
    pub fired_total: u64,
    #[serde(default)]
    pub tap_disabled_count: u64,
}

impl EngineStatus {
    pub fn error_description(&self) -> Option<&'static str> {
        match self.error.as_deref()? {
            "accessibility_required" => Some("Accessibility access is required."),
            "post_events_denied" => Some("macOS is blocking synthetic key presses."),
            "event_tap_unavailable" => {
                Some("The system did not allow the mouse listener to start.")
            }
            "event_tap_start_timeout" => Some("The mouse listener did not start in time."),
            "key_event_creation_failed" => Some("A key press could not be created."),
            "no_mappings" => Some("No mappings are enabled."),
            "unsupported_platform" => Some("Mouse automations are macOS-only for now."),
            _ => Some("The mouse engine stopped unexpectedly."),
        }
    }
}

/// A point-in-time snapshot of the Mac's audio outputs.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct AudioStatus {
    #[serde(default)]
    pub default_output_name: String,
    #[serde(default)]
    pub default_output_alive: bool,
    #[serde(default)]
    pub any_output_running: bool,
    #[serde(default)]
    pub default_output_id: Option<u64>,
    #[serde(default)]
    pub outputs: Vec<AudioOutput>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct AudioOutput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub alive: bool,
    #[serde(default)]
    pub id: u64,
}

/// An external pointing device currently visible to IOKit HID.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct MouseDevice {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub connection: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub battery: Option<u8>,
    #[serde(default)]
    pub charging: bool,
    #[serde(default)]
    pub bluetooth: bool,
    #[serde(default)]
    pub vendor_id: u32,
    #[serde(default)]
    pub product_id: u32,
    #[serde(default)]
    pub location_id: u64,
}

/// Live state of the external mouse's pointer-speed property.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PointerSpeedStatus {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub value: f64,
    #[serde(default)]
    pub applied: u64,
}

/// Whether macOS will open the app after the user logs in.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct LaunchAtLoginStatus {
    /// The app is a signed bundle and the OS supports login items.
    #[serde(default)]
    pub supported: bool,
    /// Running from an `.app` rather than a plain `cargo run` binary.
    #[serde(default)]
    pub bundled: bool,
    /// Registered as a login item or waiting for the user's approval.
    #[serde(default)]
    pub enabled: bool,
    /// Registered, but macOS needs the user to allow it in System Settings.
    #[serde(default)]
    pub requires_approval: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// State of the optional Orca menu bar item owned by Automations.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct OrcaMenuBarStatus {
    /// Orca.app and its CLI were found on this Mac.
    #[serde(default)]
    pub installed: bool,
    /// The user asked for the Automations-owned Orca item.
    #[serde(default)]
    pub enabled: bool,
    /// Keep the item hidden until an agent starts working or needs help.
    #[serde(default)]
    pub activity_only: bool,
    /// Count failed or interrupted turns as needing attention.
    #[serde(default)]
    pub show_errors: bool,
    /// Whether the menu bar item is currently visible.
    #[serde(default)]
    pub visible: bool,
    /// Orca is running and can be queried.
    #[serde(default)]
    pub running: bool,
    /// One of idle, working, done, or needs.
    #[serde(default)]
    pub state: String,
    /// Human-readable line, e.g. "Orca: 2 working".
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
}

impl OrcaMenuBarStatus {
    /// Label for the status pill on the Orca page.
    #[cfg(test)]
    pub fn state_label(&self) -> &'static str {
        match self.state.as_str() {
            "needs" => "Needs you",
            "done" => "Completed",
            "working" => "Working",
            _ => "Idle",
        }
    }
}

#[derive(Default, Deserialize)]
struct MouseDeviceList {
    #[serde(default)]
    devices: Vec<MouseDevice>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EngineConfig {
    pub mappings: Vec<EngineMapping>,
    /// Multiplier applied to non-continuous (external wheel) scroll events.
    pub scroll_speed: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct EngineMapping {
    pub id: String,
    /// CGEvent mouse button number: 2 is middle, 3 is back, 4 is forward.
    pub button: u8,
    /// macOS virtual key code.
    pub key_code: u16,
    /// CGEventFlags raw value for modifiers.
    pub flags: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_press: Option<EngineLongPress>,
    pub swallow: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EngineLongPress {
    /// macOS virtual key code sent when the threshold is reached.
    pub key_code: u16,
    /// CGEventFlags raw value for modifiers.
    pub flags: u64,
    pub threshold_ms: u32,
}

pub fn version() -> String {
    imp::version()
}

pub fn permissions() -> Permissions {
    imp::permissions()
}

pub fn request_permission(kind: PermissionKind) -> Permissions {
    imp::request_permission(kind)
}

pub fn open_settings(kind: PermissionKind) {
    imp::open_settings(kind)
}

pub fn start(config: &EngineConfig) -> EngineStatus {
    imp::start(config)
}

pub fn stop() -> EngineStatus {
    imp::stop()
}

pub fn status() -> EngineStatus {
    imp::status()
}

pub fn audio_status() -> AudioStatus {
    imp::audio_status()
}

pub fn mouse_devices() -> Vec<MouseDevice> {
    imp::mouse_devices()
}

pub fn pointer_speed() -> PointerSpeedStatus {
    imp::pointer_speed()
}

pub fn set_pointer_speed(speed: f64) -> PointerSpeedStatus {
    imp::set_pointer_speed(speed)
}

pub fn launch_at_login() -> LaunchAtLoginStatus {
    imp::launch_at_login()
}

pub fn set_launch_at_login(enabled: bool) -> LaunchAtLoginStatus {
    imp::set_launch_at_login(enabled)
}

pub fn open_login_items_settings() {
    imp::open_login_items_settings()
}

pub fn orca_menu_bar_status() -> OrcaMenuBarStatus {
    imp::orca_menu_bar_status()
}

pub fn set_orca_menu_bar(enabled: bool, activity_only: bool) -> OrcaMenuBarStatus {
    imp::set_orca_menu_bar(enabled, activity_only)
}

pub fn set_orca_show_errors(show: bool) -> OrcaMenuBarStatus {
    imp::set_orca_show_errors(show)
}

pub fn open_orca() {
    imp::open_orca()
}

/// Install the menu bar item. Safe to call more than once.
pub fn install_menu_bar(app_name: &str) {
    imp::install_menu_bar(app_name);
}

/// Show or hide the main Automations icon in the menu bar.
pub fn set_menu_bar_icon(visible: bool) {
    imp::set_menu_bar_icon(visible);
}

/// Hide the main window for the menu bar. Returns true when the close should be
/// cancelled; false lets a real quit close the window.
pub fn hide_window() -> bool {
    imp::hide_window()
}

/// Let the window close as part of a real quit.
pub fn begin_quit() {
    imp::begin_quit();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    use serde::de::DeserializeOwned;

    use super::{
        AudioStatus, EngineConfig, EngineStatus, LaunchAtLoginStatus, MouseDevice, MouseDeviceList,
        OrcaMenuBarStatus, PermissionKind, Permissions, PointerSpeedStatus,
    };

    unsafe extern "C" {
        fn mb_version() -> *mut c_char;
        fn mb_permissions() -> *mut c_char;
        fn mb_request_permission(kind: i32) -> *mut c_char;
        fn mb_open_settings(kind: i32);
        fn mb_launch_at_login_status() -> *mut c_char;
        fn mb_set_launch_at_login(enabled: i32) -> *mut c_char;
        fn mb_open_login_items_settings();
        fn mb_orca_menu_bar_status() -> *mut c_char;
        fn mb_set_orca_menu_bar(enabled: i32, activity_only: i32) -> *mut c_char;
        fn mb_set_orca_show_errors(show: i32) -> *mut c_char;
        fn mb_open_orca();
        fn mb_engine_start(config_json: *const c_char) -> *mut c_char;
        fn mb_engine_stop() -> *mut c_char;
        fn mb_engine_status() -> *mut c_char;
        fn mb_audio_status() -> *mut c_char;
        fn mb_mouse_devices() -> *mut c_char;
        fn mb_pointer_speed() -> *mut c_char;
        fn mb_set_pointer_speed(speed: f64) -> *mut c_char;
        fn mb_menu_bar_install(app_name: *const c_char);
        fn mb_set_menu_bar_icon(visible: i32);
        fn mb_menu_bar_hide() -> i32;
        fn mb_menu_bar_begin_quit();
        fn mb_free(pointer: *mut c_char);
    }

    fn take_string(pointer: *mut c_char) -> String {
        if pointer.is_null() {
            return String::new();
        }
        // SAFETY: the Swift side always hands back a NUL-terminated strdup'd
        // string, which we release exactly once with mb_free.
        let value = unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned();
        unsafe { mb_free(pointer) };
        value
    }

    fn parse<T: DeserializeOwned + Default>(json: String) -> T {
        serde_json::from_str(&json).unwrap_or_default()
    }

    pub fn version() -> String {
        take_string(unsafe { mb_version() })
    }

    pub fn permissions() -> Permissions {
        parse(take_string(unsafe { mb_permissions() }))
    }

    pub fn request_permission(kind: PermissionKind) -> Permissions {
        parse(take_string(unsafe { mb_request_permission(kind.code()) }))
    }

    pub fn open_settings(kind: PermissionKind) {
        unsafe { mb_open_settings(kind.code()) };
    }

    pub fn start(config: &EngineConfig) -> EngineStatus {
        let json = serde_json::to_string(config).unwrap_or_else(|_| "{\"mappings\":[]}".into());
        let config = CString::new(json).unwrap_or_default();
        parse(take_string(unsafe { mb_engine_start(config.as_ptr()) }))
    }

    pub fn stop() -> EngineStatus {
        parse(take_string(unsafe { mb_engine_stop() }))
    }

    pub fn status() -> EngineStatus {
        parse(take_string(unsafe { mb_engine_status() }))
    }

    pub fn audio_status() -> AudioStatus {
        parse(take_string(unsafe { mb_audio_status() }))
    }

    pub fn mouse_devices() -> Vec<MouseDevice> {
        let list: MouseDeviceList = parse(take_string(unsafe { mb_mouse_devices() }));
        list.devices
    }

    pub fn pointer_speed() -> PointerSpeedStatus {
        parse(take_string(unsafe { mb_pointer_speed() }))
    }

    pub fn set_pointer_speed(speed: f64) -> PointerSpeedStatus {
        parse(take_string(unsafe { mb_set_pointer_speed(speed) }))
    }

    pub fn launch_at_login() -> LaunchAtLoginStatus {
        parse(take_string(unsafe { mb_launch_at_login_status() }))
    }

    pub fn set_launch_at_login(enabled: bool) -> LaunchAtLoginStatus {
        parse(take_string(unsafe {
            mb_set_launch_at_login(if enabled { 1 } else { 0 })
        }))
    }

    pub fn open_login_items_settings() {
        unsafe { mb_open_login_items_settings() };
    }

    pub fn orca_menu_bar_status() -> OrcaMenuBarStatus {
        parse(take_string(unsafe { mb_orca_menu_bar_status() }))
    }

    pub fn set_orca_menu_bar(enabled: bool, activity_only: bool) -> OrcaMenuBarStatus {
        parse(take_string(unsafe {
            mb_set_orca_menu_bar(
                if enabled { 1 } else { 0 },
                if activity_only { 1 } else { 0 },
            )
        }))
    }

    pub fn set_orca_show_errors(show: bool) -> OrcaMenuBarStatus {
        parse(take_string(unsafe {
            mb_set_orca_show_errors(if show { 1 } else { 0 })
        }))
    }

    pub fn open_orca() {
        unsafe { mb_open_orca() };
    }

    pub fn install_menu_bar(app_name: &str) {
        let name = CString::new(app_name).unwrap_or_default();
        unsafe { mb_menu_bar_install(name.as_ptr()) };
    }

    pub fn set_menu_bar_icon(visible: bool) {
        unsafe { mb_set_menu_bar_icon(if visible { 1 } else { 0 }) };
    }

    pub fn hide_window() -> bool {
        unsafe { mb_menu_bar_hide() != 0 }
    }

    pub fn begin_quit() {
        unsafe { mb_menu_bar_begin_quit() };
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{
        AudioStatus, EngineConfig, EngineStatus, LaunchAtLoginStatus, MouseDevice, MouseDeviceList,
        OrcaMenuBarStatus, PermissionKind, Permissions, PointerSpeedStatus,
    };

    pub fn version() -> String {
        "unavailable".into()
    }

    pub fn permissions() -> Permissions {
        Permissions::default()
    }

    pub fn request_permission(_kind: PermissionKind) -> Permissions {
        Permissions::default()
    }

    pub fn open_settings(_kind: PermissionKind) {}

    pub fn start(_config: &EngineConfig) -> EngineStatus {
        EngineStatus {
            error: Some("unsupported_platform".into()),
            ..Default::default()
        }
    }

    pub fn stop() -> EngineStatus {
        EngineStatus::default()
    }

    pub fn status() -> EngineStatus {
        EngineStatus {
            error: Some("unsupported_platform".into()),
            ..Default::default()
        }
    }

    pub fn audio_status() -> AudioStatus {
        AudioStatus::default()
    }

    pub fn mouse_devices() -> Vec<MouseDevice> {
        Vec::new()
    }

    pub fn pointer_speed() -> PointerSpeedStatus {
        PointerSpeedStatus::default()
    }

    pub fn set_pointer_speed(_speed: f64) -> PointerSpeedStatus {
        PointerSpeedStatus::default()
    }

    pub fn launch_at_login() -> LaunchAtLoginStatus {
        LaunchAtLoginStatus::default()
    }

    pub fn set_launch_at_login(_enabled: bool) -> LaunchAtLoginStatus {
        LaunchAtLoginStatus::default()
    }

    pub fn open_login_items_settings() {}

    pub fn orca_menu_bar_status() -> OrcaMenuBarStatus {
        OrcaMenuBarStatus::default()
    }

    pub fn set_orca_menu_bar(_enabled: bool, _activity_only: bool) -> OrcaMenuBarStatus {
        OrcaMenuBarStatus::default()
    }

    pub fn set_orca_show_errors(_show: bool) -> OrcaMenuBarStatus {
        OrcaMenuBarStatus::default()
    }

    pub fn open_orca() {}

    pub fn install_menu_bar(_app_name: &str) {}

    pub fn set_menu_bar_icon(_visible: bool) {}

    pub fn hide_window() -> bool {
        false
    }

    pub fn begin_quit() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_swift_bridge_reports_a_version() {
        assert!(!version().is_empty());
    }

    #[test]
    fn audio_snapshot_parses() {
        let raw = r#"{
            "default_output_name": "boAt Stone 352",
            "default_output_alive": true,
            "any_output_running": false,
            "default_output_id": 42,
            "outputs": [{"name": "boAt Stone 352", "running": false, "alive": true, "id": 42}]
        }"#;
        let status: AudioStatus = serde_json::from_str(raw).unwrap();
        assert_eq!(status.default_output_name, "boAt Stone 352");
        assert_eq!(status.default_output_id, Some(42));
        assert_eq!(status.outputs.len(), 1);
    }

    #[test]
    #[ignore = "requires a macOS audio output device"]
    fn coreaudio_reports_a_default_output() {
        let status = audio_status();
        assert!(
            !status.default_output_name.is_empty(),
            "CoreAudio should report a default output device"
        );
    }

    #[test]
    fn mouse_device_snapshot_parses() {
        let raw = r#"{
            "devices": [
                {"name":"Wireless Device","connection":"USB receiver","transport":"USB","battery":null,
                 "charging":false,"bluetooth":false,"vendor_id":12625,"product_id":12320,"location_id":17891328},
                {"name":"MX Master 3S","connection":"Bluetooth","transport":"Bluetooth","battery":74,
                 "charging":false,"bluetooth":true,"vendor_id":1,"product_id":2,"location_id":0}
            ]
        }"#;
        let list: MouseDeviceList = serde_json::from_str(raw).unwrap();
        assert_eq!(list.devices.len(), 2);
        assert_eq!(list.devices[0].connection, "USB receiver");
        assert_eq!(list.devices[1].battery, Some(74));
        assert!(list.devices[1].bluetooth);
    }

    #[test]
    #[ignore = "requires IOKit HID devices"]
    fn hid_mouse_devices_are_readable() {
        println!("{:?}", mouse_devices());
    }

    #[test]
    fn engine_config_serializes_the_scroll_multiplier() {
        let config = EngineConfig {
            mappings: Vec::new(),
            scroll_speed: 2.0,
        };
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("\"scroll_speed\":2.0"));
    }

    #[test]
    fn launch_at_login_snapshot_parses() {
        let raw = r#"{
            "supported": true,
            "bundled": true,
            "enabled": true,
            "requires_approval": true
        }"#;
        let status: LaunchAtLoginStatus = serde_json::from_str(raw).unwrap();
        assert!(status.supported);
        assert!(status.enabled);
        assert!(status.requires_approval);
        assert!(status.error.is_none());

        let raw = r#"{
            "supported": false,
            "bundled": false,
            "enabled": false,
            "error": "operation not permitted"
        }"#;
        let status: LaunchAtLoginStatus = serde_json::from_str(raw).unwrap();
        assert!(!status.supported);
        assert!(!status.bundled);
        assert_eq!(status.error.as_deref(), Some("operation not permitted"));
    }

    #[test]
    fn orca_menu_bar_snapshot_parses() {
        let raw = r#"{
            "installed": true,
            "enabled": true,
            "activity_only": true,
            "show_errors": true,
            "visible": true,
            "running": true,
            "state": "needs",
            "summary": "1 agent needs you · 2 agents working",
            "error": null
        }"#;
        let status: OrcaMenuBarStatus = serde_json::from_str(raw).unwrap();
        assert!(status.installed);
        assert!(status.enabled);
        assert!(status.activity_only);
        assert!(status.show_errors);
        assert!(status.visible);
        assert!(status.running);
        assert_eq!(status.state, "needs");
        assert_eq!(status.state_label(), "Needs you");
        assert_eq!(status.summary, "1 agent needs you · 2 agents working");
        assert!(status.error.is_none());
    }

    #[test]
    fn permission_snapshot_round_trips() {
        // Values depend on the machine running the tests; the call itself
        // must not trap or panic.
        let permissions = permissions();
        assert!(permissions.can_remap() || !permissions.accessibility);
    }
}
