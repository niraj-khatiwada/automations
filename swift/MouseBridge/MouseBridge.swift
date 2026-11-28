// MouseBridge
//
// The macOS half of Automations' mouse engine. It owns a CGEvent tap that
// watches mouse buttons across the whole session, swallows the ones mapped in
// the UI, and posts the matching key press. The Rust app talks to it through
// the small C ABI declared in `include/mouse_bridge.h`.
//
// All configuration crosses the boundary as JSON so the UI can grow new
// triggers without a new Swift build each time. Strings returned to Rust are
// heap-allocated and must be released with `mb_free`.

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

// MARK: - Small helpers

private func cString(_ value: String) -> UnsafeMutablePointer<CChar>? {
    value.withCString { strdup($0) }
}

private func jsonString(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return cString("{}")
    }
    return cString(text)
}

private func nowMilliseconds() -> Int64 {
    Int64(Date().timeIntervalSince1970 * 1000)
}

private let debugLogging = ProcessInfo.processInfo.environment["MB_DEBUG"] == "1"

private func debugLog(_ message: @autoclosure () -> String) {
    guard debugLogging else { return }
    FileHandle.standardError.write(Data(("MouseBridge: " + message() + "\n").utf8))
}

private func permissionsSnapshot() -> [String: Any] {
    [
        "accessibility": AXIsProcessTrusted(),
        "input_monitoring": CGPreflightListenEventAccess(),
        "post_events": CGPreflightPostEventAccess(),
    ]
}

// MARK: - Mapping model

private struct LongPressAction {
    let keyCode: CGKeyCode
    let flags: CGEventFlags
    let threshold: TimeInterval
}

private struct Mapping {
    let id: String
    let button: Int
    let keyCode: CGKeyCode
    let flags: CGEventFlags
    let longPress: LongPressAction?
    let swallow: Bool
}

private func decodeMappings(_ text: String) -> [Mapping] {
    guard
        let data = text.data(using: .utf8),
        let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let rawMappings = root["mappings"] as? [[String: Any]]
    else {
        return []
    }

    return rawMappings.compactMap { raw in
        guard
            let id = raw["id"] as? String,
            let button = raw["button"] as? Int,
            let keyCode = raw["key_code"] as? Int,
            button >= 0, button <= 31,
            keyCode >= 0, keyCode <= 0xFF
        else {
            return nil
        }

        let flags: UInt64
        if let value = raw["flags"] as? NSNumber {
            flags = value.uint64Value
        } else {
            flags = 0
        }

        let longPress: LongPressAction? = (raw["long_press"] as? [String: Any]).flatMap { rawLong in
            guard
                let longKey = rawLong["key_code"] as? Int,
                longKey >= 0, longKey <= 0xFF,
                let rawFlags = rawLong["flags"] as? NSNumber
            else {
                return nil
            }
            let threshold = rawLong["threshold_ms"] as? Int ?? 500
            return LongPressAction(
                keyCode: CGKeyCode(longKey),
                flags: CGEventFlags(rawValue: rawFlags.uint64Value),
                threshold: TimeInterval(max(50, min(threshold, 5000))) / 1000.0
            )
        }

        let mapping = Mapping(
            id: id,
            button: button,
            keyCode: CGKeyCode(keyCode),
            flags: CGEventFlags(rawValue: flags),
            longPress: longPress,
            swallow: raw["swallow"] as? Bool ?? true
        )
        if let longPress {
            debugLog(
                "mapping id=\(mapping.id) button=\(button) short=\(keyCode) long=\(longPress.keyCode) threshold=\(longPress.threshold)"
            )
        } else {
            debugLog("mapping id=\(mapping.id) button=\(button) short=\(keyCode) long=none")
        }
        return mapping
    }
}

private func decodeScrollSpeed(_ text: String) -> Double {
    guard
        let data = text.data(using: .utf8),
        let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let raw = root["scroll_speed"] as? NSNumber
    else {
        return 1.0
    }
    return max(0.25, min(raw.doubleValue, 3.0))
}

