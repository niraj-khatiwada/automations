//! Speaker keep-alive.
//!
//! Many Bluetooth speakers power off after a few minutes without playback.
//! Every three minutes this controller checks that the user's chosen speaker is
//! still the default output and that every audio output is idle, then plays a
//! 0.6 second near-silent clip. Anything else is skipped without touching the
//! audio session. The app owns the timer; there is no launch agent.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::bridge::{self, AudioStatus};

/// Fixed cadence required by the speaker's five minute idle timeout.
pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(180);
pub const KEEP_ALIVE_INTERVAL_MINUTES: u64 = 3;
/// Retry cadence when an attempt skips (e.g. another stream just paused or speaker reconnected)
/// so we never stretch silence past a 5 minute hardware shutoff.
const RETRY_WHEN_SKIPPED: Duration = Duration::from_secs(30);
const SLEEP_GAP_THRESHOLD: Duration = Duration::from_secs(15);

const KEEP_ALIVE_FILE: &str = "keep-alive.wav";
const SPEAKER_LOG_FILE: &str = "speaker.log";
const SPEAKER_LOG_MAX_BYTES: u64 = 256 * 1024;
const PROBE_INTERVAL: Duration = Duration::from_secs(5);
const PLAYER_TIMEOUT: Duration = Duration::from_secs(10);
/// Bluetooth battery reports are read through system_profiler, which is
/// comparatively expensive; five minutes is plenty for a slowly draining
/// speaker.
const BATTERY_REFRESH: Duration = Duration::from_secs(300);

const SAMPLE_RATE: u32 = 44_100;
const DURATION_MS: u32 = 600;
const FREQUENCY_HZ: f32 = 440.0;
/// Peak sample value 10 of 32767 is about -70.3 dBFS: near-silent, but not
/// digital zero, which some speakers treat as "nothing played".
const AMPLITUDE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Play,
    Skip(&'static str),
}

