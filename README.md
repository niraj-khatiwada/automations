# Automations

A native macOS desktop app for personal automations — both the AI-powered kind
and the general, everyday kind. One window, one place for permissions, and one
home for every workflow that makes the day lighter.

Some automations lean on AI; many are just a mouse remap, a keyboard shortcut,
or a small script. They all live in the same library here.

Today the **Mouse**, **Speaker**, **Microphone**, **Orca**, and **Pin to Top**
sections are live. **Keyboard** and **Shortcuts** are next in the same shell.

## What works

- A fresh install starts empty: no sample mapping and no speaker are baked in.
  The Mouse page lists whatever external mouse macOS reports, and you add the
  first mapping yourself.
- The Mouse page lists the connected external mouse and its transport
  (Bluetooth, USB, or a USB receiver). Bluetooth mice show their battery
  percentage when macOS exposes it; mappings themselves remain global and apply
  to every mouse.
- **Tune pointer and scroll speed** for the external mouse. Pointer speed uses
  macOS' 0–3 tracking scale; scroll speed is a 0.25×–3× multiplier. Both are
  applied live and leave the built-in trackpad and trackpad scrolling alone.
- Add mappings for the middle, back, forward, and extra buttons (6–8).
- **Press any key to assign it.** Click the key field, then press a letter,
  number, punctuation key, arrow, function key, or another key. Modifiers pressed
  at the same time are recorded too, so **Control + `** is a single press, not a
  list to hunt through.
- Choose whether the original mouse click is swallowed.
- Mappings are global: they work in every app while Automations is open.
- Toggle or delete a mapping at any time. Changes apply immediately.
- The app asks for the macOS permissions it needs, checks them live, and starts
  the engine automatically once access is granted.
- **Menu bar:** closing the main window hides it and keeps Automations running
  from a bolt status item. Open the window or quit from that menu. The bolt can
  be turned off in Settings if you prefer the Orca icon; the Orca menu can
  reopen Automations as a fallback. Mouse automations and the Speaker timer keep
  running while hidden.
- **Start at login:** the Settings page can register Automations as a macOS
  login item, so it opens automatically after you log in. When enabled, an
  **Open in menu bar only** switch (on by default) starts Automations quietly in
  the menu bar at login without opening the main window. The option reads the
  live OS state and points you to Login Items when macOS asks for approval.
- **Orca menu bar status:** the Orca page can add an Automations-owned menu bar
  icon with the Orca glyph. It tints red when an agent needs you or failed,
  amber while agents work, green after a completed turn you have not seen, and
  back to normal when you focus Orca. Its menu offers Open Automations, Open
  Orca, and Quit Orca.
  An optional **Only show on agent activity** mode keeps the icon hidden until
  an agent starts working or needs you, then hides it again after you focus
  Orca once nothing is running. Focusing Orca also clears red and green once
  nothing is running, so failed and completed turns are acknowledged the same
  way. This is separate from Orca's own menu bar icon, which macOS will not let
  another process recolor.
- **Pin window to top:** the status menu's **Pin window to top** submenu lists the windows on
  the current display. Pick one to keep it visually above other apps. The app
  keeps the real window untouched and mirrors it with ScreenCaptureKit; click
  the mirror to bring the real app forward, or pick the window again to unpin.
  Press **⌘⇧P** anywhere to pin or unpin the focused window; change the shortcut
  on the **Pin to Top** page. Needs Screen Recording, not Accessibility.
- **Global Clean Mic:** denoises your physical microphone in real time on CPU using
  the embedded pure-Rust QInt8 `fast-dpdfnet` speech enhancer and exposes
  `Clean Mic (<device>)` through a custom macOS CoreAudio HAL driver (`AutomationsCleanMic.driver`).
  Supports **On-demand mic capture** (zero persistent mic indicator while idle),
  auto-following physical input changes, and clean teardown on exit.
- **Speaker** keeps a speaker you choose awake with a near-silent clip every 3
  minutes. The output list comes from macOS at runtime; no model name is built
  into the app. It runs while the chosen speaker is the default output, even if
  another app holds a silent stream open; skipped turns retry after 30 seconds.
  Off until you select a speaker and enable it.
- Shows the chosen speaker's battery percentage when macOS' Bluetooth report
  exposes one; otherwise it says `Not reported` and keeps the keep-alive
  working normally.
- Mappings and settings live in `~/Library/Application Support/Automations/automations.json`
  for production and `~/Library/Application Support/Automations Dev/automations.json`
  for development.
- The keep-alive clip is cached next to the matching settings file as `keep-alive.wav`.

## Speaker keep-alive

Each available output appears as a card on the **Speaker** page. Select one,
then enable keep-alive. Before each turn the chosen speaker must be connected
and the live default output. The app then plays a 0.6 second, roughly -70 dBFS
clip through `afplay` (falling back to `ffplay`); the clip is inaudible under
music and keeps the speaker awake even when CoreAudio reports another stream
open (for example a paused media tab or iPhone Mirroring). Skipped attempts and
sleep/wake gaps retry after 30 seconds, and diagnostics are written to
`~/Library/Logs/Automations/speaker.log`.

The cards are built from the current CoreAudio outputs, including the current
default. Nothing is preselected. The chosen card expands to show the timer and
battery; other outputs stay as compact cards with a **Use** button. If the
chosen speaker disappears it stays in the list as offline until you pick another
one or clear the selection.

The app owns the timer; there is no launch agent, and closing the window keeps
it running from the menu bar. The status line shows the last keep-alive, the
next one, and the last skip reason (for example `speaker not connected`).

The Speaker page also shows the chosen speaker's battery when macOS reports
it. It reads `system_profiler SPBluetoothDataType` at most once every five
minutes (only while the Speaker page is open) and accepts the usual
`device_batteryLevel` field. Many speakers do not implement Bluetooth battery
reporting; in that case the UI says `Not reported` rather than guessing. The
speaker must be connected for the probe to run.

### Mouse long press

A mapping can have a second action: if the mouse button is still down after
its **delay** (default **500 ms**), the long-press shortcut is pressed and the
short action is skipped. The shortcut stays down until the mouse button is
released, then is released once. That makes hold-to-dictate apps (such as Hex)
record for the whole hold; for a normal shortcut the app still sees one press.
The delay and the long-press shortcut are separate options in the mapping
editor; the delay accepts 50–5000 ms, and the shortcut is captured by pressing
it. Existing version 1 stores keep their middle mapping and are upgraded
automatically, but a fresh install has no seed mapping.

## Pin window to top

Open the bolt status menu and choose **Pin window to top**. The submenu lists the
windows on the current display; choosing one creates a live mirror in a
floating, non-activating panel at the same frame. The source app keeps running
and keeps its menus, shortcuts and input.

Clicking the mirror brings the source app forward, raises that exact window,
and replays the click, so the first click acts immediately. The mirror stays
above sibling windows of the same app; it hides only while the pinned window is
the app's front window on the same workspace, and a short debounce keeps
clicks from flashing it. The **Show on all spaces** toggle (in the status
submenu and on the **Pin to Top** page) is on by default: the pin stays visible
on every workspace, and when the source window is moved off-screen (another
Space or a tiling window manager's workspace), the mirror stays at its last
visible frame and keeps showing the live window; it resumes following the
window when it returns. On other workspaces it stays visible even when the
source app is frontmost. Turn it off to keep the pin only on the workspace where
the source window is currently on screen. Choosing the window again in the menu
unpins it;
**Unpin All** clears everything. Pinned windows follow their source window as
it moves or resizes, and hide only while the pinned window itself is the front
window on the same workspace.

The **Pin to Top** page holds the global shortcut. Press it anywhere to pin or
unpin the focused window; the default is **⌘⇧P**, and you can record another
combination by clicking the shortcut field.

The first pin asks for **Screen Recording** access. After granting it in
System Settings → Privacy & Security → Screen Recording, quit and reopen
Automations. DRM-protected windows (for example some video players) mirror as
black, and minimized windows cannot be mirrored.

## First run

1. Open **Mouse**, choose a button, click the key field, and press the key you
   want to send. Add a long press and its delay if needed.
2. Open **Speaker**, pick your output device from the list, then enable
   keep-alive if you want it.
3. Grant Accessibility from **Permissions** when macOS asks.

No mouse model, speaker model, button, or shortcut is hardcoded as a setting.
The app stores only what you choose.

## Permissions

Automations does the remapping with a `CGEvent` tap, so macOS requires:

| Permission | Why |
| --- | --- |
| **Accessibility** | Watch a mapped mouse button and send the key. |
| **Input monitoring** | Optional on most Macs; lets the tap observe buttons without changing them. |
| **Send key presses** | macOS' check for synthesised keyboard events. |

**Pin window to top** additionally needs **Screen Recording** (ScreenCaptureKit);
it does not use Accessibility for mirroring. If access is missing, the **Pin
window to top** submenu offers **Grant Screen Recording…**.

Open **Permissions** in the sidebar to see the live state of each grant, open
the matching System Settings pane, or re-check after changing access. On newer
Macs the pane is called **Privacy & Security → Device Control and Data Access**
and lists Automations with a single toggle.

macOS ties Accessibility grants to the signed app bundle. With the
Apple Development signature the grant normally survives rebuilds; moving or
renaming the bundle, or resetting the permission, asks again. The engine starts
by itself as soon as the permission tick sees access.

## Tech

- **Rust + [GPUI](https://www.gpui.rs/)** for the native UI and app state.
- **[GPUI Kit](https://gpui-kit.com)** for the component library and theming.
- **Swift + CoreGraphics/CoreAudio** for the event tap and audio state, with a
  small C ABI between the two halves.

The Swift engine is built as a **static library** (`build.rs` invokes `swiftc`)
and linked into the Rust binary. The shipped app is one self-contained bundle:
no helper process, no separately signed dylib, and no IPC in the event path.
Swift owns the latency-sensitive tap; Rust owns the UI, storage, and engine
state.

```
src/
  main.rs        window and app bootstrap
  app.rs         sidebar, routing, actions, live tick
  model.rs       mappings, settings and the on-disk store
  engine.rs      keeps the Swift tap in sync with the store
  speaker.rs     speaker keep-alive timer, WAV cache, CoreAudio decisions
  bridge.rs      typed Rust wrapper around the C ABI
  ui.rs          shared visual pieces
  views/
    mouse.rs     Mouse page, overview panel, mapping editor
    speaker.rs   Speaker page, speaker cards, keep-alive panel
    orca.rs      Orca page and menu bar status controls
    permissions.rs
    settings.rs  app preferences such as start at login