// MARK: - Engine

private final class MouseEngine {
    static let shared = MouseEngine()

    private let lock = NSLock()

    // Shared state, guarded by `lock`.
    private var mappingsByButton: [Int: Mapping] = [:]
    private var counts: [String: Int] = [:]
    private var lastFired: [String: Int64] = [:]
    private var running = false
    private var tapActive = false
    private var engineError: String?
    private var tapDisabledCount = 0
    private var firedTotal = 0
    private var mouseEventsSeen = 0
    private var keyPosts = 0
    private var scrollSpeed = 1.0
    private var scrollEventsSeen = 0
    private var scrollEventsScaled = 0
    private var scrollEventsContinuous = 0
    private var lastKeyCode = 0
    private var lastKeyDownAt: CFAbsoluteTime?
    private var lastKeyHoldMs: Int64?

    // Tap thread state. `runLoop` and `tap` are only written by the tap thread
    // and read by `stop()` under the lock.
    private var thread: Thread?
    private var runLoop: CFRunLoop?
    private var tap: CFMachPort?
    private var startSignal: DispatchSemaphore?
    private var stopSignal: DispatchSemaphore?

    // Only touched by the tap thread.
    private var swallowedButtons: Set<Int> = []
    private var scrollLineRemainderY = 0.0
    private var scrollLineRemainderX = 0.0
    private var scrollLineSignY = 0
    private var scrollLineSignX = 0

    private struct HeldKey {
        let keyCode: CGKeyCode
        let flags: CGEventFlags
    }

    private struct PressState {
        let mapping: Mapping
        let timer: CFRunLoopTimer
        var longFired: Bool
        /// Set when the long-press shortcut is down. The key stays down until
        /// the mouse button is released, which lets hold-to-dictate apps (Hex,
        /// for example) record for the whole hold.
        var heldKey: HeldKey?
    }

    private var presses: [Int: PressState] = [:]

    private func withLock<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    // MARK: Lifecycle

    func start(configJSON: String) -> [String: Any] {
        stop()
        clearPresses()

        let mappings = decodeMappings(configJSON)
        let scrollSpeed = decodeScrollSpeed(configJSON)
        let scrollActive = abs(scrollSpeed - 1.0) > 0.0001
        guard !mappings.isEmpty || scrollActive else {
            withLock {
                engineError = "no_mappings"
                running = false
                tapActive = false
            }
            return snapshot()
        }

        guard AXIsProcessTrusted() else {
            withLock {
                engineError = "accessibility_required"
                running = false
                tapActive = false
                mappingsByButton = [:]
            }
            return snapshot()
        }

        let byButton = Dictionary(mappings.map { ($0.button, $0) }, uniquingKeysWith: { first, _ in first })
        let startSignal = DispatchSemaphore(value: 0)

        withLock {
            mappingsByButton = byButton
            counts = [:]
            lastFired = [:]
            firedTotal = 0
            tapDisabledCount = 0
            mouseEventsSeen = 0
            keyPosts = 0
            self.scrollSpeed = scrollSpeed
            scrollEventsSeen = 0
            scrollEventsScaled = 0
            scrollEventsContinuous = 0
            lastKeyCode = 0
            lastKeyDownAt = nil
            lastKeyHoldMs = nil
            engineError = nil
            running = true
            tapActive = false
            self.startSignal = startSignal
            stopSignal = DispatchSemaphore(value: 0)
        }

        let thread = Thread { [weak self] in
            self?.runEventTap(startSignal: startSignal)
        }
        thread.name = "com.nirajkhatiwada.automations.mouse-tap"
        thread.qualityOfService = .userInteractive
        thread.stackSize = 1 << 20

        withLock { self.thread = thread }
        thread.start()

        if startSignal.wait(timeout: .now() + 3) == .timedOut {
            withLock {
                engineError = "event_tap_start_timeout"
                running = false
                tapActive = false
            }
            stop()
        }

        return snapshot()
    }

