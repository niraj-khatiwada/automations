// End-to-end check for the Swift mouse engine.
//
// Run with `scripts/test-mouse-engine.sh` from a terminal that has been granted
// Accessibility and Input Monitoring. The harness verifies two paths:
//
//   1. A quick middle click sends Return (the short action).
//   2. A 600 ms hold still counts as a short click because this mapping's delay
//      is 700 ms (proving the configured delay is used, not a hardcoded 500).
//   3. A 900 ms hold sends the long-press action and does not also send Return.
//   4. The long-press key stays down until the mouse is released, so
//      hold-to-dictate apps record for the whole hold.
//
// The long action is F19 here so the test never triggers real dictation.

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

let app = NSApplication.shared
app.setActivationPolicy(.regular)

let window = NSWindow(
    contentRect: NSRect(x: 140, y: 140, width: 520, height: 320),
    styleMask: [.titled, .closable],
    backing: .buffered,
    defer: false
)
window.title = "Automations long-press test"

window.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)

guard AXIsProcessTrusted() else {
    FileHandle.standardError.write(Data("Accessibility is required for the harness.\n".utf8))
    exit(2)
}

let config = #"{"mappings":[{"id":"harness","button":2,"key_code":36,"flags":0,"swallow":true,"long_press":{"key_code":80,"flags":0,"threshold_ms":700}}]}"#
let startJSON = String(cString: mbEngineStart(config)!)
print("engine:", startJSON)

func fail(_ reason: String) -> Never {
    FileHandle.standardError.write(Data(("FAIL: " + reason + "\n").utf8))
    _ = mbEngineStop()
    exit(1)
}

func postMiddle(_ type: CGEventType) {
    let point = CGPoint(x: 400, y: 300)
    CGEvent(
        mouseEventSource: CGEventSource(stateID: .hidSystemState),
        mouseType: type,
        mouseCursorPosition: point,
        mouseButton: .center
    )?.post(tap: .cgSessionEventTap)
}

func statusValue(_ key: String) -> Int64 {
    let statusJSON = String(cString: mbEngineStatus()!)
    guard let marker = statusJSON.range(of: "\"\(key)\":") else {
        return -1
    }
    let suffix = statusJSON[marker.upperBound...]
    let digits = suffix.prefix { $0.isNumber || $0 == "-" }
    return Int64(digits) ?? -1
}

func statusCount() -> Int {
    let statusJSON = String(cString: mbEngineStatus()!)
    let counts = statusJSON.split(separator: ",")
    for fragment in counts where fragment.contains(#""harness""#) {
        let digits = fragment.filter(\.isNumber)
        return Int(digits) ?? 0
    }
    return 0
}

DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
    postMiddle(.otherMouseDown)
    usleep(80_000)
    postMiddle(.otherMouseUp)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 1.4) {
    guard
        statusValue("last_key_code") == 36,
        statusValue("key_posts") == 1,
        statusCount() == 1
    else {
        print("debug status:", String(cString: mbEngineStatus()!))
        fail("short click did not send Return exactly once")
    }
    print("short click: PASS")

    // 600 ms is shorter than this mapping's 700 ms delay, so it must still be
    // treated as a short click. A hardcoded 500 ms would wrongly fire long.
    postMiddle(.otherMouseDown)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
    postMiddle(.otherMouseUp)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 2.4) {
    guard
        statusValue("last_key_code") == 36,
        statusValue("key_posts") == 2,
        statusValue("last_key_hold_ms") == 0,
        statusCount() == 2
    else {
        fail("600 ms hold used the wrong delay")
    }
    print("600 ms hold below the 700 ms delay: PASS")

    // 900 ms crosses the configured 700 ms threshold.
    postMiddle(.otherMouseDown)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 3.3) {
    postMiddle(.otherMouseUp)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 3.8) {
    let status = statusCount()
    let keyCode = statusValue("last_key_code")
    let heldFor = statusValue("last_key_hold_ms")
    let keyPosts = statusValue("key_posts")
    print("status:", String(cString: mbEngineStatus()!))
    print("last key:", keyCode, "held:", heldFor, "ms, fires:", status)
    _ = mbEngineStop()

    guard keyCode == 80 else {
        fail("long press sent key \(keyCode), expected F19 (80)")
    }
    guard keyPosts == 3 else {
        fail("expected three key posts, got \(keyPosts)")
    }
    guard status == 3 else {
        fail("expected three mapping fires, got \(status)")
    }
    // The mouse-up is 200 ms after the 700 ms threshold fires, so a held key
    // must stay down for roughly that long. A tap would release immediately.
    guard heldFor >= 100, heldFor <= 1000 else {
        fail("long press was held for \(heldFor) ms; expected the key to stay down until mouse-up")
    }
    print("long press held for \(heldFor) ms until mouse release: PASS")

    print("PASS: short and below-delay clicks sent Return; long press held F19 only")
    exit(0)
}

app.run()
