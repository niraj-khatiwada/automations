//! The automation model and its on-disk store.
//!
//! Everything the app can run lives here. Mouse mappings are the first
//! automation family; the shape is deliberately small so a new trigger type can
//! be added without disturbing the store or the engine plumbing.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::bridge::{EngineLongPress, EngineMapping};

/// A physical mouse button exposed by the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseTrigger {
    #[default]
    Middle,
    Back,
    Forward,
    Button6,
    Button7,
    Button8,
}

impl MouseTrigger {
    pub const ALL: [Self; 6] = [
        Self::Middle,
        Self::Back,
        Self::Forward,
        Self::Button6,
        Self::Button7,
        Self::Button8,
    ];

    /// CGEvent button number.
    pub fn button(self) -> u8 {
        match self {
            Self::Middle => 2,
            Self::Back => 3,
            Self::Forward => 4,
            Self::Button6 => 5,
            Self::Button7 => 6,
            Self::Button8 => 7,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Middle => "Middle click",
            Self::Back => "Back button",
            Self::Forward => "Forward button",
            Self::Button6 => "Button 6",
            Self::Button7 => "Button 7",
            Self::Button8 => "Button 8",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Middle => "Middle",
            Self::Back => "Back",
            Self::Forward => "Forward",
            Self::Button6 => "Button 6",
            Self::Button7 => "Button 7",
            Self::Button8 => "Button 8",
        }
    }
}

/// A key that a mapping can send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    #[default]
    Return,
    KeypadEnter,
    Escape,
    Tab,
    Space,
    Backtick,
    Backspace,
    ForwardDelete,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    /// Any other macOS virtual key code, captured from the user's keyboard.
    Custom(u16),
}

impl Key {
    /// macOS virtual key code.
    pub fn virtual_key(self) -> u16 {
        match self {
            Self::Return => 0x24,
            Self::KeypadEnter => 0x4C,
            Self::Escape => 0x35,
            Self::Tab => 0x30,
            Self::Space => 0x31,
            Self::Backtick => 0x32,
            Self::Backspace => 0x33,
            Self::ForwardDelete => 0x75,
            Self::ArrowLeft => 0x7B,
            Self::ArrowRight => 0x7C,
            Self::ArrowDown => 0x7D,
            Self::ArrowUp => 0x7E,
            Self::Home => 0x73,
            Self::End => 0x77,
            Self::PageUp => 0x74,
            Self::PageDown => 0x79,
            Self::Custom(code) => code,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Return => "Return",
            Self::KeypadEnter => "Enter",
            Self::Escape => "Escape",
            Self::Tab => "Tab",
            Self::Space => "Space",
            Self::Backtick => "Backtick",
            Self::Backspace => "Backspace",
            Self::ForwardDelete => "Delete",
            Self::ArrowUp => "Up arrow",
            Self::ArrowDown => "Down arrow",
            Self::ArrowLeft => "Left arrow",
            Self::ArrowRight => "Right arrow",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "Page Up",
            Self::PageDown => "Page Down",
            Self::Custom(code) => custom_key_name(code).0,
        }
    }

    /// The short label drawn inside a keycap.
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Return => "return",
            Self::KeypadEnter => "enter",
            Self::Escape => "esc",
            Self::Tab => "tab",
            Self::Space => "space",
            Self::Backtick => "backtick",
            Self::Backspace => "delete",
            Self::ForwardDelete => "fwd del",
            Self::ArrowUp => "up",
            Self::ArrowDown => "down",
            Self::ArrowLeft => "left",
            Self::ArrowRight => "right",
            Self::Home => "home",
            Self::End => "end",
            Self::PageUp => "pg up",
            Self::PageDown => "pg dn",
            Self::Custom(code) => custom_key_name(code).1,
        }
    }

    /// Find the named variant for a macOS virtual key code, falling back to
    /// [`Key::Custom`] so any key can be stored.
    pub fn from_virtual_key(code: u16) -> Self {
        match code {
            0x24 => Self::Return,
            0x4C => Self::KeypadEnter,
            0x35 => Self::Escape,
            0x30 => Self::Tab,
            0x31 => Self::Space,
            0x32 => Self::Backtick,
            0x33 => Self::Backspace,
            0x75 => Self::ForwardDelete,
            0x7B => Self::ArrowLeft,
            0x7C => Self::ArrowRight,
            0x7D => Self::ArrowDown,
            0x7E => Self::ArrowUp,
            0x73 => Self::Home,
            0x77 => Self::End,
            0x74 => Self::PageUp,
            0x79 => Self::PageDown,
            _ => Self::Custom(code),
        }
    }

    /// Turn a GPUI key name into a macOS virtual key code. Returns the key and
    /// whether Shift is implied by the character (for example `!` or `A`).
    pub fn from_keystroke(key: &str) -> Option<(Self, bool)> {
        let mut chars = key.chars();
        let first = chars.next()?;
        let single = chars.next().is_none();

        if single {
            if let Some((code, shift)) = character_key(first) {
                return Some((Self::from_virtual_key(code), shift));
            }
        }

        let code = match key {
            "space" => 0x31,
            "tab" => 0x30,
            "enter" | "return" => 0x24,
            "backspace" => 0x33,
            "escape" => 0x35,
            "delete" => 0x75,
            "insert" => 0x72,
            "up" => 0x7E,
            "down" => 0x7D,
            "left" => 0x7B,
            "right" => 0x7C,
            "pageup" => 0x74,
            "pagedown" => 0x79,
            "home" => 0x73,
            "end" => 0x77,
            "f1" => 0x7A,
            "f2" => 0x78,
            "f3" => 0x63,
            "f4" => 0x76,
            "f5" => 0x60,
            "f6" => 0x61,
            "f7" => 0x62,
            "f8" => 0x64,
            "f9" => 0x65,
            "f10" => 0x6D,
            "f11" => 0x67,
            "f12" => 0x6F,
            "f13" => 0x69,
            "f14" => 0x6B,
            "f15" => 0x71,
            "f16" => 0x6A,
            "f17" => 0x40,
            "f18" => 0x4F,
            "f19" => 0x50,
            "f20" => 0x5A,
            _ => return None,
        };
        Some((Self::from_virtual_key(code), false))
    }
}

