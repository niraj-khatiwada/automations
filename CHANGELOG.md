# Changelog

All notable changes to **Automations** are documented in this file.

## [Unreleased] — 2026-12-07

### Added
- **Menu Bar Audio Switcher (`Output`, `Input`, `Global Clean Mic`):**
  - Added live **Output** and **Input** device sections directly inside the Automations status bar menu with checkmarks on the active default output and physical input devices.
  - Added **Denoiser On** status indicator (`Input · Denoiser On`) and an inline **Global Clean Mic** toggle in the menu bar backed by instant Rust action wakeups (`WaitForMenuBarAction`) and bidirectional `Store` sync.
- **Global Clean Mic (`fast-dpdfnet` Speech Denoiser):**
  - Added pure-Rust `fast-dpdfnet` QInt8 ONNX denoiser crate (`crates/fast-dpdfnet`) with NEON-accelerated GEMM/matvec kernels, causal 16 kHz STFT/ISTFT, streaming linear resamplers (44.1 / 48 kHz <-> 16 kHz), and automatic passthrough fallback.
  - Added **Microphone** section (`Global Clean Mic`) with live input/output meters, real-time speed/latency telemetry, physical microphone auto-follow + explicit pin override, **On-demand mic capture** toggle, and one-click **Install / Update Clean Mic Driver**.
  - Built custom signed macOS CoreAudio `AudioServerPlugIn` virtual microphone driver (`drivers/AutomationsCleanMic`, v7 / `2.5`) with watchdog auto-hide on quit/crash, real-time client reader tracking (`'cmir'`), and live device naming via `'cmnm'`.
  - Added structured diagnostics (`OSLog` + rolling `~/Library/Logs/Automations/clean-mic.log`) across the Rust pipeline, Swift CoreAudio bridge, and HAL driver.

### Changed & Fixed
- **Clean Virtual Mic Naming & Issue-Only Sidebar Status Chrome:**
  - Simplified Clean Mic's CoreAudio virtual device name to `"Clean Mic"` (dropping the bracketed physical device suffix since the menu bar now shows and switches active inputs).
  - Hid the bottom-left sidebar status card (`Mouse automations active` / `Permissions handled in this app`) and bottom-left status indicator when everything is healthy, showing them only when permissions or engines need attention.
- **Input-Only HAL Architecture (`v7`):** Removed the virtual output stream (`outStreams = 0`) and pushed denoised PCM directly from Rust/Swift via `'cmpa'` (`mb_clean_mic_push_audio`) into a lock-free SPSC ring buffer, preventing CoreAudio software-reference tap streams and `AUVoiceProcessor` `-10875` format-mismatch crashes in dictation apps.
- **Sample Rate Stability:** Restricted Clean Mic's supported sample rates to `44100` / `48000 Hz` (default `48000 Hz`) so `AUVoiceProcessor` never drops the virtual mic to `16000 Hz` mid-session.
- **Fast On-Demand Wake & Lazy Model Warmup:** Loaded `MODEL_CACHE` lazily on the worker thread using `thread::park`/`unpark` wakeups (`~0.6–2 ms` first chunk) with `1.5 s` reader idle grace period, stream retry/built-in fallback, and heartbeat self-healing.