enum AttemptResult {
    Played(Instant),
    Skipped(&'static str),
}

pub struct SpeakerController {
    enabled: bool,
    target: Option<String>,
    next_due: Option<Instant>,
    last_keep_alive: Option<Instant>,
    last_skip: Option<String>,
    playing: bool,
    result_tx: Sender<AttemptResult>,
    result_rx: Receiver<AttemptResult>,
    battery_tx: Sender<Option<u8>>,
    battery_rx: Receiver<Option<u8>>,
    battery: Option<u8>,
    battery_checked: Option<Instant>,
    battery_in_flight: bool,
    current: Option<AudioStatus>,
    last_probe: Option<Instant>,
    last_tick: Instant,
}

impl SpeakerController {
    pub fn new(enabled: bool, target: Option<String>) -> Self {
        let (result_tx, result_rx) = mpsc::channel();
        let (battery_tx, battery_rx) = mpsc::channel();
        let enabled = enabled && target.is_some();
        let now = Instant::now();
        let mut controller = Self {
            enabled,
            target,
            next_due: None,
            last_keep_alive: None,
            last_skip: None,
            playing: false,
            result_tx,
            result_rx,
            battery_tx,
            battery_rx,
            battery: None,
            battery_checked: None,
            battery_in_flight: false,
            current: None,
            last_probe: None,
            last_tick: now,
        };
        if enabled {
            controller.arm(Instant::now());
        }
        controller
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn current(&self) -> Option<&AudioStatus> {
        self.current.as_ref()
    }

    /// Last percentage reported by macOS, if the speaker exposes one.
    pub fn battery(&self) -> Option<u8> {
        self.battery
    }

    /// Whether a battery probe has completed for the current connection.
    pub fn battery_checked(&self) -> bool {
        self.battery_checked.is_some()
    }

    pub fn battery_checking(&self) -> bool {
        self.battery_in_flight
    }

    /// Change the output device being kept awake. Battery state is discarded so
    /// the next probe belongs to the new device.
    pub fn set_target(&mut self, target: Option<String>) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.battery = None;
        self.battery_checked = None;
        self.battery_in_flight = false;
        self.last_skip = None;
        self.last_probe = None;
        if self.target.is_none() {
            self.enabled = false;
            self.next_due = None;
        } else if self.enabled {
            self.arm(Instant::now());
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        let enabled = enabled && self.target.is_some();
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if enabled {
            self.last_skip = None;
            self.last_probe = None;
            self.arm(Instant::now());
        } else {
            self.next_due = None;
        }
    }

    fn arm(&mut self, now: Instant) {
        self.next_due = Some(next_attempt_at(now));
    }

    /// Called by the app's one second tick. Returns true when a repaint is
    /// useful (countdown on the Speaker page, a finished attempt, or a
    /// current-device probe).
    pub fn tick(&mut self, now: Instant, observe: bool) -> bool {
        let target = self.target.clone();
        let mut changed = false;

        let tick_gap = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        if tick_gap >= SLEEP_GAP_THRESHOLD && self.enabled && target.is_some() && !self.playing {
            let wake_due = now + RETRY_WHEN_SKIPPED;
            if self.next_due.is_some_and(|due| due > wake_due) {
                self.next_due = Some(wake_due);
                changed = true;
            }
        }

        while let Ok(result) = self.result_rx.try_recv() {
            self.playing = false;
            match result {
                AttemptResult::Played(at) => {
                    self.last_keep_alive = Some(at);
                    self.last_skip = None;
                }
                AttemptResult::Skipped(reason) => {
                    self.last_skip = Some(reason.to_string());
                    if self.enabled && target.is_some() {
                        let retry_at = now + RETRY_WHEN_SKIPPED;
                        if self.next_due.is_none_or(|due| due > retry_at) {
                            self.next_due = Some(retry_at);
                        }
                    }
                }
            }
            changed = true;
        }

        while let Ok(result) = self.battery_rx.try_recv() {
            self.battery_in_flight = false;
            if self
                .current
                .as_ref()
                .is_some_and(|status| speaker_present(status, target.as_deref()))
            {
                self.battery = result;
                self.battery_checked = Some(now);
            } else {
                // The speaker disappeared while the probe was running.
                self.battery = None;
                self.battery_checked = None;
            }
            changed = true;
        }

        if observe
            && self
                .last_probe
                .is_none_or(|last| now.duration_since(last) >= PROBE_INTERVAL)
        {
            self.current = Some(bridge::audio_status());
            self.last_probe = Some(now);
            changed = true;
        }

        if observe {
            let present = self
                .current
                .as_ref()
                .is_some_and(|status| speaker_present(status, target.as_deref()));
            if present {
                let stale = self
                    .battery_checked
                    .is_none_or(|last| now.duration_since(last) >= BATTERY_REFRESH);
                if stale && !self.battery_in_flight {
                    self.battery_in_flight = true;
                    let sender = self.battery_tx.clone();
                    let battery_target = target.clone();
                    let spawned = std::thread::Builder::new()
                        .name("speaker-battery".into())
                        .spawn(move || {
                            let _ = sender.send(read_bluetooth_battery(battery_target.as_deref()));
                        });
                    if spawned.is_err() {
                        self.battery_in_flight = false;
                        self.battery_checked = Some(now);
                    }
                    changed = true;
                }
            } else if self.battery.is_some()
                || self.battery_checked.is_some()
                || self.battery_in_flight
            {
                self.battery = None;
                self.battery_checked = None;
                self.battery_in_flight = false;
                changed = true;
            }
        }

        if self.enabled && target.is_some() {
            if !self.playing && self.next_due.is_some_and(|due| now >= due) {
                // Schedule the next check from the attempt, so skipped ticks
                // keep the same three minute cadence.
                self.next_due = Some(next_attempt_at(now));
                self.playing = true;
                let sender = self.result_tx.clone();
                let keep_alive_target = target.clone();
                let spawned = std::thread::Builder::new()
                    .name("speaker-keep-alive".into())
                    .spawn(move || {
                        let _ = sender.send(attempt_keep_alive(keep_alive_target.as_deref()));
                    });
                if spawned.is_err() {
                    self.playing = false;
                    self.last_skip = Some("playback failed".into());
                }
                changed = true;
            }

            if observe {
                // Drive the live countdown.
                changed = true;
            }
        }

        changed
    }

    pub fn last_keep_alive_text(&self, now: Instant) -> String {
        match self.last_keep_alive {
            None => "Never".to_string(),
            Some(at) => relative_ago(now.saturating_duration_since(at)),
        }
    }

    pub fn next_keep_alive_text(&self, now: Instant) -> String {
        if !self.enabled {
            return "Paused".to_string();
        }
        if self.playing {
            return "Playing now…".to_string();
        }
        match self.next_due {
            Some(due) if now >= due => "Checking…".to_string(),
            Some(due) => format_countdown(due.saturating_duration_since(now)),
            None => "Paused".to_string(),
        }
    }

    pub fn last_skip_text(&self) -> &str {
        self.last_skip.as_deref().unwrap_or("None")
    }
}

/// The next check is always one interval after the attempt, whether it played
/// or skipped.
pub fn next_attempt_at(from: Instant) -> Instant {
    from + KEEP_ALIVE_INTERVAL
}

/// Device names are matched without case or extra whitespace. A vendor prefix
/// such as "boAt" is tolerated because CoreAudio and Bluetooth do not always
/// report the same string.
pub fn names_match(left: &str, right: &str) -> bool {
    fn normalize(name: &str) -> String {
        name.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
    let left = normalize(left);
    let right = normalize(right);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    left == right || left.contains(&right) || right.contains(&left)
}

/// Whether the chosen speaker is present as any output, even when it is not the
/// current default. Battery reporting does not depend on being default.
pub fn speaker_present(status: &AudioStatus, target: Option<&str>) -> bool {
    let Some(target) = target else {
        return false;
    };
    (status.default_output_alive && names_match(&status.default_output_name, target))
        || status
            .outputs
            .iter()
            .any(|output| output.alive && names_match(&output.name, target))
}

/// Whether the chosen speaker is the current default output.
pub fn speaker_is_default(status: &AudioStatus, target: &str) -> bool {
    status.default_output_alive && names_match(&status.default_output_name, target)
}

/// Whether the chosen speaker is currently playing audio. Ignores unrelated
/// output devices (e.g. built-in speakers held open in the background) when
/// CoreAudio reports per-device running flags.
pub fn speaker_running(status: &AudioStatus, target: &str) -> bool {
    if let Some(default_id) = status.default_output_id {
        if let Some(device) = status
            .outputs
            .iter()
            .find(|output| output.id == default_id)
        {
            return device.running;
        }
    }
    if let Some(device) = status
        .outputs
        .iter()
        .find(|output| output.alive && names_match(&output.name, target))
    {
        return device.running;
    }
    status.any_output_running
}

/// Plays the `-70.3 dBFS` keep-alive clip whenever the chosen speaker is alive
/// and macOS's default output. We intentionally do not skip on
/// `IsRunningSomewhere = 1` because apps such as iPhone Mirroring or paused
/// media tabs keep the CoreAudio stream open with digital `0.0` silence, which
/// still lets Bluetooth speakers power off while CoreAudio mixes `-70.3 dBFS`
/// seamlessly without disturbing active playback.
pub fn decide(status: &AudioStatus, target: Option<&str>) -> Decision {
    let Some(target) = target else {
        return Decision::Skip("no speaker selected");
    };
    if !speaker_is_default(status, target) {
        return if speaker_present(status, Some(target)) {
            Decision::Skip("speaker is not the default output")
        } else {
            Decision::Skip("speaker not connected")
        };
    }
    Decision::Play
}

fn read_bluetooth_battery(target: Option<&str>) -> Option<u8> {
    let target = target?;
    let output = Command::new("/usr/sbin/system_profiler")
        .args(["SPBluetoothDataType", "-json"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_bluetooth_battery(&String::from_utf8_lossy(&output.stdout), target)
}

/// The system Bluetooth report puts a device's fields under its name, for
/// example: {"device_connected":[{"Stone 352":{"device_batteryLevel":"80%"}}]}.
/// Speakers only expose this when their firmware supports it.
pub fn parse_bluetooth_battery(json: &str, target: &str) -> Option<u8> {
    let value: Value = serde_json::from_str(json).ok()?;
    find_device_battery(&value, target)
}

fn find_device_battery(value: &Value, target: &str) -> Option<u8> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if names_match(key, target) {
                    if let Some(percent) = battery_from_device(child) {
                        return Some(percent);
                    }
                }
                if let Some(percent) = find_device_battery(child, target) {
                    return Some(percent);
                }
            }
            None
        }
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_device_battery(child, target)),
        _ => None,
    }
}

