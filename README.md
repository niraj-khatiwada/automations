# ai-automations

A native desktop app for my personal AI automations.

The goal is simple: build one place where my AI workflows live, so repetitive
work can be handed off and my day gets a little lighter. It is a real desktop
app — not a web app in a shell — built with Rust and [GPUI](https://www.gpui.rs/),
the GPU-accelerated framework behind the Zed editor. It uses
[GPUI Kit](https://gpui-kit.com) for its components and styling.

The app is **macOS-first** for now. GPUI is cross-platform, so the door stays
open, but the macOS experience is the one being built and polished.

## Status

Early scaffold. The window opens; the automations come next.

## Tech

- Rust (edition 2024)
- [GPUI Kit](https://crates.io/crates/gpui-kit) — GPUI, GPUI Base and GPUI Component in one dependency

## Getting started

Install the [Rust toolchain](https://rust-lang.org/) (1.95 or later), then:

```sh
cargo run
```

Type-check without building:

```sh
cargo check
```

## Building a macOS app

```sh
make app        # release build → target/ai-automations.app
make app.debug  # faster, unoptimized bundle
```

Run `make` to see every target.

## Layout

```
src/
  main.rs    app entry point and window setup
  app.rs     the root view
vendor/      patched GPUI macOS crate for stable Rust
scripts/     macOS bundle script
```

## License

MIT
