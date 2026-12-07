// Builds the Swift mouse engine and links it into the Rust binary.
//
// The engine is a static Swift library so the app stays a single self-contained
// bundle: no helper process, no dylib to sign separately, and no IPC in the
// event path. The Swift runtime ships with macOS, so the final executable only
// needs the usual system frameworks.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=swift/MouseBridge/MouseBridge.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/Audio.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/CleanMic.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/LaunchAtLogin.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/MenuBar.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/MouseDevices.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/OrcaStatusBar.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/PointerSpeed.swift");
    println!("cargo:rerun-if-changed=swift/MouseBridge/include/mouse_bridge.h");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let source = manifest.join("swift/MouseBridge/MouseBridge.swift");
    let audio = manifest.join("swift/MouseBridge/Audio.swift");
    let clean_mic = manifest.join("swift/MouseBridge/CleanMic.swift");
    let launch_at_login = manifest.join("swift/MouseBridge/LaunchAtLogin.swift");
    let menu_bar = manifest.join("swift/MouseBridge/MenuBar.swift");
    let mouse_devices = manifest.join("swift/MouseBridge/MouseDevices.swift");
    let orca_status_bar = manifest.join("swift/MouseBridge/OrcaStatusBar.swift");
    let pointer_speed = manifest.join("swift/MouseBridge/PointerSpeed.swift");
    let library = out_dir.join("libMouseBridge.a");

    let status = Command::new("swiftc")
        .arg("-O")
        .arg("-swift-version")
        .arg("5")
        .arg("-emit-library")
        .arg("-static")
        .arg("-module-name")
        .arg("MouseBridge")
        .arg("-o")
        .arg(&library)
        .arg(&source)
        .arg(&audio)
        .arg(&clean_mic)
        .arg(&launch_at_login)
        .arg(&menu_bar)
        .arg(&mouse_devices)
        .arg(&orca_status_bar)
        .arg(&pointer_speed)
        .status()
        .unwrap_or_else(|error| {
            panic!(
                "failed to run swiftc ({error}). Install Xcode or the Swift toolchain to build \
                 the mouse engine."
            )
        });

    if !status.success() {
        panic!("swiftc failed to build the mouse engine");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=MouseBridge");

    // Swift's runtime lives in the OS, but the linker still needs its search
    // path for the autolinked runtime libraries.
    if Path::new("/usr/lib/swift").exists() {
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
    }

    for framework in [
        "Foundation",
        "AppKit",
        "CoreAudio",
        "AudioToolbox",
        "AVFoundation",
        "CoreGraphics",
        "ApplicationServices",
        "ServiceManagement",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