swift/
  Bridge/        event tap, pointer/scroll speed, permissions, keys, HID, menu bar,
                 Orca status item, Pin window to top
  Tests/         end-to-end harness (buttons, long press, scroll scaling)
```

## Getting started

Requires the Rust toolchain (1.95+) and Xcode / the Swift toolchain.

```sh
cargo run          # development channel, plain binary
make app           # production bundle → target/Automations.app
make app.debug     # development bundle → target/Automations Dev.app
make dmg           # release build and installer → target/Automations-<version>.dmg
```

## Build channels

Development and production are separate apps to macOS. They use different
bundle identifiers, names, data folders and TCC records, so a debug build never
overwrites the release permissions or mappings.

| Channel | Bundle | Bundle identifier | App data |
| --- | --- | --- | --- |
| Development (`cargo run`, `make app.debug`) | `Automations Dev.app` | `com.nirajkhatiwada.ai-automations.dev` | `~/Library/Application Support/Automations Dev` |
| Production (`make app`) | `Automations.app` | `com.nirajkhatiwada.ai-automations` | `~/Library/Application Support/Automations` |

The production identifier is unchanged so an existing Accessibility grant
survives upgrades. The development app displays as **Automations Dev** in the
Dock, menu bar and permission list.

`cargo run` launches a plain development binary. macOS grants permissions to a
bundle, so for daily use build a bundle and grant that channel Accessibility:
`make app` for production or `make app.debug` for development.

Both channels are signed with the first local **Apple Development** identity
the script finds, which gives macOS a stable identity and lets grants survive
ordinary rebuilds. Set `AUTOMATIONS_SIGN_IDENTITY` to choose another identity;
if none exists the script falls back to an ad-hoc signature.

Use one channel at a time when both would map the same mouse button: the event
taps are global.

## Menu bar

The bolt status item is always present while Automations is running. Closing
the main window hides it and switches the app to the menu bar (the Dock icon
goes away while hidden). Use the status menu to **Open Automations** again or
**Quit Automations**; the development channel's menu is labeled
**Automations Dev**.

Hiding the window does not stop the app: the global event tap and the Speaker
keep-alive timer stay alive. There is no launch agent. macOS' transparent app
lifecycle quit is refused while the app is running in the background; normal
logout, restart, shutdown and the explicit Quit still work.

**Start at login** lives on the **Settings** page. It uses `SMAppService.mainApp`,
so macOS keeps the registration and the switch reflects the live state. It
needs the signed app bundle (`make app` or `make app.debug`) on macOS 13 or
later; a plain `cargo run` binary cannot register itself. While enabled, **Open
in menu bar only** (on by default) detects login-item launches and keeps the
main window closed until you open it from the menu bar or Applications. If macOS
asks for approval, the settings page opens **System Settings → General → Login
Items** for you. Turning it off removes the login item immediately.

Type-check and unit tests:

```sh
cargo check
cargo test
```

Two CoreAudio checks are marked `#[ignore]` because they need an audio device;
run them on a Mac with:

```sh
cargo test -- --ignored --nocapture
```

Test the Swift engine end-to-end (opens a small window, injects a middle click,
and verifies Return arrived):

```sh
./scripts/test-mouse-engine.sh
./scripts/test-scroll-engine.sh
./scripts/test-clean-mic-driver.sh
```

The harness needs Accessibility for the calling terminal.

## Release installer

`make dmg` builds the production bundle, signs it, and writes a compressed
disk image at `target/Automations-<version>.dmg`. Open the image, drag
**Automations** into **Applications**, and launch it from there. The DMG is
ad-hoc or Apple Development signed depending on the identity available; it is
not notarized, so the first launch may need **Open** from the context menu.

## Layout

The app follows the system light/dark appearance. The sidebar is the automation
library; **Mouse** is the first section. The right-hand panel shows live engine
and permission details, or the editor when a mapping is selected. The footer
shows whether the engine is listening and how many mappings are active.

## License

MIT