fn battery_from_device(value: &Value) -> Option<u8> {
    let map = value.as_object()?;
    let mut fallback = None;
    for (key, value) in map {
        let key = key.to_lowercase();
        if !key.contains("battery") {
            continue;
        }
        let Some(percent) = parse_percent(value) else {
            continue;
        };
        // Prefer the device's main level over case/left/right components.
        if key.contains("level")
            && !key.contains("case")
            && !key.contains("left")
            && !key.contains("right")
        {
            return Some(percent);
        }
        fallback.get_or_insert(percent);
    }
    fallback
}

fn parse_percent(value: &Value) -> Option<u8> {
    let raw = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let digits: String = raw
        .chars()
        .filter(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    let percent = digits.parse::<u32>().ok()?;
    (percent <= 100).then_some(percent as u8)
}

fn attempt_keep_alive(target: Option<&str>) -> AttemptResult {
    let status = bridge::audio_status();
    let target_label = target.unwrap_or("<none>");

    if let Decision::Skip(reason) = decide(&status, target) {
        speaker_log(&format!(
            "skip reason={reason:?} target={target_label:?} default={:?} alive={} any_running={}",
            status.default_output_name, status.default_output_alive, status.any_output_running
        ));
        return AttemptResult::Skipped(reason);
    }

    let wav = match ensure_keep_alive_wav(&keep_alive_path()) {
        Ok(path) => path,
        Err(error) => {
            speaker_log(&format!("error prepare wav target={target_label:?}: {error}"));
            eprintln!("could not prepare keep-alive clip: {error}");
            return AttemptResult::Skipped("could not prepare audio");
        }
    };

    let Some(mut command) = player_command(&wav) else {
        speaker_log(&format!("skip player unavailable target={target_label:?}"));
        return AttemptResult::Skipped("player unavailable");
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            speaker_log(&format!("error spawn player target={target_label:?}: {error}"));
            eprintln!("could not start keep-alive player: {error}");
            return AttemptResult::Skipped("playback failed");
        }
    };

    match wait_with_timeout(&mut child, PLAYER_TIMEOUT) {
        Ok(exit) if exit.success() => {
            speaker_log(&format!(
                "played target={target_label:?} default={:?} any_running={}",
                status.default_output_name, status.any_output_running
            ));
            AttemptResult::Played(Instant::now())
        }
        Ok(exit) => {
            speaker_log(&format!(
                "error player exit={exit:?} target={target_label:?}"
            ));
            AttemptResult::Skipped("playback failed")
        }
        Err(error) => {
            speaker_log(&format!("error player wait={error} target={target_label:?}"));
            AttemptResult::Skipped("playback failed")
        }
    }
}

