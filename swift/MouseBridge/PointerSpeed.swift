// PointerSpeedBridge
//
// macOS does not expose live mouse-pointer speed through a public API. The
// running HID event system exposes it as a fixed-point `HIDMouseAcceleration`
// property on each mouse service. Trackpads use a different property
// (`HIDTrackpadAcceleration`), so filtering on the acceleration type keeps
// this feature scoped to external mice.

import CoreFoundation
import Foundation

@_silgen_name("IOHIDEventSystemClientCreateWithType")
private func IOHIDEventSystemClientCreateWithType(
    _ allocator: CFAllocator?,
    _ type: Int32,
    _ attributes: CFDictionary?
) -> OpaquePointer?

@_silgen_name("IOHIDEventSystemClientCopyServices")
private func IOHIDEventSystemClientCopyServices(_ client: OpaquePointer) -> CFArray?

@_silgen_name("IOHIDServiceClientCopyProperty")
private func IOHIDServiceClientCopyProperty(
    _ service: OpaquePointer,
    _ key: CFString
) -> CFTypeRef?

@_silgen_name("IOHIDServiceClientSetProperty")
private func IOHIDServiceClientSetProperty(
    _ service: OpaquePointer,
    _ key: CFString,
    _ value: CFTypeRef
) -> UInt8

private let pointerFixedScale = 65536.0
private let accelerationTypeKey = "HIDPointerAccelerationType" as CFString
private let mouseAccelerationKey = "HIDMouseAcceleration" as CFString

private func pointerJSON(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

/// Services whose macOS acceleration type is the mouse type. Trackpads expose
/// `HIDTrackpadAcceleration` and are deliberately skipped.
private func mouseServices() -> [OpaquePointer] {
    guard
        let client = IOHIDEventSystemClientCreateWithType(kCFAllocatorDefault, 2, nil),
        let services = IOHIDEventSystemClientCopyServices(client)
    else {
        return []
    }

    var result: [OpaquePointer] = []
    let count = CFArrayGetCount(services)
    for index in 0..<count {
        guard let raw = CFArrayGetValueAtIndex(services, index) else { continue }
        let service = OpaquePointer(raw)
        guard
            let type = IOHIDServiceClientCopyProperty(service, accelerationTypeKey) as? String,
            type == "HIDMouseAcceleration"
        else {
            continue
        }
        result.append(service)
    }
    return result
}

private func currentPointerSpeed(from services: [OpaquePointer]) -> Double? {
    for service in services {
        guard
            let value = IOHIDServiceClientCopyProperty(service, mouseAccelerationKey)
                as? NSNumber
        else {
            continue
        }
        return value.doubleValue / pointerFixedScale
    }
    return nil
}

@_cdecl("mb_pointer_speed")
public func mbPointerSpeed() -> UnsafeMutablePointer<CChar>? {
    let services = mouseServices()
    guard let value = currentPointerSpeed(from: services) else {
        return pointerJSON(["available": false, "value": 1.5])
    }
    return pointerJSON(["available": true, "value": value])
}

@_cdecl("mb_set_pointer_speed")
public func mbSetPointerSpeed(_ speed: Double) -> UnsafeMutablePointer<CChar>? {
    let value = max(0.0, min(speed, 3.0))
    let fixed = Int32((value * pointerFixedScale).rounded())
    var applied = 0

    for service in mouseServices() {
        let property = NSNumber(value: fixed)
        if IOHIDServiceClientSetProperty(service, mouseAccelerationKey, property) != 0 {
            applied += 1
        }
    }

    return pointerJSON([
        "available": applied > 0,
        "applied": applied,
        "value": value,
    ])
}