    func stop() {
        let pending: (Thread?, CFRunLoop?, CFMachPort?, DispatchSemaphore?) = withLock {
            let thread = self.thread
            let loop = self.runLoop
            let tap = self.tap
            let signal = self.stopSignal
            if thread != nil {
                running = false
                tapActive = false
            }
            return (thread, loop, tap, signal)
        }

        guard pending.0 != nil else {
            // No tap thread to clean up, but a shortcut may still be held if
            // the thread died unexpectedly.
            clearPresses()
            withLock {
                thread = nil
                runLoop = nil
                tap = nil
                startSignal = nil
                stopSignal = nil
            }
            return
        }

        if let tap = pending.2 {
            CGEvent.tapEnable(tap: tap, enable: false)
        }
        if let loop = pending.1 {
            CFRunLoopStop(loop)
        }
        if let signal = pending.3 {
            _ = signal.wait(timeout: .now() + 3)
        }

        withLock {
            thread = nil
            runLoop = nil
            tap = nil
            startSignal = nil
            stopSignal = nil
            running = false
            tapActive = false
            scrollSpeed = 1.0
            swallowedButtons = []
        }
    }

    // MARK: Tap thread

    private func runEventTap(startSignal: DispatchSemaphore) {
        let mask =
            (CGEventMask(1) << CGEventType.otherMouseDown.rawValue)
            | (CGEventMask(1) << CGEventType.otherMouseUp.rawValue)
            | (CGEventMask(1) << CGEventType.scrollWheel.rawValue)

        debugLog("creating event tap, mask=\(mask)")
        guard
            let tap = CGEvent.tapCreate(
                tap: .cgSessionEventTap,
                place: .headInsertEventTap,
                options: .defaultTap,
                eventsOfInterest: mask,
                callback: mouseTapCallback,
                userInfo: Unmanaged.passUnretained(self).toOpaque()
            )
        else {
            withLock {
                engineError = "event_tap_unavailable"
                running = false
                tapActive = false
            }
            startSignal.signal()
            return
        }

        let loop = CFRunLoopGetCurrent()
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0)
        CFRunLoopAddSource(loop, source, .commonModes)
        CGEvent.tapEnable(tap: tap, enable: true)

        withLock {
            self.tap = tap
            self.runLoop = loop
            self.tapActive = true
            self.swallowedButtons = []
        }
        debugLog("event tap installed")
        startSignal.signal()

        CFRunLoopRun()

        clearPresses()
        CGEvent.tapEnable(tap: tap, enable: false)
        CFRunLoopRemoveSource(loop, source, .commonModes)
        CFMachPortInvalidate(tap)

