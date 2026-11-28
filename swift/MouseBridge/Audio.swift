// AudioBridge
//
// CoreAudio queries for the speaker keep-alive. This does not play anything:
// it only reports the current default output and whether any output-capable
// device is busy, so the Rust timer can decide whether a silent keep-alive is
// safe. Device selection lives in the Rust store; this file only reports what
// macOS has.

import CoreAudio
import Foundation

private func audioJSON(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

private func propertyAddress(
    _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain
    )
}

private func readUInt32(
    _ object: AudioObjectID,
    _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> UInt32? {
    var address = propertyAddress(selector, scope: scope)
    var value: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    let status = AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value)
    return status == noErr ? value : nil
}

private func readDeviceName(_ device: AudioDeviceID) -> String? {
    var address = propertyAddress(kAudioObjectPropertyName)
    var name: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    let status = AudioObjectGetPropertyData(device, &address, 0, nil, &size, &name)
    guard status == noErr, let name else { return nil }
    let value = name.takeRetainedValue() as String
    return value.isEmpty ? nil : value
}

private func defaultOutputDevice() -> AudioDeviceID? {
    var address = propertyAddress(kAudioHardwarePropertyDefaultOutputDevice)
    var device = AudioDeviceID(0)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let status = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &address,
        0,
        nil,
        &size,
        &device
    )
    guard status == noErr, device != 0 else { return nil }
    return device
}

private func allDevices() -> [AudioDeviceID] {
    var address = propertyAddress(kAudioHardwarePropertyDevices)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(
        AudioObjectID(kAudioObjectSystemObject),
        &address,
        0,
        nil,
        &size
    ) == noErr, size > 0 else {
        return []
    }

    let count = Int(size) / MemoryLayout<AudioDeviceID>.size
    var devices = [AudioDeviceID](repeating: 0, count: count)
    let result = devices.withUnsafeMutableBytes { buffer in
        AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            0,
            nil,
            &size,
            buffer.baseAddress!
        )
    }
    guard result == noErr else { return [] }
    return devices
}

private func isAlive(_ device: AudioDeviceID) -> Bool {
    readUInt32(device, kAudioDevicePropertyDeviceIsAlive).map { $0 != 0 } ?? false
}

private func hasOutput(_ device: AudioDeviceID) -> Bool {
    var address = propertyAddress(
        kAudioDevicePropertyStreams,
        scope: kAudioObjectPropertyScopeOutput
    )
    var size: UInt32 = 0
    let status = AudioObjectGetPropertyDataSize(device, &address, 0, nil, &size)
    return status == noErr && size > 0
}

private func isRunningSomewhere(_ device: AudioDeviceID) -> Bool {
    // Prefer the output scope: an active microphone on a combined device must
    // not make the speaker look busy. Global is the documented fallback for
    // drivers that do not expose the output scoped property.
    if let value = readUInt32(
        device,
        kAudioDevicePropertyDeviceIsRunningSomewhere,
        scope: kAudioObjectPropertyScopeOutput
    ) {
        return value != 0
    }
    if let value = readUInt32(device, kAudioDevicePropertyDeviceIsRunningSomewhere) {
        return value != 0
    }
    return false
}

@_cdecl("mb_audio_status")
public func mbAudioStatus() -> UnsafeMutablePointer<CChar>? {
    let defaultDevice = defaultOutputDevice()
    let defaultValue = defaultDevice.map { device -> [String: Any] in
        [
            "id": Int(device),
            "name": readDeviceName(device) ?? "",
            "alive": isAlive(device),
        ]
    }

    var outputs: [[String: Any]] = []
    var anyRunning = false
    for device in allDevices() where hasOutput(device) {
        let running = isRunningSomewhere(device)
        anyRunning = anyRunning || running
        outputs.append([
            "id": Int(device),
            "name": readDeviceName(device) ?? "",
            "running": running,
            "alive": isAlive(device),
        ])
    }

    var payload: [String: Any] = [
        "default_output_name": defaultValue?["name"] as? String ?? "",
        "default_output_alive": defaultValue?["alive"] as? Bool ?? false,
        "any_output_running": anyRunning,
        "outputs": outputs,
    ]
    if let defaultValue {
        payload["default_output_id"] = defaultValue["id"]
    }
    return audioJSON(payload)
}
