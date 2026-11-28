// End-to-end check for the Swift mouse engine.
//
// Run with `scripts/test-mouse-engine.sh` from a terminal that has been granted
// Accessibility and Input Monitoring. The harness opens a tiny text window and
// verifies two paths:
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

let textView = NSTextView(frame: NSRect(x: 0, y: 0, width: 520, height: 320))
textView.isEditable = true
textView.isRichText = false
window.contentView = textView
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(textView)
app.activate(ignoringOtherApps: true)

guard AXIsProcessTrusted() else {
    FileHandle.standardError.write(Data("Accessibility is required for the harness.\n".utf8))
    exit(2)
}

// Listen-only keyboard probe: counts the Return and F19 key-downs the engine
// synthesises and times the F19 down/up pair (F19 is the fake long action).
var probeKeys: [CGKeyCode] = []
var f19DownAt: CFTimeInterval?
var f19UpAt: CFTimeInterval?
let probeMask =
    (CGEventMask(1) << CGEventType.keyDown.rawValue)
    | (CGEventMask(1) << CGEventType.keyUp.rawValue)
let probe = CGEvent.tapCreate(
    tap: .cgSessionEventTap,
    place: .headInsertEventTap,
    options: .listenOnly,
    eventsOfInterest: probeMask,
    callback: { _, type, event, _ in
        let key = CGKeyCode(event.getIntegerValueField(.keyboardEventKeycode))
        if type == .keyDown {
            probeKeys.append(key)
            if key == 80 {
                f19DownAt = CACurrentMediaTime()
            }
        } else if type == .keyUp, key == 80 {
            f19UpAt = CACurrentMediaTime()
        }
        return Unmanaged.passUnretained(event)
    },
    userInfo: nil
)
if let probe {
    let source = CFMachPortCreateRunLoopSource(nil, probe, 0)
    CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
    CGEvent.tapEnable(tap: probe, enable: true)
} else {
    FileHandle.standardError.write(Data("Could not create the key probe.\n".utf8))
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
    let shortReturns = probeKeys.filter { $0 == 36 }.count
    guard textView.string.hasSuffix("\n") else {
        fail("short click did not insert a newline")
    }
    guard shortReturns == 1, statusCount() == 1 else {
        fail("short click count=\(shortReturns) status=\(statusCount())")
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
    let returns = probeKeys.filter { $0 == 36 }.count
    let longPresses = probeKeys.filter { $0 == 80 }.count
    guard returns == 2, longPresses == 0, statusCount() == 2 else {
        fail(
            "600 ms hold used the wrong delay: returns=\(returns) f19=\(longPresses) status=\(statusCount())"
        )
    }
    print("600 ms hold below the 700 ms delay: PASS")

    // 900 ms crosses the configured 700 ms threshold.
    postMiddle(.otherMouseDown)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 3.3) {
    postMiddle(.otherMouseUp)
}

DispatchQueue.main.asyncAfter(deadline: .now() + 3.8) {
    let returns = probeKeys.filter { $0 == 36 }.count
    let longPresses = probeKeys.filter { $0 == 80 }.count
    let status = statusCount()
    print("status:", String(cString: mbEngineStatus()!))
    print("text:", textView.string.debugDescription)
    print("return key downs:", returns, "f19 key downs:", longPresses, "fires:", status)
    _ = mbEngineStop()

    guard returns == 2 else {
        fail("long press also sent Return")
    }
    guard longPresses == 1 else {
        fail("long press did not send F19: \(longPresses)")
    }
    guard status == 3 else {
        fail("expected three mapping fires, got \(status)")
    }
    guard textView.string.filter({ $0 == "\n" }).count == 2 else {
        fail("long press changed the text view")
    }
    guard let f19DownAt, let f19UpAt else {
        fail("long press did not post a complete F19 down/up pair")
    }
    let heldFor = f19UpAt - f19DownAt
    // The mouse-up is 200 ms after the 700 ms threshold fires, so a held key
    // must stay down for roughly that long. A tap would release immediately.
    guard heldFor >= 0.1 else {
        fail("long press released after \(Int(heldFor * 1000)) ms; it must stay held until mouse-up")
    }
    print("long press held for \(Int(heldFor * 1000)) ms until mouse release: PASS")

    print("PASS: short and below-delay clicks sent Return; long press held F19 only")
    exit(0)
}

app.run()