        withLock {
            self.tap = nil
            self.runLoop = nil
            self.tapActive = false
            self.running = false
            self.swallowedButtons = []
            self.stopSignal?.signal()
        }
    }

    // MARK: Event handling

    fileprivate func handle(type: CGEventType, event: CGEvent) -> Unmanaged<CGEvent>? {
        switch type {
        case .tapDisabledByTimeout, .tapDisabledByUserInput:
            // A disabled tap will not see the matching mouse-up, so release
            // any shortcut we are holding instead of leaving it stuck down.
            releaseHeldKeys()
            withLock {
                tapDisabledCount += 1
                if let tap = tap {
                    CGEvent.tapEnable(tap: tap, enable: true)
                }
            }
            return Unmanaged.passUnretained(event)

        case .otherMouseDown:
            let button = Int(event.getIntegerValueField(.mouseEventButtonNumber))
            withLock { mouseEventsSeen += 1 }
            debugLog("otherMouseDown button=\(button) mapped=\(withLock { mappingsByButton[button] != nil })")
            guard let mapping = withLock({ mappingsByButton[button] }) else {
                return Unmanaged.passUnretained(event)
            }

            if mapping.longPress != nil {
                // Wait for the threshold before deciding between the short
                // and long action. The down event is already swallowed.
                if let stale = presses.removeValue(forKey: button) {
                    CFRunLoopTimerInvalidate(stale.timer)
                    if let held = stale.heldKey {
                        releaseKey(keyCode: held.keyCode, flags: held.flags)
                    }
                }
                beginLongPress(button: button, mapping: mapping)
                return mapping.swallow ? nil : Unmanaged.passUnretained(event)
            }

            recordFire(mapping)
            postKey(keyCode: mapping.keyCode, flags: mapping.flags)
            if mapping.swallow {
                withLock { _ = swallowedButtons.insert(button) }
            }
            return mapping.swallow ? nil : Unmanaged.passUnretained(event)

        case .otherMouseUp:
            let button = Int(event.getIntegerValueField(.mouseEventButtonNumber))
            if let state = presses.removeValue(forKey: button) {
                CFRunLoopTimerInvalidate(state.timer)
                if !state.longFired {
                    // Released before the threshold: this was a normal click.
                    recordFire(state.mapping)
                    postKey(keyCode: state.mapping.keyCode, flags: state.mapping.flags)
                } else if let held = state.heldKey {
                    // End the held shortcut so hold-to-dictate apps stop and
                    // transcribe.
                    releaseKey(keyCode: held.keyCode, flags: held.flags)
                }
                debugLog("otherMouseUp button=\(button) long=\(state.longFired)")
                return state.mapping.swallow ? nil : Unmanaged.passUnretained(event)
            }

            let shouldSwallow = withLock { swallowedButtons.remove(button) != nil }
            return shouldSwallow ? nil : Unmanaged.passUnretained(event)

        case .scrollWheel:
            return handleScroll(event)

        default:
            return Unmanaged.passUnretained(event)
        }
    }

    /// Scale discrete wheel events. Continuous events come from the built-in
    /// trackpad (and Magic Mouse), so they are passed through untouched.
    private func handleScroll(_ event: CGEvent) -> Unmanaged<CGEvent>? {
        let continuous = event.getIntegerValueField(.scrollWheelEventIsContinuous) != 0
        let speed = withLock { scrollSpeed }

        withLock {
            scrollEventsSeen += 1
            if continuous {
                scrollEventsContinuous += 1
            }
        }

        guard !continuous, abs(speed - 1.0) > 0.0001 else {
            return Unmanaged.passUnretained(event)
        }

        let pointY = event.getDoubleValueField(.scrollWheelEventPointDeltaAxis1)
        let pointX = event.getDoubleValueField(.scrollWheelEventPointDeltaAxis2)
        let fixedY = event.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1)
        let fixedX = event.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis2)
        let lineY = event.getIntegerValueField(.scrollWheelEventDeltaAxis1)
        let lineX = event.getIntegerValueField(.scrollWheelEventDeltaAxis2)

        guard
            pointY != 0 || pointX != 0 || fixedY != 0 || fixedX != 0
                || lineY != 0 || lineX != 0
        else {
            return Unmanaged.passUnretained(event)
        }

        event.setDoubleValueField(
            .scrollWheelEventPointDeltaAxis1,
            value: pointY * speed
        )
        event.setDoubleValueField(
            .scrollWheelEventPointDeltaAxis2,
            value: pointX * speed
        )
        event.setDoubleValueField(
            .scrollWheelEventFixedPtDeltaAxis1,
            value: fixedY * speed
        )
        event.setDoubleValueField(
            .scrollWheelEventFixedPtDeltaAxis2,
            value: fixedX * speed
        )

        let scaledLineY = scaledLineDelta(
            lineY,
            speed: speed,
            remainder: &scrollLineRemainderY,
            lastSign: &scrollLineSignY
        )
        let scaledLineX = scaledLineDelta(
            lineX,
            speed: speed,
            remainder: &scrollLineRemainderX,
            lastSign: &scrollLineSignX
        )
        event.setIntegerValueField(.scrollWheelEventDeltaAxis1, value: scaledLineY)
        event.setIntegerValueField(.scrollWheelEventDeltaAxis2, value: scaledLineX)

        withLock { scrollEventsScaled += 1 }
        debugLog(
            "scaled scroll point=(\(pointY),\(pointX)) -> (\(pointY * speed),\(pointX * speed)) line=(\(lineY),\(lineX)) -> (\(scaledLineY),\(scaledLineX)) speed=\(speed)"
        )
        return Unmanaged.passUnretained(event)
    }

    /// Integer line deltas cannot represent 0.5 of a notch, so carry the
    /// fraction to the next event. A direction change starts a fresh carry.
    private func scaledLineDelta(
        _ delta: Int64,
        speed: Double,
        remainder: inout Double,
        lastSign: inout Int
    ) -> Int64 {
        guard delta != 0 else {
            remainder = 0
            lastSign = 0
            return 0
        }
        let sign = delta > 0 ? 1 : -1
        if sign != lastSign {
            remainder = 0
            lastSign = sign
        }
        let scaled = Double(delta) * speed + remainder
        let whole = scaled.rounded(.towardZero)
        remainder = scaled - whole
        return Int64(whole)
    }

    private func recordFire(_ mapping: Mapping) {
        withLock {
            counts[mapping.id, default: 0] += 1
            lastFired[mapping.id] = nowMilliseconds()
            firedTotal += 1
        }
    }

    private func beginLongPress(button: Int, mapping: Mapping) {
        guard let action = mapping.longPress else { return }
        let timer = CFRunLoopTimerCreateWithHandler(
            kCFAllocatorDefault,
            CFAbsoluteTimeGetCurrent() + action.threshold,
            0,
            0,
            0
        ) { [weak self] _ in
            self?.longPressElapsed(button: button)
        }
        guard let timer else { return }
        CFRunLoopAddTimer(CFRunLoopGetCurrent(), timer, .commonModes)
        presses[button] = PressState(mapping: mapping, timer: timer, longFired: false)
        debugLog("armed long press button=\(button) threshold=\(action.threshold)")
    }

    private func longPressElapsed(button: Int) {
        guard
            var state = presses[button],
            !state.longFired,
            let action = state.mapping.longPress
        else {
            return
        }
        state.longFired = true
        CFRunLoopTimerInvalidate(state.timer)
        recordFire(state.mapping)
        // Long press is a hold, not a tap: press the shortcut now and keep it
        // down until the mouse button is released. Hold-to-dictate apps need
        // the key held for the duration of the recording.
        holdKey(keyCode: action.keyCode, flags: action.flags)
        state.heldKey = HeldKey(keyCode: action.keyCode, flags: action.flags)
        presses[button] = state
        debugLog("fired long press button=\(button) keyCode=\(action.keyCode)")
    }

    private func clearPresses() {
        for (_, state) in presses {
            CFRunLoopTimerInvalidate(state.timer)
            if let held = state.heldKey {
                releaseKey(keyCode: held.keyCode, flags: held.flags)
            }
        }
        presses.removeAll()
    }

    /// Release every held shortcut but keep the press bookkeeping so a later
    /// mouse-up is still swallowed correctly.
    private func releaseHeldKeys() {
        for button in presses.keys {
            guard var state = presses[button], let held = state.heldKey else {
                continue
            }
            state.heldKey = nil
            presses[button] = state
            releaseKey(keyCode: held.keyCode, flags: held.flags)
            debugLog("released held key after tap disable button=\(button)")
        }
    }

    private func postKey(keyCode: CGKeyCode, flags: CGEventFlags) {
        guard CGPreflightPostEventAccess() else {
            withLock { engineError = "post_events_denied" }
            return
        }
        let source = CGEventSource(stateID: .hidSystemState)

        guard
            let down = keyEvent(source: source, keyCode: keyCode, keyDown: true, flags: flags),
            let up = keyEvent(source: source, keyCode: keyCode, keyDown: false, flags: flags)
        else {
            withLock { engineError = "key_event_creation_failed" }
            return
        }

        pressModifiers(for: flags, source: source)
        down.post(tap: .cghidEventTap)
        up.post(tap: .cghidEventTap)
        releaseModifiers(for: flags, source: source)
        countKeyPost(keyCode, flags: flags)
    }

    /// Press the shortcut and leave it down. The matching `releaseKey` is sent
    /// on mouse-up.
    private func holdKey(keyCode: CGKeyCode, flags: CGEventFlags) {
        guard CGPreflightPostEventAccess() else {
            withLock { engineError = "post_events_denied" }
            return
        }
        let source = CGEventSource(stateID: .hidSystemState)

        guard let down = keyEvent(source: source, keyCode: keyCode, keyDown: true, flags: flags)
        else {
            withLock { engineError = "key_event_creation_failed" }
            return
        }

        pressModifiers(for: flags, source: source)
        down.post(tap: .cghidEventTap)
        withLock { lastKeyDownAt = CFAbsoluteTimeGetCurrent() }
        countKeyPost(keyCode, flags: flags, held: true)
    }

    private func releaseKey(keyCode: CGKeyCode, flags: CGEventFlags) {
        guard CGPreflightPostEventAccess() else {
            withLock { engineError = "post_events_denied" }
            return
        }
        let source = CGEventSource(stateID: .hidSystemState)

        // Release the key while the modifiers are still down, then release the
        // modifiers, exactly like a physical shortcut.
        let up = keyEvent(source: source, keyCode: keyCode, keyDown: false, flags: flags)
        up?.post(tap: .cghidEventTap)
        releaseModifiers(for: flags, source: source)
        withLock {
            if let downAt = lastKeyDownAt {
                lastKeyHoldMs = Int64((CFAbsoluteTimeGetCurrent() - downAt) * 1000)
                lastKeyDownAt = nil
            }
        }
        debugLog("released keyCode=\(keyCode) flags=\(flags.rawValue)")
    }

    private func keyEvent(
        source: CGEventSource?,
        keyCode: CGKeyCode,
        keyDown: Bool,
        flags: CGEventFlags
    ) -> CGEvent? {
        guard let event = CGEvent(
            keyboardEventSource: source,
            virtualKey: keyCode,
            keyDown: keyDown
        ) else {
            return nil
        }
        event.flags = flags
        event.setIntegerValueField(.keyboardEventAutorepeat, value: 0)
        return event
    }

    private static let modifierKeys: [(CGEventFlags, CGKeyCode)] = [
        (.maskControl, 0x3B),
        (.maskAlternate, 0x3A),
        (.maskShift, 0x38),
        (.maskCommand, 0x37),
    ]

    /// Global-hotkey consumers (including dictation apps) can require the
    /// modifier to be down, not just present in the key event's flags.
    private func pressModifiers(for flags: CGEventFlags, source: CGEventSource?) {
        for (mask, keyCode) in Self.modifierKeys where flags.contains(mask) {
            guard let event = keyEvent(source: source, keyCode: keyCode, keyDown: true, flags: flags)
            else {
                continue
            }
            event.post(tap: .cghidEventTap)
        }
    }

    private func releaseModifiers(for flags: CGEventFlags, source: CGEventSource?) {
        var remainingFlags = flags
        for (mask, keyCode) in Self.modifierKeys.reversed() where flags.contains(mask) {
            remainingFlags.remove(mask)
            guard
                let event = keyEvent(
                    source: source,
                    keyCode: keyCode,
                    keyDown: false,
                    flags: remainingFlags
                )
            else {
                continue
            }
            event.post(tap: .cghidEventTap)
        }
    }

    private func countKeyPost(_ keyCode: CGKeyCode, flags: CGEventFlags, held: Bool = false) {
        withLock {
            keyPosts += 1
            lastKeyCode = Int(keyCode)
            if engineError == "post_events_denied" {
                engineError = nil
            }
        }
        debugLog(
            "posted keyCode=\(keyCode) flags=\(flags.rawValue)\(held ? " (holding)" : "")"
        )
    }

    // MARK: Status

    func snapshot() -> [String: Any] {
        let permissions = permissionsSnapshot()
        return withLock {
            var payload: [String: Any] = [
                "running": running,
                "tap_active": tapActive,
                "trusted": permissions["accessibility"]!,
                "input_monitoring": permissions["input_monitoring"]!,
                "post_events": permissions["post_events"]!,
                "counts": counts,
                "last_fired_ms": lastFired,
                "fired_total": firedTotal,
                "tap_disabled_count": tapDisabledCount,
                "mouse_events_seen": mouseEventsSeen,
                "key_posts": keyPosts,
                "scroll_speed": scrollSpeed,
                "scroll_events_seen": scrollEventsSeen,
                "scroll_events_scaled": scrollEventsScaled,
                "scroll_events_continuous": scrollEventsContinuous,
                "last_key_code": lastKeyCode,
                "last_key_hold_ms": lastKeyHoldMs ?? 0,
            ]
            if let engineError {
                payload["error"] = engineError
            } else {
                payload["error"] = NSNull()
            }
            return payload
        }
    }
}

