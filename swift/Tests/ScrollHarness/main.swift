// End-to-end check for the scroll-speed path.
//
// Records one wheel event before the engine starts, then starts the engine with
// no button mappings and a 2.0 scroll speed. A second wheel event must arrive at
// exactly twice the baseline, while a continuous (trackpad-like) event must stay
// untouched.

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

func fail(_ reason: String) -> Never {
    FileHandle.standardError.write(Data(("FAIL: " + reason + "\n").utf8))
    _ = mbEngineStop()
    exit(1)
}

guard AXIsProcessTrusted() else {
    FileHandle.standardError.write(Data("Accessibility is required for the harness.\n".utf8))
    exit(2)
}

var deltas: [(continuous: Bool, value: Double)] = []
let mask = CGEventMask(1) << CGEventType.scrollWheel.rawValue
let probe = CGEvent.tapCreate(
    tap: .cgSessionEventTap,
    place: .headInsertEventTap,
    options: .listenOnly,
    eventsOfInterest: mask,
    callback: { _, type, event, _ in
        if type == .scrollWheel {
            let continuous =
                event.getIntegerValueField(.scrollWheelEventIsContinuous) != 0
            let value = event.getDoubleValueField(.scrollWheelEventPointDeltaAxis1)
            deltas.append((continuous, value))
        }
        return Unmanaged.passUnretained(event)
    },
    userInfo: nil
)
guard let probe else {
    FileHandle.standardError.write(Data("Could not create the scroll probe.\n".utf8))
    exit(2)
}
let source = CFMachPortCreateRunLoopSource(nil, probe, 0)
CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
CGEvent.tapEnable(tap: probe, enable: true)

func postScroll(continuous: Bool) {
    guard
        let event = CGEvent(
            scrollWheelEvent2Source: nil,
            units: .pixel,
            wheelCount: 1,
            wheel1: 10,
            wheel2: 0,
            wheel3: 0
        )
    else {
        fail("could not create a scroll event")
    }
    event.location = CGPoint(x: 400, y: 300)
    event.setIntegerValueField(.scrollWheelEventIsContinuous, value: continuous ? 1 : 0)
    event.post(tap: .cghidEventTap)
}

// Baselines with no engine running.
postScroll(continuous: false)
RunLoop.current.run(until: Date().addingTimeInterval(0.35))
postScroll(continuous: true)
RunLoop.current.run(until: Date().addingTimeInterval(0.35))
guard let baselineWheel = deltas.last(where: { !$0.continuous }) else {
    fail("probe did not see the baseline wheel event")
}
guard let baselineContinuous = deltas.last(where: { $0.continuous }) else {
    fail("probe did not see the baseline continuous event")
}

let config = #"{"mappings":[],"scroll_speed":2.0}"#
let startJSON = String(cString: mbEngineStart(config)!)
print("engine:", startJSON)

postScroll(continuous: false)
RunLoop.current.run(until: Date().addingTimeInterval(0.35))
postScroll(continuous: true)
RunLoop.current.run(until: Date().addingTimeInterval(0.35))

let status = String(cString: mbEngineStatus()!)
print("status:", status)
print("deltas:", deltas)
_ = mbEngineStop()

guard deltas.count >= 2 else {
    fail("probe saw \(deltas.count) scroll events, expected at least 2")
}
guard let wheel = deltas.last(where: { !$0.continuous }) else {
    fail("probe did not see a discrete wheel event")
}
guard let trackpad = deltas.last(where: { $0.continuous }) else {
    fail("probe did not see a continuous event")
}
let expected = baselineWheel.value * 2.0
guard abs(wheel.value - expected) < 0.01 else {
    fail(
        "wheel delta was \(wheel.value), expected \(expected) from baseline \(baselineWheel.value)"
    )
}
guard abs(trackpad.value - baselineContinuous.value) < 0.01 else {
    fail(
        "continuous delta was \(trackpad.value), expected the untouched \(baselineContinuous.value)"
    )
}
guard status.contains(#""scroll_events_scaled":1"#) else {
    fail("engine did not report exactly one scaled scroll event")
}
guard status.contains(#""scroll_events_continuous":1"#) else {
    fail("engine did not report exactly one continuous scroll event")
}

print("PASS: wheel scrolling doubled; trackpad scrolling untouched")