/// US-layout character to macOS virtual key code. Shifted glyphs report both
/// the base key and the Shift modifier.
fn character_key(character: char) -> Option<(u16, bool)> {
    let lower = character.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        let code = match lower {
            'a' => 0x00,
            's' => 0x01,
            'd' => 0x02,
            'f' => 0x03,
            'h' => 0x04,
            'g' => 0x05,
            'z' => 0x06,
            'x' => 0x07,
            'c' => 0x08,
            'v' => 0x09,
            'b' => 0x0B,
            'q' => 0x0C,
            'w' => 0x0D,
            'e' => 0x0E,
            'r' => 0x0F,
            'y' => 0x10,
            't' => 0x11,
            'o' => 0x1F,
            'u' => 0x20,
            'i' => 0x22,
            'p' => 0x23,
            'l' => 0x25,
            'j' => 0x26,
            'k' => 0x28,
            'n' => 0x2D,
            'm' => 0x2E,
            _ => return None,
        };
        return Some((code, character.is_ascii_uppercase()));
    }

    let (code, shift) = match character {
        '1' => (0x12, false),
        '2' => (0x13, false),
        '3' => (0x14, false),
        '4' => (0x15, false),
        '5' => (0x17, false),
        '6' => (0x16, false),
        '7' => (0x1A, false),
        '8' => (0x1C, false),
        '9' => (0x19, false),
        '0' => (0x1D, false),
        '=' => (0x18, false),
        '-' => (0x1B, false),
        ']' => (0x1E, false),
        '[' => (0x21, false),
        '\\' => (0x2A, false),
        ';' => (0x29, false),
        '\'' => (0x27, false),
        ',' => (0x2B, false),
        '/' => (0x2C, false),
        '.' => (0x2F, false),
        '`' => (0x32, false),
        '~' => (0x32, true),
        '!' => (0x12, true),
        '@' => (0x13, true),
        '#' => (0x14, true),
        '$' => (0x15, true),
        '%' => (0x17, true),
        '^' => (0x16, true),
        '&' => (0x1A, true),
        '*' => (0x1C, true),
        '(' => (0x19, true),
        ')' => (0x1D, true),
        '_' => (0x1B, true),
        '+' => (0x18, true),
        '}' => (0x1E, true),
        '{' => (0x21, true),
        '|' => (0x2A, true),
        ':' => (0x29, true),
        '"' => (0x27, true),
        '<' => (0x2B, true),
        '>' => (0x2F, true),
        '?' => (0x2C, true),
        _ => return None,
    };
    Some((code, shift))
}

