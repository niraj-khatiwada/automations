//! Build-channel identity.
//!
//! Development and production are installed as separate apps: different
//! bundle identifiers, display names, data folders and TCC records. That keeps
//! a debug build from overwriting the release permissions or mappings.
//!
//! `make app` builds the release channel; `make app.debug` and `cargo run`
//! build the development channel. The bundle script sets the matching
//! `CFBundleIdentifier`; this module only covers what the Rust process can see.

pub const APP_NAME: &str = if cfg!(debug_assertions) {
    "Automations Dev"
} else {
    "Automations"
};

/// Folder under `~/Library/Application Support`.
pub const APP_SUPPORT_NAME: &str = APP_NAME;