// MARK: - C callback

private let mouseTapCallback: CGEventTapCallBack = { _, type, event, refcon in
    guard let refcon else {
        return Unmanaged.passUnretained(event)
    }
    let engine = Unmanaged<MouseEngine>.fromOpaque(refcon).takeUnretainedValue()
    return engine.handle(type: type, event: event)
}

// MARK: - C ABI

@_cdecl("mb_version")
public func mbVersion() -> UnsafeMutablePointer<CChar>? {
    cString("0.1.0")
}

@_cdecl("mb_free")
public func mbFree(_ pointer: UnsafeMutablePointer<CChar>?) {
    free(pointer)
}

@_cdecl("mb_permissions")
public func mbPermissions() -> UnsafeMutablePointer<CChar>? {
    jsonString(permissionsSnapshot())
}

@_cdecl("mb_request_permission")
public func mbRequestPermission(_ kind: Int32) -> UnsafeMutablePointer<CChar>? {
    switch kind {
    case 0:
        let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(options)
    case 1:
        _ = CGRequestListenEventAccess()
    case 2:
        _ = CGRequestPostEventAccess()
    default:
        break
    }
    return jsonString(permissionsSnapshot())
}

@_cdecl("mb_open_settings")
public func mbOpenSettings(_ kind: Int32) {
    let panes: [String]
    switch kind {
    case 0:
        panes = [
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        ]
    case 1:
        panes = [
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ListenEvent",
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent",
        ]
    case 2:
        // Post-event access is managed next to Accessibility in System Settings.
        panes = [
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        ]
    default:
        return
    }

    func open() {
        for pane in panes {
            guard let url = URL(string: pane) else { continue }
            if NSWorkspace.shared.open(url) {
                return
            }
        }
    }

    if Thread.isMainThread {
        open()
    } else {
        DispatchQueue.main.async(execute: open)
    }
}

@_cdecl("mb_engine_start")
public func mbEngineStart(_ configJSON: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? {
    let config = configJSON.map { String(cString: $0) } ?? "{}"
    return jsonString(MouseEngine.shared.start(configJSON: config))
}

@_cdecl("mb_engine_stop")
public func mbEngineStop() -> UnsafeMutablePointer<CChar>? {
    MouseEngine.shared.stop()
    return jsonString(MouseEngine.shared.snapshot())
}

@_cdecl("mb_engine_status")
public func mbEngineStatus() -> UnsafeMutablePointer<CChar>? {
    jsonString(MouseEngine.shared.snapshot())
}
