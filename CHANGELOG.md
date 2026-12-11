# Changelog

All notable changes to **Automations** are documented in this file.

## [Unreleased] — 2026-12-08

### Added
- **Menu Bar Audio Switcher (`Output`, `Input`, `Global Clean Mic`):**
  - Added live **Output** and **Input** device sections directly inside the Automations status bar menu with checkmarks on the active default output and physical input devices.
  - Added **Denoiser On** status indicator (`Input · Denoiser On`) and an inline **Global Clean Mic** toggle in the menu bar backed by instant Rust action wakeups (`WaitForMenuBarAction`) and bidirectional `Store` sync.
- **Global Clean Mic (`fast-dpdfnet` Speech Denoiser):**
  - Added pure-Rust `fast-dpdfnet` QInt8 ONNX denoiser crate (`crates/fast-dpdfnet`) with NEON-accelerated GEMM/matvec kernels, causal 16 kHz STFT/ISTFT, streaming linear resamplers (44.1 / 48 kHz <-> 16 kHz), and automatic passthrough fallback.
  - Added **Microphone** section (`Global Clean Mic`) with live input/output meters, real-time speed/latency telemetry, physical microphone auto-follow + explicit pin override, **On-demand mic capture** toggle, and one-click **Install / Update Clean Mic Driver**.
  - Built custom signed macOS CoreAudio `AudioServerPlugIn` virtual microphone driver (`drivers/AutomationsCleanMic`, v7 / `2.5`) with watchdog auto-hide on quit/crash, real-time client reader tracking (`'cmir'`), and live device naming via `'cmnm'`.
  - Added structured diagnostics (`OSLog` + rolling `~/Library/Logs/Automations/clean-mic.log`) across the Rust pipeline, Swift CoreAudio bridge, and HAL driver.
- **Pin window to top:**
  - Added a **Pin window to top** submenu to the status bar menu that lists the windows on the current display and pins one above other apps.
  - Pinned windows are mirrored with ScreenCaptureKit in a borderless floating `NSPanel` at `NSFloatingWindowLevel`, follow the source window's frame, join all Spaces/full-screen, and hide while the source app is frontmost.
  - Clicking or scrolling the mirror brings the source app forward and replays the gesture, so the first interaction acts immediately. Includes **Unpin All**, Screen Recording permission handling, and `NSScreenCaptureUsageDescription`.
  - Added a **Pin to Top** page with a configurable global shortcut (default **⌘⇧P**) that pins or unpins the focused window from any app.

### Changed & Fixed
- **Clean Virtual Mic Naming & Issue-Only Sidebar Status Chrome:**
  - Simplified Clean Mic's CoreAudio virtual device name to `"Clean Mic"` (dropping the bracketed physical device suffix since the menu bar now shows and switches active inputs).
  - Hid the bottom-left sidebar status card (`Mouse automations active` / `Permissions handled in this app`) and bottom-left status indicator when everything is healthy, showing them only when permissions or engines need attention.
- **Input-Only HAL Architecture (`v7`):** Removed the virtual output stream (`outStreams = 0`) and pushed denoised PCM directly from Rust/Swift via `'cmpa'` (`mb_clean_mic_push_audio`) into a lock-free SPSC ring buffer, preventing CoreAudio software-reference tap streams and `AUVoiceProcessor` `-10875` format-mismatch crashes in dictation apps.
- **Sample Rate Stability:** Restricted Clean Mic's supported sample rates to `44100` / `48000 Hz` (default `48000 Hz`) so `AUVoiceProcessor` never drops the virtual mic to `16000 Hz` mid-session.
- **Fast On-Demand Wake & Lazy Model Warmup:** Loaded `MODEL_CACHE` lazily on the worker thread using `thread::park`/`unpark` wakeups (`~0.6–2 ms` first chunk) with `1.5 s` reader idle grace period, stream retry/built-in fallback, and heartbeat self-healing.
- **Swift Bridge Rename:** Renamed `swift/MouseBridge` to `swift/Bridge`, the Swift module/library to `Bridge`, and `include/mouse_bridge.h` to `include/bridge.h`; the C ABI symbols keep the `mb_` prefix.
- **Pin Window Sibling Order:** Keep a pinned window above other windows of the same app, raise that exact window (not just its app) when the mirror is clicked, and debounce mirror visibility using exact Accessibility window IDs so interacting with the pinned window no longer flashes.
- **Pin to Top Across Workspaces:** Added a **Show on all spaces** toggle (on by default) to the status submenu and the Pin to Top page. When on, the mirror stays visible on every workspace, freezes at the last visible frame when the source is moved off-screen, and keeps capturing the window so the pin stays live. When off, the pin is only visible on the source window's current workspace. Clicking the mirror brings the source window forward.
- **Pin to Top Stays Visible After Clicking:** In all-spaces mode the mirror now reappears on other workspaces even when the source app is still frontmost and its window focused. It only hides when the pinned window itself is the front window on the same workspace, so clicking a pin no longer leaves it stuck on the workspace it was activated from.
- **Speaker Keep-Alive Through Silent Streams:** Keep-alive now plays the -70 dBFS clip even when CoreAudio reports another output stream open (for example iPhone Mirroring or paused media), retries 30 seconds after a skipped attempt or sleep/wake gap, writes rolling `~/Library/Logs/Automations/speaker.log` diagnostics, and shows `Ready · stream active` instead of `Audio playing`.