fn speaker_log(message: &str) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = PathBuf::from(home).join("Library/Logs/Automations");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(SPEAKER_LOG_FILE);
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > SPEAKER_LOG_MAX_BYTES {
            let _ = fs::rename(&path, dir.join("speaker.log.1"));
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{secs}] {message}");
    }
}

fn player_command(path: &Path) -> Option<Command> {
    let afplay = Path::new("/usr/bin/afplay");
    if afplay.exists() {
        let mut command = Command::new(afplay);
        command.arg(path);
        return Some(command);
    }

    let ffplay = Path::new("/opt/homebrew/bin/ffplay");
    if ffplay.exists() {
        let mut command = Command::new(ffplay);
        command
            .args(["-nodisp", "-autoexit", "-loglevel", "quiet"])
            .arg(path);
        return Some(command);
    }

    None
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> io::Result<std::process::ExitStatus> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            return child.wait();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Cache the tiny clip in the app support directory, regenerating it when it
/// is missing or truncated.
pub fn ensure_keep_alive_wav(path: &Path) -> io::Result<PathBuf> {
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.len() > 44 {
            return Ok(path.to_path_buf());
        }
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = generate_keep_alive_wav();
    let temporary = path.with_extension("wav.tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)?;
    Ok(path.to_path_buf())
}

pub fn keep_alive_path() -> PathBuf {
    crate::model::app_support_dir().join(KEEP_ALIVE_FILE)
}

/// Build a small mono 16-bit PCM WAV with a 440 Hz sine at about -70 dBFS.
pub fn generate_keep_alive_wav() -> Vec<u8> {
    let sample_count = (SAMPLE_RATE as u64 * DURATION_MS as u64 / 1000) as usize;
    let data_len = sample_count * 2;
    let mut bytes = Vec::with_capacity(44 + data_len);

    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data_len as u32).to_le_bytes());

    for sample_index in 0..sample_count {
        let time = sample_index as f32 / SAMPLE_RATE as f32;
        let sample = (time * FREQUENCY_HZ * std::f32::consts::TAU).sin() * AMPLITUDE;
        let pcm = sample.round() as i16;
        bytes.extend_from_slice(&pcm.to_le_bytes());
    }

    bytes
}

