// MouseDevicesBridge
//
// Lists external pointing devices through IOKit HID. Button mappings are
// global, so this is informational: which mouse macOS currently sees, whether
// it arrived over Bluetooth or USB, and (when the device exposes it) the
// battery percentage.

import Foundation
import IOKit
import IOKit.hid

private func mouseJSON(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

private func property(_ service: io_object_t, _ key: String) -> Any? {
    IORegistryEntryCreateCFProperty(
        service,
        key as CFString,
        kCFAllocatorDefault,
        0
    )?.takeRetainedValue()
}

private func stringProperty(_ service: io_object_t, _ key: String) -> String {
    (property(service, key) as? String) ?? ""
}

private func intProperty(_ service: io_object_t, _ key: String) -> Int? {
    if let number = property(service, key) as? NSNumber {
        return number.intValue
    }
    return nil
}

private func isMouse(_ service: io_object_t) -> Bool {
    let page = intProperty(service, "PrimaryUsagePage") ?? -1
    let usage = intProperty(service, "PrimaryUsage") ?? -1
    if page == 1 && usage == 2 {
        return true
    }
    guard let pairs = property(service, "DeviceUsagePairs") as? [[String: Any]] else {
        return false
    }
    return pairs.contains { pair in
        (pair["DeviceUsagePage"] as? Int) == 1 && (pair["DeviceUsage"] as? Int) == 2
    }
}

private func isBuiltIn(_ service: io_object_t, product: String, transport: String) -> Bool {
    if let builtIn = property(service, "BuiltIn") as? Bool, builtIn {
        return true
    }
    let transport = transport.lowercased()
    if ["fifo", "spi", "i2c", "builtin", "built-in"].contains(transport) {
        return true
    }
    return product.lowercased().contains("internal")
}

private func parsePercent(_ value: Any?) -> Int? {
    switch value {
    case let number as NSNumber:
        let percent = number.intValue
        return (0...100).contains(percent) ? percent : nil
    case let text as String:
        let digits = text.filter(\.isNumber)
        guard !digits.isEmpty, let percent = Int(digits), (0...100).contains(percent) else {
            return nil
        }
        return percent
    default:
        return nil
    }
}

private func batteryInfo(_ service: io_object_t) -> (percent: Int?, charging: Bool) {
    var current: io_object_t = service
    IOObjectRetain(current)
    defer { IOObjectRelease(current) }

    for _ in 0..<6 {
        if let percent = parsePercent(property(current, "BatteryPercent")) {
            let status = stringProperty(current, "BatteryStatus").lowercased()
            let charging = status.contains("charging") || status.contains("ac power")
            return (percent, charging)
        }
        if let level = intProperty(current, "BatteryLevel"), (0...100).contains(level) {
            let status = stringProperty(current, "BatteryStatus").lowercased()
            let charging = status.contains("charging") || status.contains("ac power")
            return (level, charging)
        }

        var parent: io_object_t = 0
        guard IORegistryEntryGetParentEntry(current, kIOServicePlane, &parent) == KERN_SUCCESS
        else {
            break
        }
        IOObjectRelease(current)
        current = parent
    }

    return (nil, false)
}

private func connectionLabel(name: String, transport: String) -> String {
    let transport = transport.lowercased()
    if transport.contains("bluetooth") {
        return "Bluetooth"
    }
    if transport.contains("usb") {
        let name = name.lowercased()
        if name.contains("receiver") || name.contains("wireless") || name.contains("dongle") {
            return "USB receiver"
        }
        return "USB"
    }
    return transport.isEmpty ? "Connected" : transport
}

@_cdecl("mb_mouse_devices")
public func mbMouseDevices() -> UnsafeMutablePointer<CChar>? {
    let matching = IOServiceMatching(kIOHIDDeviceKey) as NSDictionary

    var iterator: io_iterator_t = 0
    guard IOServiceGetMatchingServices(kIOMainPortDefault, matching, &iterator) == KERN_SUCCESS
    else {
        return mouseJSON(["devices": []])
    }
    defer { IOObjectRelease(iterator) }

    var devices: [[String: Any]] = []
    var seen = Set<String>()

    while case let service = IOIteratorNext(iterator), service != 0 {
        defer { IOObjectRelease(service) }

        let product = stringProperty(service, "Product")
        let transport = stringProperty(service, "Transport")
        guard isMouse(service) else { continue }
        guard !isBuiltIn(service, product: product, transport: transport) else { continue }

        let name = product.isEmpty ? "Mouse" : product
        let location = intProperty(service, "LocationID") ?? 0
        let key = "\(name)|\(transport)|\(location)"
        guard !seen.contains(key) else { continue }
        seen.insert(key)

        let battery = batteryInfo(service)
        let bluetooth = transport.lowercased().contains("bluetooth")
        var entry: [String: Any] = [
            "name": name,
            "transport": transport,
            "connection": connectionLabel(name: name, transport: transport),
            "bluetooth": bluetooth,
            "charging": battery.charging,
            "vendor_id": intProperty(service, "VendorID") ?? 0,
            "product_id": intProperty(service, "ProductID") ?? 0,
            "location_id": location,
        ]
        if let percent = battery.percent {
            entry["battery"] = percent
        } else {
            entry["battery"] = NSNull()
        }
        devices.append(entry)
    }

    return mouseJSON(["devices": devices])
}