/// Human name and keycap glyph for a virtual key that has no named variant.
fn custom_key_name(code: u16) -> (&'static str, &'static str) {
    match code {
        0x00 => ("A", "a"),
        0x01 => ("S", "s"),
        0x02 => ("D", "d"),
        0x03 => ("F", "f"),
        0x04 => ("H", "h"),
        0x05 => ("G", "g"),
        0x06 => ("Z", "z"),
        0x07 => ("X", "x"),
        0x08 => ("C", "c"),
        0x09 => ("V", "v"),
        0x0B => ("B", "b"),
        0x0C => ("Q", "q"),
        0x0D => ("W", "w"),
        0x0E => ("E", "e"),
        0x0F => ("R", "r"),
        0x10 => ("Y", "y"),
        0x11 => ("T", "t"),
        0x12 => ("1", "1"),
        0x13 => ("2", "2"),
        0x14 => ("3", "3"),
        0x15 => ("4", "4"),
        0x16 => ("6", "6"),
        0x17 => ("5", "5"),
        0x18 => ("=", "="),
        0x19 => ("9", "9"),
        0x1A => ("7", "7"),
        0x1B => ("-", "-"),
        0x1C => ("8", "8"),
        0x1D => ("0", "0"),
        0x1E => ("]", "]"),
        0x1F => ("O", "o"),
        0x20 => ("U", "u"),
        0x21 => ("[", "["),
        0x22 => ("I", "i"),
        0x23 => ("P", "p"),
        0x25 => ("L", "l"),
        0x26 => ("J", "j"),
        0x27 => ("'", "'"),
        0x28 => ("K", "k"),
        0x29 => (";", ";"),
        0x2A => ("\\", "\\"),
        0x2B => (",", ","),
        0x2C => ("/", "/"),
        0x2D => ("N", "n"),
        0x2E => ("M", "m"),
        0x2F => (".", "."),
        0x32 => ("`", "`"),
        0x40 => ("F17", "f17"),
        0x4F => ("F18", "f18"),
        0x50 => ("F19", "f19"),
        0x5A => ("F20", "f20"),
        0x60 => ("F5", "f5"),
        0x61 => ("F6", "f6"),
        0x62 => ("F7", "f7"),
        0x63 => ("F3", "f3"),
        0x64 => ("F8", "f8"),
        0x65 => ("F9", "f9"),
        0x67 => ("F11", "f11"),
        0x69 => ("F13", "f13"),
        0x6A => ("F16", "f16"),
        0x6B => ("F14", "f14"),
        0x6D => ("F10", "f10"),
        0x6F => ("F12", "f12"),
        0x71 => ("F15", "f15"),
        0x72 => ("Help", "help"),
        0x76 => ("F4", "f4"),
        0x78 => ("F2", "f2"),
        0x7A => ("F1", "f1"),
        0x41 => ("Keypad .", "kp ."),
        0x43 => ("Keypad *", "kp *"),
        0x45 => ("Keypad +", "kp +"),
        0x47 => ("Keypad Clear", "kp clear"),
        0x48 => ("Volume Up", "vol +"),
        0x49 => ("Volume Down", "vol -"),
        0x4A => ("Mute", "mute"),
        0x4B => ("Keypad /", "kp /"),
        0x4E => ("Keypad -", "kp -"),
        0x51 => ("Keypad =", "kp ="),
        0x52 => ("Keypad 0", "kp 0"),
        0x53 => ("Keypad 1", "kp 1"),
        0x54 => ("Keypad 2", "kp 2"),
        0x55 => ("Keypad 3", "kp 3"),
        0x56 => ("Keypad 4", "kp 4"),
        0x57 => ("Keypad 5", "kp 5"),
        0x58 => ("Keypad 6", "kp 6"),
        0x59 => ("Keypad 7", "kp 7"),
        0x5B => ("Keypad 8", "kp 8"),
        0x5C => ("Keypad 9", "kp 9"),
        _ => ("Key", "key"),
    }
}