fn format_countdown(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let minutes = seconds / 60;
    let seconds = seconds % 60;
    if minutes > 0 {
        format!("in {minutes}m {seconds:02}s")
    } else {
        format!("in {seconds}s")
    }
}

fn relative_ago(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..=4 => "just now".to_string(),
        5..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        _ => format!("{}h ago", seconds / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speaker(idle: bool) -> AudioStatus {
        AudioStatus {
            default_output_name: "Desk Speaker".into(),
            default_output_alive: true,
            any_output_running: !idle,
            default_output_id: Some(7),
            outputs: Vec::new(),
        }
    }

    #[test]
    fn interval_is_three_minutes() {
        assert_eq!(KEEP_ALIVE_INTERVAL, Duration::from_secs(180));
        assert_eq!(KEEP_ALIVE_INTERVAL_MINUTES, 3);
    }

    #[test]
    fn next_attempt_is_three_minutes_after_the_last_attempt() {
        let now = Instant::now();
        assert_eq!(next_attempt_at(now), now + Duration::from_secs(180));
    }

    #[test]
    fn device_names_match_without_case_or_extra_whitespace() {
        assert!(names_match("Desk Speaker", "desk speaker"));
        assert!(names_match("  Desk   Speaker  ", "DESK SPEAKER"));
        assert!(names_match("boAt Stone 352", "Stone 352"));
        assert!(!names_match("Desk Speaker", "Kitchen Speaker"));
        assert!(!names_match("Desk Speaker", ""));
    }

    #[test]
    fn decision_requires_the_selected_speaker_to_be_default_and_alive() {
        assert_eq!(decide(&speaker(true), Some("Desk Speaker")), Decision::Play);

        // Silent/idle CoreAudio sessions (such as iPhone Mirroring) keep
        // IsRunningSomewhere=1; keep-alive still plays at -70 dBFS so the
        // speaker never powers off on digital zeros.
        let mut stream_open = speaker(true);
        stream_open.any_output_running = true;
        assert_eq!(decide(&stream_open, Some("Desk Speaker")), Decision::Play);

        let mut disconnected = speaker(true);
        disconnected.default_output_name = "MacBook Pro Speakers".into();
        assert_eq!(
            decide(&disconnected, Some("Desk Speaker")),
            Decision::Skip("speaker not connected")
        );

        let mut non_default = speaker(true);
        non_default.default_output_name = "MacBook Pro Speakers".into();
        non_default.outputs = vec![crate::bridge::AudioOutput {
            name: "Desk Speaker".into(),
            running: false,
            alive: true,
            id: 9,
        }];
        assert_eq!(
            decide(&non_default, Some("Desk Speaker")),
            Decision::Skip("speaker is not the default output")
        );

        let mut dead = speaker(true);
        dead.default_output_alive = false;
        assert_eq!(
            decide(&dead, Some("Desk Speaker")),
            Decision::Skip("speaker not connected")
        );

        assert_eq!(
            decide(&speaker(true), None),
            Decision::Skip("no speaker selected")
        );

        let target_stream_open = AudioStatus {
            default_output_name: "boAt Stone 352".into(),
            default_output_alive: true,
            any_output_running: true,
            default_output_id: Some(90),
            outputs: vec![
                crate::bridge::AudioOutput {
                    id: 71,
                    name: "MacBook Pro Speakers".into(),
                    running: true,
                    alive: true,
                },
                crate::bridge::AudioOutput {
                    id: 90,
                    name: "boAt Stone 352".into(),
                    running: true,
                    alive: true,
                },
            ],
        };
        assert_eq!(
            decide(&target_stream_open, Some("Stone 352")),
            Decision::Play
        );
    }

    #[test]
    fn bluetooth_battery_parser_uses_the_selected_device_name() {
        let json = r#"{
            "SPBluetoothDataType": [{
                "device_connected": [
                    {"Desk Speaker": {"device_address": "FC:96:CD:15:F0:5B", "device_batteryLevel": "80%"}}
                ]
            }]
        }"#;
        assert_eq!(parse_bluetooth_battery(json, "Desk Speaker"), Some(80));

        let named = r#"{"device_connected":[{"boAt Stone 352":{"device_batteryLevel":62}}]}"#;
        assert_eq!(parse_bluetooth_battery(named, "Stone 352"), Some(62));

        let other = r#"{"device_connected":[{"Kitchen Speaker":{"device_batteryLevel":"90%"}}]}"#;
        assert_eq!(parse_bluetooth_battery(other, "Desk Speaker"), None);
    }

    #[test]
    fn bluetooth_battery_parser_handles_missing_and_component_levels() {
        let no_battery = r#"{"device_not_connected":[{"Desk Speaker":{"device_address":"x"}}]}"#;
        assert_eq!(parse_bluetooth_battery(no_battery, "Desk Speaker"), None);

        let components = r#"{"device_connected":[{"Desk Speaker":{
            "device_batteryLevelCase":"70%",
            "device_batteryLevelLeft":"20%",
            "device_batteryLevel":"55%"
        }}]}"#;
        assert_eq!(
            parse_bluetooth_battery(components, "Desk Speaker"),
            Some(55)
        );

        assert_eq!(parse_bluetooth_battery("not json", "Desk Speaker"), None);
    }

    #[test]
    fn speaker_present_accepts_a_non_default_output() {
        let status = AudioStatus {
            default_output_name: "MacBook Pro Speakers".into(),
            default_output_alive: true,
            outputs: vec![crate::bridge::AudioOutput {
                name: "Desk Speaker".into(),
                running: false,
                alive: true,
                id: 9,
            }],
            ..AudioStatus::default()
        };
        assert!(speaker_present(&status, Some("Desk Speaker")));
        assert!(!speaker_present(&status, Some("Kitchen Speaker")));
        assert!(!speaker_present(
            &AudioStatus::default(),
            Some("Desk Speaker")
        ));
        assert!(!speaker_present(&status, None));
    }

    #[test]
    #[ignore = "requires /usr/sbin/system_profiler and Bluetooth"]
    fn system_profiler_battery_probe_runs() {
        let value = read_bluetooth_battery(Some("Desk Speaker"));
        println!("bluetooth battery probe: {value:?}");
    }

    #[test]
    fn generated_wav_is_quiet_but_not_digital_silence() {
        let bytes = generate_keep_alive_wav();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[36..40], b"data");

        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let sample_rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
        let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        assert_eq!(channels, 1);
        assert_eq!(sample_rate, SAMPLE_RATE);
        assert_eq!(bits, 16);
        assert_eq!(
            data_len,
            (SAMPLE_RATE as usize * DURATION_MS as usize) / 1000 * 2
        );

        let peak = bytes[44..]
            .chunks_exact(2)
            .map(|sample| i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs())
            .max()
            .unwrap();
        assert_eq!(peak, 10);
        let dbfs = 20.0 * (peak as f64 / 32768.0).log10();
        assert!((dbfs + 70.3).abs() < 0.5, "peak was {dbfs} dBFS");
    }

    #[test]
    fn keep_alive_wav_is_cached_and_regenerated_when_missing() {
        let dir =
            std::env::temp_dir().join(format!("automations-speaker-test-{}", std::process::id()));
        let path = dir.join("keep-alive.wav");
        let _ = fs::remove_dir_all(&dir);

        let created = ensure_keep_alive_wav(&path).unwrap();
        assert_eq!(created, path);
        let first_len = fs::metadata(&path).unwrap().len();
        assert!(first_len > 44);

        let again = ensure_keep_alive_wav(&path).unwrap();
        assert_eq!(again, path);
        assert_eq!(fs::metadata(&path).unwrap().len(), first_len);

        fs::remove_file(&path).unwrap();
        ensure_keep_alive_wav(&path).unwrap();
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_requires_a_target_before_arming() {
        let mut controller = SpeakerController::new(true, None);
        assert!(!controller.enabled);
        assert!(controller.next_due.is_none());
        assert_eq!(controller.next_keep_alive_text(Instant::now()), "Paused");

        controller.set_target(Some("Desk Speaker".into()));
        assert!(!controller.enabled);
        controller.set_enabled(true);
        assert!(controller.enabled);
        let due = controller.next_due.unwrap();
        assert!(due > Instant::now());
        assert!(due <= Instant::now() + KEEP_ALIVE_INTERVAL + Duration::from_secs(1));

        controller.set_enabled(false);
        assert!(controller.next_due.is_none());
        assert_eq!(controller.next_keep_alive_text(Instant::now()), "Paused");

        controller.set_target(None);
        assert!(!controller.enabled);
        assert!(controller.next_due.is_none());
    }

    #[test]
    fn skipped_attempt_retries_shortly_instead_of_waiting_three_minutes() {
        let now = Instant::now();
        let mut controller = SpeakerController::new(true, Some("Desk Speaker".into()));
        controller.next_due = Some(now + KEEP_ALIVE_INTERVAL);
        let _ = controller.result_tx.send(AttemptResult::Skipped("audio playing"));
        assert!(controller.tick(now, false));
        assert_eq!(controller.last_skip_text(), "audio playing");
        let due = controller.next_due.unwrap();
        assert!(due <= now + RETRY_WHEN_SKIPPED + Duration::from_secs(1));
    }

    #[test]
    #[ignore = "requires CoreAudio and /usr/bin/afplay"]
    fn coreaudio_sees_playback() {
        let before = bridge::audio_status();
        println!(
            "default output: {:?} alive={} running={} outputs={}",
            before.default_output_name,
            before.default_output_alive,
            before.any_output_running,
            before.outputs.len()
        );
        println!(
            "decision now: {:?}",
            decide(&before, Some(&before.default_output_name))
        );

        let wav = ensure_keep_alive_wav(&keep_alive_path()).unwrap();
        let mut child = Command::new("/usr/bin/afplay")
            .arg(&wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("afplay");

        let started = Instant::now();
        let mut running_seen = false;
        while started.elapsed() < Duration::from_secs(3) {
            if bridge::audio_status().any_output_running {
                running_seen = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.wait();
        assert!(
            running_seen,
            "CoreAudio never reported an output as running while afplay was active"
        );
        println!("playback was visible to CoreAudio");
    }

    #[test]
    fn status_texts_are_short_and_human_readable() {
        assert_eq!(relative_ago(Duration::from_secs(1)), "just now");
        assert_eq!(relative_ago(Duration::from_secs(12)), "12s ago");
        assert_eq!(relative_ago(Duration::from_secs(120)), "2m ago");
        assert_eq!(relative_ago(Duration::from_secs(7200)), "2h ago");
        assert_eq!(format_countdown(Duration::from_secs(134)), "in 2m 14s");
        assert_eq!(format_countdown(Duration::from_secs(9)), "in 9s");
    }
}