/// macOS modifier keys carried with a synthetic key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    #[serde(default, skip_serializing_if = "is_false")]
    pub command: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub option: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub control: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Modifiers {
    pub const NONE: Self = Self {
        command: false,
        option: false,
        control: false,
        shift: false,
    };

    /// CGEventFlags raw value.
    pub fn flags(self) -> u64 {
        let mut flags = 0;
        if self.command {
            flags |= 0x0010_0000;
        }
        if self.option {
            flags |= 0x0008_0000;
        }
        if self.control {
            flags |= 0x0004_0000;
        }
        if self.shift {
            flags |= 0x0002_0000;
        }
        flags
    }

    /// Ordered keycap labels: control, option, shift, command.
    pub fn labels(self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.control {
            labels.push("ctrl");
        }
        if self.option {
            labels.push("opt");
        }
        if self.shift {
            labels.push("shift");
        }
        if self.command {
            labels.push("cmd");
        }
        labels
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyAction {
    pub key: Key,
    #[serde(default)]
    pub modifiers: Modifiers,
}

/// Keep pinned windows visible on every workspace by default.
pub fn default_pin_show_on_all_spaces() -> bool {
    true
}

/// Default global shortcut for pinning or unpinning the focused window.
pub fn default_pin_to_top_hotkey() -> KeyAction {
    KeyAction {
        key: Key::Custom(0x23), // P
        modifiers: Modifiers {
            command: true,
            shift: true,
            ..Modifiers::NONE
        },
    }
}

impl KeyAction {
    pub const fn returning() -> Self {
        Self {
            key: Key::Return,
            modifiers: Modifiers::NONE,
        }
    }

    /// The macOS dictation toggle used by the default long press.
    pub const fn dictation() -> Self {
        Self {
            key: Key::Backtick,
            modifiers: Modifiers {
                control: true,
                ..Modifiers::NONE
            },
        }
    }
}

/// Default hold time for a long press. Each mapping can override it.
pub const DEFAULT_LONG_PRESS_DELAY_MS: u32 = 500;
pub const MIN_LONG_PRESS_DELAY_MS: u32 = 50;
pub const MAX_LONG_PRESS_DELAY_MS: u32 = 5000;

/// Scroll multiplier for discrete wheel mice.
pub const DEFAULT_SCROLL_SPEED: f64 = 1.0;
pub const MIN_SCROLL_SPEED: f64 = 0.25;
pub const MAX_SCROLL_SPEED: f64 = 3.0;
pub const MIN_POINTER_SPEED: f64 = 0.0;
pub const MAX_POINTER_SPEED: f64 = 3.0;

fn default_scroll_speed() -> f64 {
    DEFAULT_SCROLL_SPEED
}

fn default_long_press_delay() -> u32 {
    DEFAULT_LONG_PRESS_DELAY_MS
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub trigger: MouseTrigger,
    pub key: KeyAction,
    /// Optional action sent after holding the button for
    /// [`Automation::long_press_delay_ms`]. The short action is skipped when
    /// this fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_press: Option<KeyAction>,
    /// Hold time in milliseconds. Only used when `long_press` is enabled.
    #[serde(default = "default_long_press_delay")]
    pub long_press_delay_ms: u32,
    /// Swallow the original mouse click so only the key press reaches the app.
    #[serde(default = "default_true")]
    pub swallow: bool,
}

fn default_true() -> bool {
    true
}

impl Automation {
    pub fn new(trigger: MouseTrigger, key: KeyAction) -> Self {
        Self {
            id: new_id(),
            name: format!("{} to {}", trigger.short_label(), key.key.label()),
            enabled: false,
            trigger,
            key,
            long_press: None,
            long_press_delay_ms: DEFAULT_LONG_PRESS_DELAY_MS,
            swallow: true,
        }
    }

    /// Sample mapping used by tests. A real install starts empty.
    #[cfg(test)]
    pub fn middle_click_enter() -> Self {
        Self {
            id: "middle-click-return".into(),
            name: "Middle click to Return".into(),
            enabled: true,
            trigger: MouseTrigger::Middle,
            key: KeyAction::returning(),
            long_press: Some(KeyAction::dictation()),
            long_press_delay_ms: DEFAULT_LONG_PRESS_DELAY_MS,
            swallow: true,
        }
    }

    pub fn engine_mapping(&self) -> EngineMapping {
        EngineMapping {
            id: self.id.clone(),
            button: self.trigger.button(),
            key_code: self.key.key.virtual_key(),
            flags: self.key.modifiers.flags(),
            long_press: self.long_press.map(|action| EngineLongPress {
                key_code: action.key.virtual_key(),
                flags: action.modifiers.flags(),
                threshold_ms: self
                    .long_press_delay_ms
                    .clamp(MIN_LONG_PRESS_DELAY_MS, MAX_LONG_PRESS_DELAY_MS),
            }),
            swallow: self.swallow,
        }
    }
}

/// Existing installs get the dictation long press on the seeded middle
/// mapping once. Later removals are not re-added because the file is saved as
/// version 2.
fn migrate_v1_to_v2(automations: &mut [Automation]) {
    if let Some(automation) = automations
        .iter_mut()
        .find(|automation| automation.id == "middle-click-return")
    {
        if automation.long_press.is_none() {
            automation.long_press = Some(KeyAction::dictation());
        }
    }
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("map-{nanos:x}")
}

const STORE_VERSION: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    automations: Vec<Automation>,
    /// Added with the Speaker section. Older files default to off.
    #[serde(default)]
    speaker_keep_alive: bool,
    /// Output device chosen by the user. Never seeded: a fresh install has no
    /// speaker until one is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaker_device: Option<String>,
    /// Scroll multiplier for external wheel mice. Trackpads are untouched.
    #[serde(default = "default_scroll_speed")]
    scroll_speed: f64,
    /// Optional pointer-speed override for the external mouse (0.0–3.0). None
    /// means the app leaves macOS' current mouse speed alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pointer_speed: Option<f64>,
    /// Show the main Automations icon in the menu bar. Older files default to
    /// on so the app keeps its existing menu bar presence.
    #[serde(default = "default_true")]
    menu_bar_icon: bool,
    /// Open only in the menu bar when launched at login instead of showing the
    /// main window. Older files and fresh installs default to on.
    #[serde(default = "default_true")]
    launch_in_menu_bar: bool,
    /// Show the Orca agent status item in the menu bar.
    #[serde(default)]
    orca_menu_bar: bool,
    /// Keep the Orca item hidden until an agent starts working or needs help.
    #[serde(default)]
    orca_menu_bar_activity_only: bool,
    /// Enable global fast-dpdfnet noise suppression virtual microphone.
    #[serde(default)]
    mic_enabled: bool,
    /// Only open the physical microphone while an app is actively reading audio (zero idle mic indicator).
    #[serde(default = "default_true")]
    mic_on_demand: bool,
    /// Optional UID of the pinned physical input microphone (None / empty = follow active physical default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mic_preferred_device: Option<String>,
    /// Saved macOS default physical microphone UID to restore on disable/quit crash recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mic_saved_default_uid: Option<String>,
    /// Whether Automations currently owns macOS default input device routing.
    #[serde(default)]
    mic_default_overridden: bool,
    /// Global shortcut that pins or unpins the focused window.
    #[serde(default = "default_pin_to_top_hotkey")]
    pin_to_top_hotkey: KeyAction,
    /// Keep pinned windows visible on every workspace.
    #[serde(default = "default_pin_show_on_all_spaces")]
    pin_show_on_all_spaces: bool,
    /// Legacy toggle kept for one-time migration.
    #[serde(default, skip_serializing)]
    hex_clean_mic: Option<bool>,
}

pub struct Store {
    pub automations: Vec<Automation>,
    pub speaker_keep_alive: bool,
    pub speaker_device: Option<String>,
    pub scroll_speed: f64,
    pub pointer_speed: Option<f64>,
    pub menu_bar_icon: bool,
    pub launch_in_menu_bar: bool,
    pub orca_menu_bar: bool,
    pub orca_menu_bar_activity_only: bool,
    pub mic_enabled: bool,
    pub mic_on_demand: bool,
    pub mic_preferred_device: Option<String>,
    pub mic_saved_default_uid: Option<String>,
    pub mic_default_overridden: bool,
    pub pin_to_top_hotkey: KeyAction,
    pub pin_show_on_all_spaces: bool,
    path: PathBuf,
    pub save_error: Option<String>,
}

impl Store {
    pub fn load() -> Self {
        let path = store_path();
        // Development keeps its own data and never migrates the release store.
        let legacy = if cfg!(debug_assertions) {
            None
        } else {
            Some(legacy_store_path()).filter(|legacy| legacy.exists())
        };
        Self::load_from(path, legacy)
    }

    fn load_from(path: PathBuf, legacy: Option<PathBuf>) -> Self {
        let mut store = Self {
            automations: Vec::new(),
            speaker_keep_alive: false,
            speaker_device: None,
            scroll_speed: DEFAULT_SCROLL_SPEED,
            pointer_speed: None,
            menu_bar_icon: true,
            launch_in_menu_bar: true,
            orca_menu_bar: false,
            orca_menu_bar_activity_only: false,
            mic_enabled: false,
            mic_on_demand: true,
            mic_preferred_device: None,
            mic_saved_default_uid: None,
            mic_default_overridden: false,
            pin_to_top_hotkey: default_pin_to_top_hotkey(),
            pin_show_on_all_spaces: default_pin_show_on_all_spaces(),
            path,
            save_error: None,
        };

        // Apps renamed after the first release keep their mappings: read the
        // old support folder once, then persist into the new one.
        let source = if store.path.exists() {
            Some(store.path.clone())
        } else {
            legacy
        };

        match source {
            Some(source) => match fs::read_to_string(&source) {
                Ok(text) => match serde_json::from_str::<StoreFile>(&text) {
                    Ok(file) => {
                        let version = file.version;
                        store.automations = file.automations;
                        store.speaker_keep_alive = file.speaker_keep_alive;
                        store.speaker_device = file.speaker_device;
                        store.scroll_speed =
                            file.scroll_speed.clamp(MIN_SCROLL_SPEED, MAX_SCROLL_SPEED);
                        store.pointer_speed = file
                            .pointer_speed
                            .map(|speed| speed.clamp(MIN_POINTER_SPEED, MAX_POINTER_SPEED));
                        store.menu_bar_icon = file.menu_bar_icon;
                        store.launch_in_menu_bar = file.launch_in_menu_bar;
                        store.orca_menu_bar = file.orca_menu_bar;
                        store.orca_menu_bar_activity_only = file.orca_menu_bar_activity_only;
                        let migrated_hex = file.hex_clean_mic.is_some();
                        store.mic_enabled = file.mic_enabled || file.hex_clean_mic.unwrap_or(false);
                        store.mic_on_demand = file.mic_on_demand;
                        store.mic_preferred_device = file.mic_preferred_device;
                        store.mic_saved_default_uid = file.mic_saved_default_uid;
                        store.mic_default_overridden = file.mic_default_overridden;
                        store.pin_to_top_hotkey = file.pin_to_top_hotkey;
                        store.pin_show_on_all_spaces = file.pin_show_on_all_spaces;
                        if version < STORE_VERSION {
                            migrate_v1_to_v2(&mut store.automations);
                        }
                        if version < STORE_VERSION || migrated_hex || source != store.path {
                            store.save();
                        }
                    }
                    Err(error) => {
                        eprintln!("could not read automations: {error}");
                        store.preserve_unreadable_file(&source);
                        store.save();
                    }
                },
                Err(error) => {
                    eprintln!("could not open automations: {error}");
                    store.save();
                }
            },
            None => {
                // A fresh install starts empty: mappings and the speaker are
                // chosen by the user, never baked into the app.
                store.save();
            }
        }

        // Keep-alive needs a target. Older stores had a hardcoded Stone 352
        // and no device field; pause them until the user picks a speaker.
        if store.speaker_device.is_none() && store.speaker_keep_alive {
            store.speaker_keep_alive = false;
            store.save();
        }

        store
    }

    fn preserve_unreadable_file(&mut self, source: &std::path::Path) {
        let backup = source.with_extension("json.bak");
        let _ = fs::rename(source, backup);
    }

    pub fn save(&mut self) {
        let file = StoreFile {
            version: STORE_VERSION,
            automations: self.automations.clone(),
            speaker_keep_alive: self.speaker_keep_alive,
            speaker_device: self.speaker_device.clone(),
            scroll_speed: self.scroll_speed,
            pointer_speed: self.pointer_speed,
            menu_bar_icon: self.menu_bar_icon,
            launch_in_menu_bar: self.launch_in_menu_bar,
            orca_menu_bar: self.orca_menu_bar,
            orca_menu_bar_activity_only: self.orca_menu_bar_activity_only,
            mic_enabled: self.mic_enabled,
            mic_on_demand: self.mic_on_demand,
            mic_preferred_device: self.mic_preferred_device.clone(),
            mic_saved_default_uid: self.mic_saved_default_uid.clone(),
            mic_default_overridden: self.mic_default_overridden,
            pin_to_top_hotkey: self.pin_to_top_hotkey,
            pin_show_on_all_spaces: self.pin_show_on_all_spaces,
            hex_clean_mic: None,
        };
        let json = match serde_json::to_string_pretty(&file) {
            Ok(json) => json,
            Err(error) => {
                self.save_error = Some(error.to_string());
                return;
            }
        };

        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            let temporary = self.path.with_extension("json.tmp");
            fs::write(&temporary, json)?;
            fs::rename(&temporary, &self.path)?;
            Ok(())
        })();

        match result {
            Ok(()) => self.save_error = None,
            Err(error) => {
                self.save_error = Some(error.to_string());
                eprintln!("could not save automations: {error}");
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<&Automation> {
        self.automations.iter().find(|item| item.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Automation> {
        self.automations.iter_mut().find(|item| item.id == id)
    }

    pub fn remove(&mut self, id: &str) {
        self.automations.retain(|item| item.id != id);
        self.save();
    }

    pub fn add(&mut self, automation: Automation) {
        self.automations.push(automation);
        self.save();
    }

    pub fn enabled(&self) -> impl Iterator<Item = &Automation> {
        self.automations.iter().filter(|item| item.enabled)
    }

    pub fn enabled_count(&self) -> usize {
        self.enabled().count()
    }

    /// The first trigger not used by another mapping. New mappings start with
    /// an unused button so the editor never silently fights an existing one.
    pub fn first_unused_trigger(&self) -> MouseTrigger {
        let used: HashSet<MouseTrigger> = self
            .automations
            .iter()
            .map(|automation| automation.trigger)
            .collect();
        MouseTrigger::ALL
            .into_iter()
            .find(|trigger| !used.contains(trigger))
            .unwrap_or(MouseTrigger::Button8)
    }

    pub fn trigger_used_by_other(&self, trigger: MouseTrigger, id: &str) -> bool {
        self.automations
            .iter()
            .any(|automation| automation.trigger == trigger && automation.id != id)
    }

    pub fn all_triggers_used(&self) -> bool {
        MouseTrigger::ALL
            .iter()
            .all(|trigger| self.automations.iter().any(|a| a.trigger == *trigger))
    }
}

pub(crate) fn app_support_dir() -> PathBuf {
    support_dir(crate::branding::APP_SUPPORT_NAME)
}

fn store_path() -> PathBuf {
    app_support_dir().join("automations.json")
}

fn legacy_store_path() -> PathBuf {
    support_dir("AI Automations").join("automations.json")
}

fn support_dir(app_name: &str) -> PathBuf {
    match std::env::var_os("HOME") {
        Some(home) => PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join(app_name),
        None => PathBuf::from(format!(".{}", app_name.to_lowercase().replace(' ', "-"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_click_seed_maps_button_two_to_return() {
        let automation = Automation::middle_click_enter();
        assert_eq!(automation.trigger.button(), 2);
        assert_eq!(automation.engine_mapping().key_code, 0x24);
        assert!(automation.enabled);
        assert_eq!(automation.long_press, Some(KeyAction::dictation()));
    }

    #[test]
    fn dictation_long_press_is_control_backtick() {
        let action = KeyAction::dictation();
        assert_eq!(action.key, Key::Backtick);
        assert!(action.modifiers.control);
        assert_eq!(action.key.virtual_key(), 0x32);
        assert_eq!(action.key.glyph(), "backtick");
    }

    #[test]
    fn engine_config_carries_the_long_press_delay() {
        let mut automation = Automation::middle_click_enter();
        let seeded = automation
            .engine_mapping()
            .long_press
            .expect("seeded long press");
        assert_eq!(seeded.key_code, 0x32);
        assert_eq!(seeded.flags, 0x0004_0000);
        assert_eq!(seeded.threshold_ms, DEFAULT_LONG_PRESS_DELAY_MS);

        automation.long_press_delay_ms = 820;
        assert_eq!(
            automation.engine_mapping().long_press.unwrap().threshold_ms,
            820
        );

        automation.long_press_delay_ms = 10;
        assert_eq!(
            automation.engine_mapping().long_press.unwrap().threshold_ms,
            MIN_LONG_PRESS_DELAY_MS
        );
    }

    #[test]
    fn engine_config_carries_a_captured_key_code() {
        let automation = Automation {
            id: "custom".into(),
            name: "Custom".into(),
            enabled: true,
            trigger: MouseTrigger::Back,
            key: KeyAction {
                key: Key::Custom(0x00),
                modifiers: Modifiers {
                    command: true,
                    ..Modifiers::NONE
                },
            },
            long_press: None,
            long_press_delay_ms: DEFAULT_LONG_PRESS_DELAY_MS,
            swallow: true,
        };
        let mapping = automation.engine_mapping();
        assert_eq!(mapping.key_code, 0x00);
        assert_eq!(mapping.flags, 0x0010_0000);
    }

    #[test]
    fn long_press_delay_defaults_for_older_files() {
        let raw = r#"{
            "id": "x",
            "name": "Older",
            "trigger": "middle",
            "key": {"key": "return"},
            "long_press": {"key": "backtick", "modifiers": {"control": true}}
        }"#;
        let automation: Automation = serde_json::from_str(raw).unwrap();
        assert_eq!(automation.long_press_delay_ms, DEFAULT_LONG_PRESS_DELAY_MS);
    }

    #[test]
    fn v1_migration_adds_the_dictation_long_press_once() {
        let mut automations = vec![Automation {
            id: "middle-click-return".into(),
            name: "Middle click to Return".into(),
            enabled: true,
            trigger: MouseTrigger::Middle,
            key: KeyAction::returning(),
            long_press: None,
            long_press_delay_ms: DEFAULT_LONG_PRESS_DELAY_MS,
            swallow: true,
        }];
        migrate_v1_to_v2(&mut automations);
        assert_eq!(automations[0].long_press, Some(KeyAction::dictation()));

        let custom = KeyAction {
            key: Key::Escape,
            modifiers: Modifiers::NONE,
        };
        automations[0].long_press = Some(custom);
        migrate_v1_to_v2(&mut automations);
        assert_eq!(automations[0].long_press, Some(custom));
    }

    #[test]
    fn modifier_flags_match_cgevent_masks() {
        let modifiers = Modifiers {
            command: true,
            option: true,
            control: true,
            shift: true,
        };
        assert_eq!(
            modifiers.flags(),
            0x0010_0000 | 0x0008_0000 | 0x0004_0000 | 0x0002_0000
        );
        assert_eq!(modifiers.labels(), ["ctrl", "opt", "shift", "cmd"]);
    }

    #[test]
    fn key_action_round_trips_through_json() {
        let action = KeyAction {
            key: Key::Tab,
            modifiers: Modifiers {
                command: true,
                ..Modifiers::NONE
            },
        };
        let json = serde_json::to_string(&action).unwrap();
        let decoded: KeyAction = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, action);
    }

    #[test]
    fn first_unused_trigger_skips_existing_mappings() {
        let mut store = Store {
            automations: vec![Automation::middle_click_enter()],
            speaker_keep_alive: false,
            speaker_device: None,
            scroll_speed: DEFAULT_SCROLL_SPEED,
            pointer_speed: None,
            menu_bar_icon: true,
            launch_in_menu_bar: true,
            orca_menu_bar: false,
            orca_menu_bar_activity_only: false,
            mic_enabled: false,
            mic_on_demand: true,
            mic_preferred_device: None,
            mic_saved_default_uid: None,
            mic_default_overridden: false,
            pin_to_top_hotkey: default_pin_to_top_hotkey(),
            pin_show_on_all_spaces: default_pin_show_on_all_spaces(),
            path: PathBuf::new(),
            save_error: None,
        };
        assert_eq!(store.first_unused_trigger(), MouseTrigger::Back);
        store
            .automations
            .push(Automation::new(MouseTrigger::Back, KeyAction::returning()));
        assert_eq!(store.first_unused_trigger(), MouseTrigger::Forward);
    }

    #[test]
    fn speaker_setting_round_trips_through_the_store_file() {
        let dir =
            std::env::temp_dir().join(format!("automations-store-test-{}", std::process::id()));
        let path = dir.join("automations.json");
        let _ = fs::remove_dir_all(&dir);

        let mut store = Store {
            automations: vec![Automation::middle_click_enter()],
            speaker_keep_alive: true,
            speaker_device: Some("Desk Speaker".into()),
            scroll_speed: 1.5,
            pointer_speed: Some(2.0),
            menu_bar_icon: false,
            launch_in_menu_bar: false,
            orca_menu_bar: true,
            orca_menu_bar_activity_only: true,
            mic_enabled: true,
            mic_on_demand: false,
            mic_preferred_device: Some("usb-mic-uid".into()),
            mic_saved_default_uid: Some("BuiltInMicrophoneDevice".into()),
            mic_default_overridden: true,
            pin_to_top_hotkey: default_pin_to_top_hotkey(),
            pin_show_on_all_spaces: default_pin_show_on_all_spaces(),
            path: path.clone(),
            save_error: None,
        };
        store.save();
        assert!(store.save_error.is_none());

        let text = fs::read_to_string(&path).unwrap();
        let file: StoreFile = serde_json::from_str(&text).unwrap();
        assert!(file.speaker_keep_alive);
        assert_eq!(file.speaker_device.as_deref(), Some("Desk Speaker"));
        assert_eq!(file.scroll_speed, 1.5);
        assert_eq!(file.pointer_speed, Some(2.0));
        assert!(!file.menu_bar_icon);
        assert!(!file.launch_in_menu_bar);
        assert!(file.orca_menu_bar);
        assert!(file.orca_menu_bar_activity_only);
        assert!(file.mic_enabled);
        assert!(!file.mic_on_demand);
        assert_eq!(file.mic_preferred_device.as_deref(), Some("usb-mic-uid"));
        assert_eq!(
            file.mic_saved_default_uid.as_deref(),
            Some("BuiltInMicrophoneDevice")
        );
        assert!(file.mic_default_overridden);
        assert_eq!(file.automations.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_store_files_default_speaker_keep_alive_off() {
        let file: StoreFile = serde_json::from_str(r#"{"version":1,"automations":[]}"#).unwrap();
        assert!(!file.speaker_keep_alive);
        assert!(file.speaker_device.is_none());
        assert_eq!(file.scroll_speed, DEFAULT_SCROLL_SPEED);
        assert!(file.pointer_speed.is_none());
        assert!(file.menu_bar_icon);
        assert!(file.launch_in_menu_bar);
        assert!(!file.orca_menu_bar);
        assert!(!file.orca_menu_bar_activity_only);
        assert!(!file.mic_enabled);
        assert!(file.mic_on_demand);
        assert!(file.mic_preferred_device.is_none());
        assert!(file.mic_saved_default_uid.is_none());
        assert!(!file.mic_default_overridden);
        assert!(file.hex_clean_mic.is_none());
        assert_eq!(file.pin_to_top_hotkey.key.virtual_key(), 0x23);
        assert!(file.pin_to_top_hotkey.modifiers.command);
        assert!(file.pin_to_top_hotkey.modifiers.shift);
        assert!(file.pin_show_on_all_spaces);
    }

    #[test]
    fn pin_to_top_hotkey_defaults_to_command_shift_p() {
        let action = default_pin_to_top_hotkey();
        assert_eq!(action.key.virtual_key(), 0x23);
        assert!(action.modifiers.command);
        assert!(action.modifiers.shift);
        assert!(!action.modifiers.option);
        assert!(!action.modifiers.control);
    }

    #[test]
    fn pin_show_on_all_spaces_defaults_on() {
        assert!(default_pin_show_on_all_spaces());
    }

    #[test]
    fn fresh_install_starts_empty_and_waits_for_the_user() {
        let dir =
            std::env::temp_dir().join(format!("automations-fresh-test-{}", std::process::id()));
        let path = dir.join("automations.json");
        let _ = fs::remove_dir_all(&dir);

        let store = Store::load_from(path.clone(), None);
        assert!(store.automations.is_empty());
        assert!(store.speaker_device.is_none());
        assert!(!store.speaker_keep_alive);
        assert!(store.menu_bar_icon);
        assert!(store.launch_in_menu_bar);
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pointer_and_scroll_speeds_load_and_clamp() {
        let dir =
            std::env::temp_dir().join(format!("automations-speed-test-{}", std::process::id()));
        let path = dir.join("automations.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            r#"{"version":2,"automations":[],"speaker_keep_alive":false,"scroll_speed":9.0,"pointer_speed":9.0}"#,
        )
        .unwrap();

        let store = Store::load_from(path, None);
        assert_eq!(store.scroll_speed, MAX_SCROLL_SPEED);
        assert_eq!(store.pointer_speed, Some(MAX_POINTER_SPEED));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_keys_round_trip_and_keep_their_code() {
        let action = KeyAction {
            key: Key::Custom(0x00),
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::NONE
            },
        };
        let json = serde_json::to_string(&action).unwrap();
        assert!(json.contains(r#""custom":0"#));
        let decoded: KeyAction = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, action);
        assert_eq!(decoded.key.virtual_key(), 0x00);
        assert_eq!(decoded.key.label(), "A");
        assert_eq!(decoded.key.glyph(), "a");
    }

    #[test]
    fn keystrokes_map_to_codes_and_implied_shift() {
        assert_eq!(Key::from_keystroke("a"), Some((Key::Custom(0x00), false)));
        assert_eq!(Key::from_keystroke("A"), Some((Key::Custom(0x00), true)));
        assert_eq!(Key::from_keystroke("!"), Some((Key::Custom(0x12), true)));
        assert_eq!(Key::from_keystroke(";"), Some((Key::Custom(0x29), false)));
        assert_eq!(Key::from_keystroke("enter"), Some((Key::Return, false)));
        assert_eq!(Key::from_keystroke("escape"), Some((Key::Escape, false)));
        assert_eq!(Key::from_keystroke("f19"), Some((Key::Custom(0x50), false)));
        assert_eq!(Key::from_keystroke("unknown-key"), None);
    }

    #[test]
    fn all_triggers_used_reports_a_full_house() {
        let mut store = Store {
            automations: Vec::new(),
            speaker_keep_alive: false,
            speaker_device: None,
            scroll_speed: DEFAULT_SCROLL_SPEED,
            pointer_speed: None,
            menu_bar_icon: true,
            launch_in_menu_bar: true,
            orca_menu_bar: false,
            orca_menu_bar_activity_only: false,
            mic_enabled: false,
            mic_on_demand: true,
            mic_preferred_device: None,
            mic_saved_default_uid: None,
            mic_default_overridden: false,
            pin_to_top_hotkey: default_pin_to_top_hotkey(),
            pin_show_on_all_spaces: default_pin_show_on_all_spaces(),
            path: PathBuf::new(),
            save_error: None,
        };
        for trigger in MouseTrigger::ALL {
            assert!(!store.all_triggers_used());
            store
                .automations
                .push(Automation::new(trigger, KeyAction::returning()));
        }
        assert!(store.all_triggers_used());
    }
}
