// CleanMicBridge
//
// CoreAudio HALOutput capture & virtual-microphone playback bridge for the
// global fast-dpdfnet Microphone pipeline. Captures raw audio from the active
// macOS physical microphone on-demand (zero persistent mic indicator when idle),
// streams denoised audio into our custom "fast-dpdfnet Clean Mic" HAL driver,
// and routes macOS global default input to it cleanly with automatic fallback.

import AppKit
import AudioToolbox
import AVFoundation
import CoreAudio
import Foundation
import os.log

private let cleanMicOSLog = OSLog(
    subsystem: "com.nirajkhatiwada.ai-automations.clean-mic",
    category: "bridge"
)

private enum CleanMicLogger {
    private static let queue = DispatchQueue(
        label: "com.nirajkhatiwada.ai-automations.clean-mic.log",
        qos: .utility
    )
    private static let formatter: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()
    private static let logURL: URL? = {
        guard let lib = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask).first else {
            return nil
        }
        return lib.appendingPathComponent("Logs/Automations/clean-mic.log", isDirectory: false)
    }()
    private static var ensuredDir = false

    static func write(_ message: String, error: Bool = false) {
        os_log("%{public}@", log: cleanMicOSLog, type: error ? .error : .info, message)
        guard let url = logURL else { return }
        let stamp = formatter.string(from: Date())
        let level = error ? "ERROR" : "INFO"
        let line = "\(stamp) [\(level)] \(message)\n"
        queue.async {
            let fm = FileManager.default
            if !ensuredDir {
                try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                ensuredDir = true
            }
            if let attrs = try? fm.attributesOfItem(atPath: url.path),
               let size = (attrs[.size] as? NSNumber)?.intValue,
               size > 262_144,
               let data = try? Data(contentsOf: url),
               data.count > 131_072 {
                let tail = data.suffix(131_072)
                try? tail.write(to: url, options: .atomic)
            }
            guard let bytes = line.data(using: .utf8) else { return }
            if fm.fileExists(atPath: url.path) {
                if let handle = try? FileHandle(forWritingTo: url) {
                    _ = try? handle.seekToEnd()
                    try? handle.write(contentsOf: bytes)
                    try? handle.close()
                }
            } else {
                try? bytes.write(to: url, options: .atomic)
            }
        }
    }
}

public typealias CleanMicPushInputFn = @convention(c) (
    UnsafePointer<Float>,
    UInt32,
    Double
) -> Void

public typealias CleanMicPullOutputFn = @convention(c) (
    UnsafeMutablePointer<Float>,
    UInt32,
    Double
) -> Void

public typealias CleanMicShutdownFn = @convention(c) () -> Void

private func cleanMicJSON(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

private let cleanMicUID = "com.nirajkhatiwada.ai-automations.clean-mic"
private let cleanMicName = "Clean Mic"
private let cleanMicDriverBundleID = "com.nirajkhatiwada.ai-automations.clean-mic-driver"
private let cleanMicDriverName = "AutomationsCleanMic.driver"
private let halPluginsDir = "/Library/Audio/Plug-Ins/HAL"

private let propCleanMicActive: AudioObjectPropertySelector = 0x636d6163       // 'cmac'
private let propCleanMicHeartbeat: AudioObjectPropertySelector = 0x636d6862    // 'cmhb'
private let propCleanMicInputReaders: AudioObjectPropertySelector = 0x636d6972 // 'cmir'
private let propCleanMicVersion: AudioObjectPropertySelector = 0x636d7672      // 'cmvr'
private let propCleanMicDeviceName: AudioObjectPropertySelector = 0x636d6e6d   // 'cmnm'
private let propCleanMicPushAudio: AudioObjectPropertySelector = 0x636d7061    // 'cmpa'

private func cleanMicDisplayName(forPhysicalName physicalName: String) -> String {
    _ = physicalName
    return cleanMicName
}

struct AudioDevInfo {
    let id: AudioDeviceID
    let uid: String
    let name: String
    let transport: UInt32
    let alive: Bool
    let hidden: Bool
    let inputChannels: UInt32
    let outputChannels: UInt32
    let sampleRate: Double

    var hasInput: Bool { inputChannels > 0 }
    var hasOutput: Bool { outputChannels > 0 }

    var isVirtualMicCandidate: Bool {
        guard alive && hasInput else { return false }
        return uid == cleanMicUID
            || name == cleanMicName
            || name == "fast-dpdfnet Clean Mic"
            || name.hasPrefix("Clean Mic (")
    }

    var driverKind: String? {
        if isVirtualMicCandidate {
            return "clean_mic"
        }
        return nil
    }

    var isExcludedFromPhysicalCapture: Bool {
        if isVirtualMicCandidate {
            return true
        }
        if transport == kAudioDeviceTransportTypeVirtual {
            return true
        }
        let lower = name.lowercased()
        return lower.contains("blackhole")
            || lower.contains("fast-dpdfnet")
            || lower.contains("clean mic")
            || lower.contains("parrotaudio")
            || lower.contains("soundflower")
            || lower.contains("loopback")
            || lower.contains("hex microphone")
    }
}

private func propAddr(
    _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal,
    element: AudioObjectPropertyElement = kAudioObjectPropertyElementMain
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: element)
}

private func readUInt32Prop(
    _ object: AudioObjectID,
    _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> UInt32? {
    var addr = propAddr(selector, scope: scope)
    var val: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    let st = AudioObjectGetPropertyData(object, &addr, 0, nil, &size, &val)
    return st == noErr ? val : nil
}

private func readFloat64Prop(
    _ object: AudioObjectID,
    _ selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> Double? {
    var addr = propAddr(selector, scope: scope)
    var val: Float64 = 0
    var size = UInt32(MemoryLayout<Float64>.size)
    let st = AudioObjectGetPropertyData(object, &addr, 0, nil, &size, &val)
    return st == noErr ? val : nil
}

private func readStringProp(
    _ object: AudioObjectID,
    _ selector: AudioObjectPropertySelector
) -> String? {
    var addr = propAddr(selector)
    var cfStr: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    let st = AudioObjectGetPropertyData(object, &addr, 0, nil, &size, &cfStr)
    guard st == noErr, let cfStr else { return nil }
    return cfStr.takeRetainedValue() as String
}

private func channelCount(_ device: AudioDeviceID, scope: AudioObjectPropertyScope) -> UInt32 {
    var addr = propAddr(kAudioDevicePropertyStreamConfiguration, scope: scope)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(device, &addr, 0, nil, &size) == noErr, size > 0 else {
        return 0
    }
    let raw = UnsafeMutableRawPointer.allocate(
        byteCount: Int(size),
        alignment: MemoryLayout<AudioBufferList>.alignment
    )
    defer { raw.deallocate() }
    guard AudioObjectGetPropertyData(device, &addr, 0, nil, &size, raw) == noErr else {
        return 0
    }
    let abl = raw.assumingMemoryBound(to: AudioBufferList.self)
    let buffers = UnsafeMutableAudioBufferListPointer(abl)
    var total: UInt32 = 0
    for buf in buffers {
        total += buf.mNumberChannels
    }
    return total
}

private func deviceInfo(forID id: AudioDeviceID) -> AudioDevInfo? {
    guard id != 0 else { return nil }
    let uid = readStringProp(id, kAudioDevicePropertyDeviceUID) ?? ""
    let name = readStringProp(id, kAudioObjectPropertyName) ?? ""
    guard !uid.isEmpty || !name.isEmpty else { return nil }
    return AudioDevInfo(
        id: id,
        uid: uid,
        name: name,
        transport: readUInt32Prop(id, kAudioDevicePropertyTransportType) ?? 0,
        alive: (readUInt32Prop(id, kAudioDevicePropertyDeviceIsAlive) ?? 0) != 0,
        hidden: (readUInt32Prop(id, kAudioDevicePropertyIsHidden) ?? 0) != 0,
        inputChannels: channelCount(id, scope: kAudioObjectPropertyScopeInput),
        outputChannels: channelCount(id, scope: kAudioObjectPropertyScopeOutput),
        sampleRate: readFloat64Prop(id, kAudioDevicePropertyNominalSampleRate) ?? 48000.0
    )
}

func translateUIDToDeviceID(_ uid: String) -> AudioDeviceID? {
    guard !uid.isEmpty else { return nil }
    var addr = propAddr(kAudioHardwarePropertyTranslateUIDToDevice)
    var cfUID: CFString = uid as CFString
    var devID: AudioDeviceID = 0
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = withUnsafePointer(to: &cfUID) { ptr in
        AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &addr,
            UInt32(MemoryLayout<CFString>.size),
            ptr,
            &size,
            &devID
        )
    }
    return (st == noErr && devID != kAudioObjectUnknown && devID != 0) ? devID : nil
}

func allAudioDevices() -> [AudioDevInfo] {
    var addr = propAddr(kAudioHardwarePropertyDevices)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size
    ) == noErr, size > 0 else {
        return []
    }
    let count = Int(size) / MemoryLayout<AudioDeviceID>.size
    var ids = [AudioDeviceID](repeating: 0, count: count)
    let st = ids.withUnsafeMutableBytes { buf in
        AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, buf.baseAddress!
        )
    }
    guard st == noErr else { return [] }

    return ids.map { id in
        AudioDevInfo(
            id: id,
            uid: readStringProp(id, kAudioDevicePropertyDeviceUID) ?? "",
            name: readStringProp(id, kAudioObjectPropertyName) ?? "",
            transport: readUInt32Prop(id, kAudioDevicePropertyTransportType) ?? 0,
            alive: (readUInt32Prop(id, kAudioDevicePropertyDeviceIsAlive) ?? 0) != 0,
            hidden: (readUInt32Prop(id, kAudioDevicePropertyIsHidden) ?? 0) != 0,
            inputChannels: channelCount(id, scope: kAudioObjectPropertyScopeInput),
            outputChannels: channelCount(id, scope: kAudioObjectPropertyScopeOutput),
            sampleRate: readFloat64Prop(id, kAudioDevicePropertyNominalSampleRate) ?? 48000.0
        )
    }
}

func defaultInputDeviceID() -> AudioDeviceID? {
    var addr = propAddr(kAudioHardwarePropertyDefaultInputDevice)
    var dev: AudioDeviceID = 0
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &dev
    )
    return (st == noErr && dev != 0) ? dev : nil
}

@discardableResult
func setSystemDefaultInputDevice(_ devID: AudioDeviceID) -> Bool {
    var addr = propAddr(kAudioHardwarePropertyDefaultInputDevice)
    var id = devID
    let size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = AudioObjectSetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, size, &id
    )
    return st == noErr
}

func defaultOutputDeviceID() -> AudioDeviceID? {
    var addr = propAddr(kAudioHardwarePropertyDefaultOutputDevice)
    var devID: AudioDeviceID = 0
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &devID
    )
    return (st == noErr && devID != kAudioObjectUnknown && devID != 0) ? devID : nil
}

private func defaultSystemOutputDeviceID() -> AudioDeviceID? {
    var addr = propAddr(kAudioHardwarePropertyDefaultSystemOutputDevice)
    var devID: AudioDeviceID = 0
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &devID
    )
    return (st == noErr && devID != kAudioObjectUnknown && devID != 0) ? devID : nil
}

@discardableResult
func setSystemDefaultOutputDevice(_ devID: AudioDeviceID) -> Bool {
    let prevDefault = defaultOutputDeviceID()
    let prevSysDefault = defaultSystemOutputDeviceID()
    var addr = propAddr(kAudioHardwarePropertyDefaultOutputDevice)
    var id = devID
    let size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let st = AudioObjectSetPropertyData(
        AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, size, &id
    )
    // Mirror macOS Sound behavior: if alert sounds tracked the default output, follow to the new output.
    if st == noErr, let prevDefault, let prevSysDefault, prevSysDefault == prevDefault {
        var sysAddr = propAddr(kAudioHardwarePropertyDefaultSystemOutputDevice)
        var sysID = devID
        _ = AudioObjectSetPropertyData(
            AudioObjectID(kAudioObjectSystemObject), &sysAddr, 0, nil, size, &sysID
        )
    }
    return st == noErr
}

private func findCleanMicPlugInObject() -> AudioObjectID? {
    var addr = propAddr(kAudioHardwarePropertyTranslateBundleIDToPlugIn)
    var bundleID: CFString = cleanMicDriverBundleID as CFString
    var plugInID: AudioObjectID = 0
    var size = UInt32(MemoryLayout<AudioObjectID>.size)
    let st = withUnsafePointer(to: &bundleID) { ptr in
        AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &addr,
            UInt32(MemoryLayout<CFString>.size),
            ptr,
            &size,
            &plugInID
        )
    }
    return (st == noErr && plugInID != kAudioObjectUnknown && plugInID != 0) ? plugInID : nil
}

private func readPlugInVersion(_ plugInID: AudioObjectID) -> String? {
    var addr = propAddr(propCleanMicVersion)
    guard AudioObjectHasProperty(plugInID, &addr) else { return nil }
    var outRef: UnsafeMutableRawPointer?
    var size = UInt32(MemoryLayout<UnsafeMutableRawPointer?>.size)
    let st = AudioObjectGetPropertyData(plugInID, &addr, 0, nil, &size, &outRef)
    guard st == noErr, let ptr = outRef else { return nil }
    let cf = Unmanaged<CFTypeRef>.fromOpaque(ptr).takeRetainedValue()
    return cf as? String
}

private func readPlugInBool(_ plugInID: AudioObjectID, selector: AudioObjectPropertySelector) -> Bool? {
    var addr = propAddr(selector)
    guard AudioObjectHasProperty(plugInID, &addr) else { return nil }
    var outRef: UnsafeMutableRawPointer?
    var size = UInt32(MemoryLayout<UnsafeMutableRawPointer?>.size)
    let st = AudioObjectGetPropertyData(plugInID, &addr, 0, nil, &size, &outRef)
    guard st == noErr, let ptr = outRef else { return nil }
    let cf = Unmanaged<CFTypeRef>.fromOpaque(ptr).takeRetainedValue()
    return cf as? Bool
}

private func readPlugInInt32(_ plugInID: AudioObjectID, selector: AudioObjectPropertySelector) -> Int32? {
    var addr = propAddr(selector)
    guard AudioObjectHasProperty(plugInID, &addr) else { return nil }
    var outRef: UnsafeMutableRawPointer?
    var size = UInt32(MemoryLayout<UnsafeMutableRawPointer?>.size)
    let st = AudioObjectGetPropertyData(plugInID, &addr, 0, nil, &size, &outRef)
    guard st == noErr, let ptr = outRef else { return nil }
    let cf = Unmanaged<CFTypeRef>.fromOpaque(ptr).takeRetainedValue()
    return (cf as? NSNumber)?.int32Value
}

@discardableResult
private func writePlugInBool(_ plugInID: AudioObjectID, selector: AudioObjectPropertySelector, value: Bool) -> Bool {
    var addr = propAddr(selector)
    var cfVal: CFBoolean = value ? kCFBooleanTrue : kCFBooleanFalse
    let size = UInt32(MemoryLayout<CFBoolean>.size)
    let st = withUnsafePointer(to: &cfVal) { ptr in
        AudioObjectSetPropertyData(plugInID, &addr, 0, nil, size, ptr)
    }
    return st == noErr
}

@discardableResult
private func writePlugInString(_ plugInID: AudioObjectID, selector: AudioObjectPropertySelector, value: String) -> Bool {
    var addr = propAddr(selector)
    guard AudioObjectHasProperty(plugInID, &addr) else { return false }
    var cfStr: CFString = value as CFString
    let size = UInt32(MemoryLayout<CFString>.size)
    let st = withUnsafePointer(to: &cfStr) { ptr in
        AudioObjectSetPropertyData(plugInID, &addr, 0, nil, size, ptr)
    }
    return st == noErr
}

private func writePlugInPCMData(
    _ plugInID: AudioObjectID,
    selector: AudioObjectPropertySelector,
    samples: UnsafePointer<Float>,
    count: UInt32
) -> OSStatus {
    let byteCount = Int(count) * MemoryLayout<Float>.size
    guard byteCount > 0 else { return noErr }
    let rawBytes = UnsafeRawPointer(samples).assumingMemoryBound(to: UInt8.self)
    guard let cfData = CFDataCreate(kCFAllocatorDefault, rawBytes, byteCount) else {
        return kAudioHardwareUnspecifiedError
    }
    var addr = propAddr(selector)
    var ref: Unmanaged<CFData>? = Unmanaged.passUnretained(cfData)
    let size = UInt32(MemoryLayout<Unmanaged<CFData>?>.size)
    return withUnsafeMutablePointer(to: &ref) { ptr in
        AudioObjectSetPropertyData(plugInID, &addr, 0, nil, size, ptr)
    }
}

private func bundleShortVersion(at bundleURL: URL) -> String? {
    let plistURL = bundleURL.appendingPathComponent("Contents/Info.plist")
    guard
        let data = try? Data(contentsOf: plistURL),
        let plist = try? PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any]
    else {
        return nil
    }
    return (plist["CFBundleVersion"] as? String) ?? (plist["CFBundleShortVersionString"] as? String)
}

private func installedVirtualHALBundles() -> [String] {
    guard let entries = try? FileManager.default.contentsOfDirectory(atPath: halPluginsDir) else {
        return []
    }
    return entries.filter { name in
        name.lowercased() == cleanMicDriverName.lowercased()
    }.sorted()
}

private func locateBundledDriver() -> URL? {
    var candidates: [URL] = []
    if let res = Bundle.main.resourceURL {
        candidates.append(res.appendingPathComponent("AutomationsCleanMic.driver"))
    }
    let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
    candidates.append(cwd.appendingPathComponent("target/AutomationsCleanMic.driver"))
    candidates.append(cwd.appendingPathComponent("target/release/AutomationsCleanMic.driver"))
    candidates.append(cwd.appendingPathComponent("target/debug/AutomationsCleanMic.driver"))
    if let exe = Bundle.main.executableURL {
        let dir = exe.deletingLastPathComponent()
        candidates.append(dir.appendingPathComponent("../AutomationsCleanMic.driver"))
        candidates.append(dir.appendingPathComponent("../../AutomationsCleanMic.driver"))
    }
    return candidates.first { url in
        var isDir: ObjCBool = false
        return FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue
    }
}

private func transportLabel(_ transport: UInt32) -> String {
    switch transport {
    case kAudioDeviceTransportTypeBuiltIn: return "Built-in"
    case kAudioDeviceTransportTypeUSB: return "USB"
    case kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE: return "Bluetooth"
    case kAudioDeviceTransportTypeAirPlay: return "AirPlay"
    case kAudioDeviceTransportTypeVirtual: return "Virtual"
    case kAudioDeviceTransportTypeAggregate: return "Aggregate"
    default: return "Audio"
    }
}

struct MenuBarAudioDevice {
    let id: AudioDeviceID
    let uid: String
    let name: String
    let isSelected: Bool
}

struct MenuBarAudioSnapshot {
    let outputs: [MenuBarAudioDevice]
    let inputs: [MenuBarAudioDevice]
    let denoiserOn: Bool
    let canEnableDenoiser: Bool
}

final class CleanMicController: NSObject {
    static let shared = CleanMicController()

    private let stateLock = NSLock()
    private let streamLock = NSRecursiveLock()
    private let listenerQueue = DispatchQueue(
        label: "com.nirajkhatiwada.ai-automations.clean-mic.coreaudio",
        qos: .userInitiated
    )
    private let heartbeatQueue = DispatchQueue(
        label: "com.nirajkhatiwada.ai-automations.clean-mic.heartbeat",
        qos: .userInitiated
    )

    private var pushInputFn: CleanMicPushInputFn?
    private var pullOutputFn: CleanMicPullOutputFn?
    private var shutdownFn: CleanMicShutdownFn?

    private var armed = false
    private var streamsRunning = false
    private var onDemand = true
    private var preferredPhysicalUID: String = ""
    private var savedDefaultInputUID: String = ""
    private var savedDefaultInputName: String = ""
    private var didSetSystemDefault = false
    private var inputReadersCount: Int32 = 0
    private var lastError: String?

    private var activePhysicalID: AudioDeviceID = 0
    private var activePhysicalName: String = ""
    private var activePhysicalUID: String = ""
    private var activePhysicalSampleRate: Double = 48000.0
    private var activeVirtualID: AudioDeviceID = 0
    private var activeVirtualName: String = ""
    private var activeVirtualSampleRate: Double = 48000.0
    private var activeVirtualChannels: UInt32 = 1

    private var captureUnit: AudioUnit?
    private var pushPlugInID: AudioObjectID = 0
    private var didLogPushError = false
    private var listenersInstalled = false
    private var globalListenersInstalled = false
    private var readerListenerPlugInID: AudioObjectID = 0
    private var heartbeatTimer: DispatchSourceTimer?
    private var idleStopWorkItem: DispatchWorkItem?
    private var idleStopToken: UInt64 = 0
    private var statusRevision: UInt64 = 1

    // Pre-allocated audio render buffers (touched only on IO threads while units run)
    private var inputScratchStorage: UnsafeMutablePointer<Float>?
    private var inputScratchCapFrames: UInt32 = 0
    private var inputScratchChannels: UInt32 = 1
    private var inputBufferListStorage: UnsafeMutableRawPointer?

    private override init() {
        super.init()
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(appWillTerminate(_:)),
            name: NSApplication.willTerminateNotification,
            object: nil
        )
        NSWorkspace.shared.notificationCenter.addObserver(
            self,
            selector: #selector(systemDidWake(_:)),
            name: NSWorkspace.didWakeNotification,
            object: nil
        )
        installGlobalCoreAudioListeners()
    }

    @objc private func systemDidWake(_ notification: Notification) {
        stateLock.lock()
        let isArmed = armed
        let activeName = activeVirtualName
        stateLock.unlock()
        guard isArmed else { return }
        CleanMicLogger.write("systemDidWake: refreshing Clean Mic heartbeat/active state")
        heartbeatQueue.async { [weak self] in
            guard let self, let pid = findCleanMicPlugInObject() else { return }
            _ = writePlugInBool(pid, selector: propCleanMicHeartbeat, value: true)
            if readPlugInBool(pid, selector: propCleanMicActive) != true {
                if !activeName.isEmpty {
                    _ = writePlugInString(pid, selector: propCleanMicDeviceName, value: activeName)
                }
                _ = writePlugInBool(pid, selector: propCleanMicActive, value: true)
            }
            self.listenerQueue.async { [weak self] in
                self?.handleCoreAudioTopologyChange()
            }
        }
    }

    private func bumpRevision() {
        stateLock.lock()
        statusRevision &+= 1
        stateLock.unlock()
    }

    func revision() -> UInt64 {
        stateLock.lock()
        let rev = statusRevision
        stateLock.unlock()
        return rev
    }

    @objc private func appWillTerminate(_ notification: Notification) {
        shutdownFn?()
        stop()
    }

    func setCallbacks(
        pushInput: CleanMicPushInputFn?,
        pullOutput: CleanMicPullOutputFn?,
        shutdown: CleanMicShutdownFn?
    ) {
        stateLock.lock()
        pushInputFn = pushInput
        pullOutputFn = pullOutput
        shutdownFn = shutdown
        stateLock.unlock()
    }

    func micPermissionState() -> String {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return "granted"
        case .denied: return "denied"
        case .restricted: return "restricted"
        case .notDetermined: return "not_determined"
        @unknown default: return "denied"
        }
    }

    func requestMicPermission() -> String {
        let status = AVCaptureDevice.authorizationStatus(for: .audio)
        if status == .notDetermined {
            if Thread.isMainThread {
                AVCaptureDevice.requestAccess(for: .audio) { _ in }
            } else {
                let sem = DispatchSemaphore(value: 0)
                AVCaptureDevice.requestAccess(for: .audio) { _ in
                    sem.signal()
                }
                _ = sem.wait(timeout: .now() + 60)
            }
        }
        return micPermissionState()
    }

    func openMicSettings() {
        if let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        ) {
            NSWorkspace.shared.open(url)
        }
    }

    func installDriver() -> [String: Any] {
        guard let src = locateBundledDriver() else {
            return [
                "ok": false,
                "error": "Bundled AutomationsCleanMic.driver was not found. Build with `make build`."
            ]
        }

        stateLock.lock()
        let wasArmed = armed
        stateLock.unlock()
        if wasArmed {
            _ = stop()
        }

        let escapedSrc = src.path.replacingOccurrences(of: "'", with: "'\\''")
        let cmd = [
            "mkdir -p '\(halPluginsDir)'",
            "rm -rf '\(halPluginsDir)/AutomationsCleanMic.driver'",
            "cp -R '\(escapedSrc)' '\(halPluginsDir)/AutomationsCleanMic.driver'",
            "chown -R root:wheel '\(halPluginsDir)/AutomationsCleanMic.driver'",
            "killall -9 coreaudiod || true",
        ].joined(separator: " && ")

        let escapedForAppleScript = cmd
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let scriptSource = "do shell script \"\(escapedForAppleScript)\" with administrator privileges"

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        proc.arguments = ["-e", scriptSource]
        let errPipe = Pipe()
        proc.standardError = errPipe
        proc.standardOutput = FileHandle.nullDevice

        do {
            try proc.run()
            proc.waitUntilExit()
        } catch {
            return ["ok": false, "error": error.localizedDescription]
        }

        if proc.terminationStatus != 0 {
            let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
            let errStr = String(data: errData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            CleanMicLogger.write("installDriver failed: \(errStr)", error: true)
            return [
                "ok": false,
                "error": errStr.isEmpty ? "Administrator authorization was cancelled or failed." : errStr,
            ]
        }

        // Wait briefly for coreaudiod to restart and register the on-demand HAL plug-in.
        for _ in 0..<30 {
            if let pid = findCleanMicPlugInObject(), supportsOnDemandDriver(readPlugInVersion(pid)) {
                break
            }
            if pickVirtualMic(from: allAudioDevices()) != nil {
                break
            }
            Thread.sleep(forTimeInterval: 0.15)
        }

        var res = status()
        bumpRevision()
        CleanMicLogger.write("installDriver succeeded: version=\(res["driver_version"] ?? "nil")")
        res["ok"] = true
        return res
    }

    func setConfig(onDemand nextOnDemand: Bool, preferredPhysicalUID nextUID: String) -> [String: Any] {
        stateLock.lock()
        let prevOnDemand = onDemand
        let prevPrefUID = preferredPhysicalUID
        onDemand = nextOnDemand
        preferredPhysicalUID = nextUID
        statusRevision &+= 1
        let isArmed = armed
        stateLock.unlock()

        if let pid = findCleanMicPlugInObject(),
           let virt = pickVirtualMic(from: allAudioDevices()),
           virt.name != cleanMicName {
            _ = writePlugInString(pid, selector: propCleanMicDeviceName, value: cleanMicName)
        }

        if isArmed && (prevOnDemand != nextOnDemand || prevPrefUID != nextUID) {
            listenerQueue.async { [weak self] in
                self?.reconcileArmedState()
            }
        }
        return status()
    }

    func menuBarAudioSnapshot() -> MenuBarAudioSnapshot {
        let devices = allAudioDevices()
        let defaultOutID = defaultOutputDeviceID()
        let defaultInID = defaultInputDeviceID()
        let plugInID = findCleanMicPlugInObject()
        let halBundles = installedVirtualHALBundles()
        let virtualDev = pickVirtualMic(from: devices)

        stateLock.lock()
        let isArmed = armed
        let curPrefUID = preferredPhysicalUID
        let curPhysID = activePhysicalID
        let curPhysUID = activePhysicalUID
        stateLock.unlock()

        let outputs = devices
            .filter { $0.alive && $0.hasOutput && !$0.hidden && !$0.isVirtualMicCandidate && $0.uid != cleanMicUID }
            .map { dev in
                MenuBarAudioDevice(
                    id: dev.id,
                    uid: dev.uid,
                    name: dev.name,
                    isSelected: dev.id == defaultOutID
                )
            }

        let resolvedPhysical = resolvePhysicalMic(
            devices: devices,
            preferredUID: curPrefUID,
            defaultID: defaultInID,
            fallbackID: isArmed ? curPhysID : 0
        )

        let selectedInputUID: String
        if isArmed {
            selectedInputUID = !curPhysUID.isEmpty ? curPhysUID : (resolvedPhysical?.uid ?? "")
        } else if let defID = defaultInID,
                  let defDev = devices.first(where: { $0.id == defID }),
                  !defDev.isExcludedFromPhysicalCapture {
            selectedInputUID = defDev.uid
        } else {
            selectedInputUID = resolvedPhysical?.uid ?? ""
        }

        let inputs = devices
            .filter { $0.alive && $0.hasInput && !$0.hidden && !$0.isExcludedFromPhysicalCapture }
            .map { dev in
                MenuBarAudioDevice(
                    id: dev.id,
                    uid: dev.uid,
                    name: dev.name,
                    isSelected: !selectedInputUID.isEmpty && dev.uid == selectedInputUID
                )
            }

        let driverInstalled = !halBundles.isEmpty || plugInID != nil || virtualDev != nil
        let canEnable = micPermissionState() == "granted" && driverInstalled

        return MenuBarAudioSnapshot(
            outputs: outputs,
            inputs: inputs,
            denoiserOn: isArmed,
            canEnableDenoiser: canEnable
        )
    }

    @discardableResult
    func selectOutputDevice(uid: String) -> Bool {
        let devices = allAudioDevices()
        let target = devices.first(where: { $0.uid == uid && $0.alive && $0.hasOutput })
            ?? translateUIDToDeviceID(uid).flatMap { deviceInfo(forID: $0) }
        guard let dev = target, dev.alive, dev.hasOutput else { return false }
        let ok = setSystemDefaultOutputDevice(dev.id)
        CleanMicLogger.write("menuBar: set default output -> '\(dev.name)' (id=\(dev.id)) ok=\(ok)")
        return ok
    }

    @discardableResult
    func selectInputDeviceFromMenuBar(uid: String) -> Bool {
        let devices = allAudioDevices()
        guard let dev = devices.first(where: {
            $0.uid == uid && $0.alive && $0.hasInput && !$0.isExcludedFromPhysicalCapture
        }) else {
            return false
        }

        stateLock.lock()
        let isArmed = armed
        savedDefaultInputUID = dev.uid
        savedDefaultInputName = dev.name
        if isArmed || !preferredPhysicalUID.isEmpty {
            preferredPhysicalUID = dev.uid
        }
        statusRevision &+= 1
        stateLock.unlock()

        if isArmed {
            CleanMicLogger.write("menuBar: routing Clean Mic capture -> '\(dev.name)' (id=\(dev.id))")
            listenerQueue.async { [weak self] in
                self?.reconcileArmedState()
            }
            return true
        } else {
            let ok = setSystemDefaultInputDevice(dev.id)
            CleanMicLogger.write("menuBar: set default input -> '\(dev.name)' (id=\(dev.id)) ok=\(ok)")
            return ok
        }
    }

    @discardableResult
    func restoreDefaultInput(preferredUID: String?) -> Bool {
        let devices = allAudioDevices()
        if let curID = defaultInputDeviceID(),
           let curDev = devices.first(where: { $0.id == curID }),
           !curDev.isExcludedFromPhysicalCapture {
            return true
        }
        let phys = devices.filter { $0.alive && $0.hasInput && !$0.isExcludedFromPhysicalCapture }
        if let preferredUID, !preferredUID.isEmpty,
           let match = phys.first(where: { $0.uid == preferredUID }) {
            return setSystemDefaultInputDevice(match.id)
        }
        if let fallback = resolvePhysicalMic(devices: devices, preferredUID: "", defaultID: nil, fallbackID: 0) {
            return setSystemDefaultInputDevice(fallback.id)
        }
        return false
    }

    func status() -> [String: Any] {
        let devices = allAudioDevices()
        let halBundles = installedVirtualHALBundles()
        let plugInID = findCleanMicPlugInObject()
        let liveVersion = plugInID.flatMap { readPlugInVersion($0) }
        let installedBundleURL = URL(fileURLWithPath: halPluginsDir).appendingPathComponent(cleanMicDriverName)
        let diskVersion = FileManager.default.fileExists(atPath: installedBundleURL.path)
            ? bundleShortVersion(at: installedBundleURL)
            : nil
        let virtualDev = pickVirtualMic(from: devices)
        let defaultInID = defaultInputDeviceID()
        let defaultDev = defaultInID.flatMap { id in devices.first(where: { $0.id == id }) }
        let bundledURL = locateBundledDriver()
        let bundledVersion = bundledURL.flatMap { bundleShortVersion(at: $0) } ?? "7"
        let liveReaders = plugInID.flatMap { readPlugInInt32($0, selector: propCleanMicInputReaders) } ?? 0

        stateLock.lock()
        let isArmed = armed
        let isStreamsRunning = streamsRunning
        let curOnDemand = onDemand
        let curPrefUID = preferredPhysicalUID
        let curSavedUID = savedDefaultInputUID
        let curSavedName = savedDefaultInputName
        let curDidSetDefault = didSetSystemDefault
        let currentPhysicalID = activePhysicalID
        let currentPhysicalName = activePhysicalName
        let currentPhysicalUID = activePhysicalUID
        let currentPhysicalRate = activePhysicalSampleRate
        let currentVirtualID = activeVirtualID
        let currentVirtualName = activeVirtualName
        let currentVirtualRate = activeVirtualSampleRate
        let err = lastError
        stateLock.unlock()

        let resolvedPhysical = resolvePhysicalMic(
            devices: devices,
            preferredUID: curPrefUID,
            defaultID: defaultInID,
            fallbackID: isArmed ? currentPhysicalID : 0
        )

        let physicalMics: [[String: Any]] = devices
            .filter { $0.alive && $0.hasInput && !$0.hidden && !$0.isExcludedFromPhysicalCapture }
            .map { dev in
                [
                    "id": Int(dev.id),
                    "uid": dev.uid,
                    "name": dev.name,
                    "transport": transportLabel(dev.transport),
                    "sample_rate": dev.sampleRate,
                    "is_default": dev.id == defaultInID,
                ]
            }

        let isV2 = supportsOnDemandDriver(liveVersion)
        let driverInstalled = !halBundles.isEmpty || plugInID != nil || virtualDev != nil
        let driverLoaded = isV2 || virtualDev != nil
        let effectiveVersion: String? = liveVersion ?? (driverLoaded ? "1" : diskVersion)
        let needsUpdate = driverInstalled && bundledURL != nil && effectiveVersion != bundledVersion

        let systemDefaultIsCleanMic = defaultDev?.uid == cleanMicUID || defaultDev?.driverKind == "clean_mic"

        return [
            "mic_permission": micPermissionState(),
            "driver_installed": driverInstalled,
            "driver_loaded": driverLoaded,
            "driver_v2": isV2,
            "driver_version": effectiveVersion ?? NSNull(),
            "bundled_driver_version": bundledVersion,
            "driver_needs_update": needsUpdate,
            "driver_kind": (isV2 || virtualDev != nil) ? "clean_mic" : NSNull(),
            "hal_bundles": halBundles,
            "bundled_driver_available": bundledURL != nil,
            "virtual_mic_name": isArmed && !currentVirtualName.isEmpty
                ? currentVirtualName
                : (virtualDev?.name ?? cleanMicName),
            "virtual_mic_id": isArmed ? Int(currentVirtualID) : Int(virtualDev?.id ?? 0),
            "virtual_mic_sample_rate": isArmed ? currentVirtualRate : (virtualDev?.sampleRate ?? 48000.0),
            "active_physical_mic_name": isArmed && !currentPhysicalName.isEmpty
                ? currentPhysicalName
                : (resolvedPhysical?.name ?? ""),
            "active_physical_mic_uid": isArmed && !currentPhysicalUID.isEmpty
                ? currentPhysicalUID
                : (resolvedPhysical?.uid ?? ""),
            "active_physical_mic_id": isArmed ? Int(currentPhysicalID) : Int(resolvedPhysical?.id ?? 0),
            "active_physical_sample_rate": isArmed ? currentPhysicalRate : (resolvedPhysical?.sampleRate ?? 48000.0),
            "system_default_mic_name": defaultDev?.name ?? "",
            "system_default_mic_uid": defaultDev?.uid ?? "",
            "system_default_is_clean_mic": systemDefaultIsCleanMic,
            "saved_default_uid": curSavedUID,
            "saved_default_name": curSavedName,
            "did_set_system_default": curDidSetDefault,
            "physical_mics": physicalMics,
            "running": isArmed,
            "streams_running": isStreamsRunning,
            "on_demand": curOnDemand,
            "input_readers": Int(liveReaders),
            "error": err ?? NSNull(),
        ]
    }

    func start() -> [String: Any] {
        let startT0 = DispatchTime.now().uptimeNanoseconds
        stateLock.lock()
        if armed {
            stateLock.unlock()
            return status()
        }
        let curOnDemand = onDemand
        let curPrefUID = preferredPhysicalUID
        lastError = nil
        stateLock.unlock()

        CleanMicLogger.write("start(): onDemand=\(curOnDemand) preferredUID=\(curPrefUID.isEmpty ? "auto" : curPrefUID)")

        if micPermissionState() != "granted" {
            let perm = requestMicPermission()
            if perm != "granted" {
                stateLock.lock()
                lastError = "Microphone permission is required to capture your speech."
                stateLock.unlock()
                return status()
            }
        }

        let initialDevices = allAudioDevices()
        let initialDefaultID = defaultInputDeviceID()
        let initialDefaultDev = initialDefaultID.flatMap { id in initialDevices.first(where: { $0.id == id }) }

        guard let physicalDev = resolvePhysicalMic(
            devices: initialDevices,
            preferredUID: curPrefUID,
            defaultID: initialDefaultID,
            fallbackID: 0
        ) else {
            stateLock.lock()
            lastError = "No physical microphone was found."
            stateLock.unlock()
            return status()
        }

        let savedUID: String
        let savedName: String
        if let def = initialDefaultDev, !def.isExcludedFromPhysicalCapture {
            savedUID = def.uid
            savedName = def.name
        } else {
            savedUID = physicalDev.uid
            savedName = physicalDev.name
        }

        let plugInID = findCleanMicPlugInObject()
        let isV2 = supportsOnDemandDriver(plugInID.flatMap { readPlugInVersion($0) })
        let supportsPush = plugInID.map {
            var pushAddr = propAddr(propCleanMicPushAudio)
            return AudioObjectHasProperty($0, &pushAddr)
        } ?? false

        var virtualDev: AudioDevInfo?
        if isV2 && supportsPush, let plugInID {
            let displayName = cleanMicDisplayName(forPhysicalName: physicalDev.name)
            _ = writePlugInString(plugInID, selector: propCleanMicDeviceName, value: displayName)
            _ = writePlugInBool(plugInID, selector: propCleanMicHeartbeat, value: true)
            _ = writePlugInBool(plugInID, selector: propCleanMicActive, value: true)
            startHeartbeatTimer(plugInID: plugInID)
            for _ in 0..<400 {
                if let devID = translateUIDToDeviceID(cleanMicUID),
                   let found = deviceInfo(forID: devID),
                   found.isVirtualMicCandidate {
                    virtualDev = found
                    break
                }
                Thread.sleep(forTimeInterval: 0.005)
            }
            if virtualDev == nil {
                stopHeartbeatTimer()
                _ = writePlugInBool(plugInID, selector: propCleanMicActive, value: false)
            }
        }

        guard let virtualDev else {
            stateLock.lock()
            let halInstalled = !installedVirtualHALBundles().isEmpty || plugInID != nil
            let errMsg = halInstalled
                ? "Automations Clean Mic Driver needs to reload. Click Install / Update Clean Mic Driver."
                : "Automations Clean Mic Driver is not installed yet."
            lastError = errMsg
            stateLock.unlock()
            CleanMicLogger.write("start() failed waiting for virtual device: \(errMsg)", error: true)
            return status()
        }

        let switchedGlobal = setSystemDefaultInputDevice(virtualDev.id)

        stateLock.lock()
        armed = true
        streamsRunning = false
        pushPlugInID = plugInID ?? 0
        didLogPushError = false
        savedDefaultInputUID = savedUID
        savedDefaultInputName = savedName
        didSetSystemDefault = switchedGlobal
        activeVirtualID = virtualDev.id
        activeVirtualName = virtualDev.name
        activeVirtualSampleRate = virtualDev.sampleRate
        activeVirtualChannels = 1
        activePhysicalID = physicalDev.id
        activePhysicalName = physicalDev.name
        activePhysicalUID = physicalDev.uid
        activePhysicalSampleRate = physicalDev.sampleRate
        lastError = switchedGlobal ? nil : "Could not set Clean Mic as system default input."
        statusRevision &+= 1
        stateLock.unlock()

        installCoreAudioListeners(plugInID: isV2 ? plugInID : nil)

        let readersNow = (isV2 ? plugInID.flatMap { readPlugInInt32($0, selector: propCleanMicInputReaders) } : nil) ?? 0
        stateLock.lock()
        inputReadersCount = readersNow
        stateLock.unlock()

        if !curOnDemand || !isV2 || readersNow > 0 {
            do {
                try ensureStreamsStarted()
            } catch {
                CleanMicLogger.write("start() initial stream start failed: \(error.localizedDescription)", error: true)
                _ = stop()
                stateLock.lock()
                lastError = error.localizedDescription
                stateLock.unlock()
            }
        }

        let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds &- startT0) / 1_000_000.0
        CleanMicLogger.write(
            String(
                format: "start() ready in %.1f ms: virt='%@' (id=%u rate=%.0f) phys='%@' (rate=%.0f) isV2=%@ defaultSwitched=%@ readers=%d",
                elapsedMs,
                virtualDev.name,
                virtualDev.id,
                virtualDev.sampleRate,
                physicalDev.name,
                physicalDev.sampleRate,
                isV2 ? "true" : "false",
                switchedGlobal ? "true" : "false",
                readersNow
            )
        )
        return status()
    }

    func stop() -> [String: Any] {
        cancelIdleStop()
        stopHeartbeatTimer()
        removeCoreAudioListeners()

        stateLock.lock()
        let prevSavedUID = savedDefaultInputUID
        let wasSetDefault = didSetSystemDefault
        armed = false
        didSetSystemDefault = false
        inputReadersCount = 0
        stateLock.unlock()

        stopStreamsOnly()
        freeScratchBuffers()

        if wasSetDefault {
            _ = restoreDefaultInput(preferredUID: prevSavedUID)
        }

        if let plugInID = findCleanMicPlugInObject(), supportsOnDemandDriver(readPlugInVersion(plugInID)) {
            _ = writePlugInBool(plugInID, selector: propCleanMicActive, value: false)
        }
        CleanMicLogger.write("stop(): armed=false restoredDefault=\(wasSetDefault) savedUID=\(prevSavedUID)")

        stateLock.lock()
        pushPlugInID = 0
        didLogPushError = false
        activePhysicalID = 0
        activePhysicalName = ""
        activePhysicalUID = ""
        activeVirtualID = 0
        activeVirtualName = ""
        statusRevision &+= 1
        stateLock.unlock()

        return status()
    }

    private func ensureStreamsStarted() throws {
        streamLock.lock()
        defer { streamLock.unlock() }

        stateLock.lock()
        cancelIdleStopLocked()
        if !armed || streamsRunning {
            stateLock.unlock()
            return
        }
        let prefUID = preferredPhysicalUID
        let fallbackPhysID = activePhysicalID
        let knownVirtID = activeVirtualID
        stateLock.unlock()

        let startT0 = DispatchTime.now().uptimeNanoseconds
        var lastStartError: Error?
        for attempt in 0..<2 {
            if attempt > 0 {
                Thread.sleep(forTimeInterval: 0.12)
                stateLock.lock()
                let stillArmed = armed && !streamsRunning
                stateLock.unlock()
                if !stillArmed { return }
            }

            // Fast path on attempt 0; full rescan on retry or miss so transient CoreAudio changes resolve cleanly.
            let fastVirt: AudioDevInfo? = (attempt == 0)
                ? (deviceInfo(forID: knownVirtID)
                    .flatMap { ($0.alive && $0.isVirtualMicCandidate) ? $0 : nil }
                    ?? translateUIDToDeviceID(cleanMicUID)
                        .flatMap { deviceInfo(forID: $0) }
                        .flatMap { $0.isVirtualMicCandidate ? $0 : nil })
                : nil

            let fastPhys: AudioDevInfo? = (attempt == 0) ? {
                if !prefUID.isEmpty,
                   let id = translateUIDToDeviceID(prefUID),
                   let dev = deviceInfo(forID: id),
                   dev.alive && dev.hasInput && !dev.isExcludedFromPhysicalCapture {
                    return dev
                }
                if prefUID.isEmpty,
                   let defID = defaultInputDeviceID(),
                   let dev = deviceInfo(forID: defID),
                   dev.alive && dev.hasInput && !dev.isExcludedFromPhysicalCapture {
                    return dev
                }
                if fallbackPhysID != 0,
                   let dev = deviceInfo(forID: fallbackPhysID),
                   dev.alive && dev.hasInput && !dev.isExcludedFromPhysicalCapture {
                    return dev
                }
                return nil
            }() : nil

            let virtualDev: AudioDevInfo
            var physicalDev: AudioDevInfo
            if let v = fastVirt, let p = fastPhys {
                virtualDev = v
                physicalDev = p
            } else {
                let devices = allAudioDevices()
                guard let v = fastVirt ?? pickVirtualMic(from: devices) else {
                    lastStartError = NSError(domain: "CleanMic", code: -1, userInfo: [
                        NSLocalizedDescriptionKey: "Clean Mic device disappeared."
                    ])
                    continue
                }
                guard let p = resolvePhysicalMic(
                    devices: devices,
                    preferredUID: prefUID,
                    defaultID: defaultInputDeviceID(),
                    fallbackID: fallbackPhysID
                ) else {
                    lastStartError = NSError(domain: "CleanMic", code: -2, userInfo: [
                        NSLocalizedDescriptionKey: "No physical microphone is available."
                    ])
                    continue
                }
                virtualDev = v
                physicalDev = p
            }

            do {
                var inUnitOpt: AudioUnit?
                var inRate: Double = physicalDev.sampleRate
                do {
                    let (unit, rate) = try createInputUnit(device: physicalDev)
                    inUnitOpt = unit
                    inRate = rate
                } catch {
                    if attempt == 1,
                       let builtIn = allAudioDevices().first(where: {
                           $0.alive && $0.hasInput && !$0.isExcludedFromPhysicalCapture
                               && $0.transport == kAudioDeviceTransportTypeBuiltIn && $0.id != physicalDev.id
                       }),
                       let (fbUnit, fbRate) = try? createInputUnit(device: builtIn) {
                        physicalDev = builtIn
                        inUnitOpt = fbUnit
                        inRate = fbRate
                    } else {
                        throw error
                    }
                }

                guard let inUnit = inUnitOpt else {
                    continue
                }

                let virtRate = virtualDev.sampleRate > 0 ? virtualDev.sampleRate : 48000.0
                stateLock.lock()
                captureUnit = inUnit
                activeVirtualID = virtualDev.id
                activeVirtualName = virtualDev.name
                activeVirtualSampleRate = virtRate
                activeVirtualChannels = 1
                activePhysicalID = physicalDev.id
                activePhysicalName = physicalDev.name
                activePhysicalUID = physicalDev.uid
                activePhysicalSampleRate = inRate
                didLogPushError = false
                stateLock.unlock()

                let st = AudioOutputUnitStart(inUnit)
                if st != noErr {
                    AudioUnitUninitialize(inUnit)
                    AudioComponentInstanceDispose(inUnit)
                    stateLock.lock()
                    captureUnit = nil
                    stateLock.unlock()
                    throw NSError(domain: "CleanMic", code: Int(st), userInfo: [
                        NSLocalizedDescriptionKey: "Failed to start microphone capture stream (OSStatus \(st))."
                    ])
                }

                stateLock.lock()
                streamsRunning = true
                lastError = nil
                statusRevision &+= 1
                stateLock.unlock()
                let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds &- startT0) / 1_000_000.0
                CleanMicLogger.write(
                    String(
                        format: "ensureStreamsStarted() active in %.1f ms (attempt=%d): virt='%@' (%.0f Hz) phys='%@' (%.0f Hz)",
                        elapsedMs,
                        attempt + 1,
                        virtualDev.name,
                        virtRate,
                        physicalDev.name,
                        inRate
                    )
                )
                return
            } catch {
                CleanMicLogger.write("ensureStreamsStarted() attempt \(attempt + 1) failed: \(error.localizedDescription)", error: true)
                lastStartError = error
            }
        }

        if let lastStartError {
            throw lastStartError
        }
    }

    private func stopStreamsOnly() {
        streamLock.lock()
        defer { streamLock.unlock() }

        stateLock.lock()
        let inUnit = captureUnit
        captureUnit = nil
        if streamsRunning {
            streamsRunning = false
            statusRevision &+= 1
        }
        stateLock.unlock()

        if let inUnit {
            AudioOutputUnitStop(inUnit)
            AudioUnitUninitialize(inUnit)
            AudioComponentInstanceDispose(inUnit)
        }

        freeScratchBuffers()
        if inUnit != nil {
            CleanMicLogger.write("stopStreamsOnly(): capture unit stopped & disposed")
        }
    }

    private func startHeartbeatTimer(plugInID: AudioObjectID) {
        stopHeartbeatTimer()
        let timer = DispatchSource.makeTimerSource(queue: heartbeatQueue)
        timer.schedule(
            deadline: .now() + .milliseconds(1500),
            repeating: .milliseconds(1500),
            leeway: .milliseconds(100)
        )
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            self.stateLock.lock()
            let isArmed = self.armed
            let isStreams = self.streamsRunning
            let isOnDemand = self.onDemand
            let hasIdleWork = self.idleStopWorkItem != nil
            self.stateLock.unlock()
            guard isArmed else { return }
            _ = writePlugInBool(plugInID, selector: propCleanMicHeartbeat, value: true)
            let readers = readPlugInInt32(plugInID, selector: propCleanMicInputReaders) ?? 0
            if (isStreams && isOnDemand && !hasIdleWork && readers == 0)
                || (!isStreams && (!isOnDemand || readers > 0)) {
                self.listenerQueue.async { [weak self] in
                    self?.handleReaderCountChange()
                }
            }
        }
        timer.resume()
        heartbeatTimer = timer
    }

    private func stopHeartbeatTimer() {
        heartbeatTimer?.cancel()
        heartbeatTimer = nil
    }

    private func cancelIdleStopLocked() {
        idleStopWorkItem?.cancel()
        idleStopWorkItem = nil
        idleStopToken &+= 1
    }

    private func cancelIdleStop() {
        stateLock.lock()
        cancelIdleStopLocked()
        stateLock.unlock()
    }

    // MARK: - Device selection

    private func supportsOnDemandDriver(_ version: String?) -> Bool {
        guard let version, !version.isEmpty else { return false }
        return version != "1"
    }

    private func pickVirtualMic(from devices: [AudioDevInfo]) -> AudioDevInfo? {
        devices.first(where: { $0.isVirtualMicCandidate && $0.driverKind == "clean_mic" })
    }

    private func resolvePhysicalMic(
        devices: [AudioDevInfo],
        preferredUID: String,
        defaultID: AudioDeviceID?,
        fallbackID: AudioDeviceID
    ) -> AudioDevInfo? {
        let physical = devices.filter { $0.alive && $0.hasInput && !$0.isExcludedFromPhysicalCapture }
        if !preferredUID.isEmpty, let match = physical.first(where: { $0.uid == preferredUID }) {
            return match
        }
        if let defaultID, let match = physical.first(where: { $0.id == defaultID }) {
            return match
        }
        if fallbackID != 0, let prev = physical.first(where: { $0.id == fallbackID }) {
            return prev
        }
        if let builtIn = physical.first(where: { $0.transport == kAudioDeviceTransportTypeBuiltIn }) {
            return builtIn
        }
        if let usb = physical.first(where: { $0.transport == kAudioDeviceTransportTypeUSB }) {
            return usb
        }
        return physical.first
    }

    // MARK: - CoreAudio AudioUnit setup

    private func createInputUnit(device: AudioDevInfo) throws -> (AudioUnit, Double) {
        var desc = AudioComponentDescription(
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0
        )
        guard let comp = AudioComponentFindNext(nil, &desc) else {
            throw NSError(domain: "CleanMic", code: -1, userInfo: [
                NSLocalizedDescriptionKey: "HALOutput AudioComponent unavailable."
            ])
        }
        var unitOpt: AudioUnit?
        var st = AudioComponentInstanceNew(comp, &unitOpt)
        guard st == noErr, let unit = unitOpt else {
            throw NSError(domain: "CleanMic", code: Int(st), userInfo: [
                NSLocalizedDescriptionKey: "Failed to create input AudioUnit (OSStatus \(st))."
            ])
        }

        var enableInput: UInt32 = 1
        var disableOutput: UInt32 = 0
        var devID = device.id

        st = AudioUnitSetProperty(
            unit, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1,
            &enableInput, UInt32(MemoryLayout<UInt32>.size)
        )
        if st == noErr {
            st = AudioUnitSetProperty(
                unit, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0,
                &disableOutput, UInt32(MemoryLayout<UInt32>.size)
            )
        }
        if st == noErr {
            st = AudioUnitSetProperty(
                unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                &devID, UInt32(MemoryLayout<AudioDeviceID>.size)
            )
        }
        if st != noErr {
            AudioComponentInstanceDispose(unit)
            throw NSError(domain: "CleanMic", code: Int(st), userInfo: [
                NSLocalizedDescriptionKey: "Failed to configure input device \(device.name) (OSStatus \(st))."
            ])
        }

        var hwFormat = AudioStreamBasicDescription()
        var fmtSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        st = AudioUnitGetProperty(
            unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 1,
            &hwFormat, &fmtSize
        )
        let sampleRate = (st == noErr && hwFormat.mSampleRate > 0) ? hwFormat.mSampleRate : device.sampleRate
        let channels = max(1, (st == noErr && hwFormat.mChannelsPerFrame > 0) ? hwFormat.mChannelsPerFrame : device.inputChannels)

        var clientFormat = AudioStreamBasicDescription(
            mSampleRate: sampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: UInt32(MemoryLayout<Float>.size),
            mFramesPerPacket: 1,
            mBytesPerFrame: UInt32(MemoryLayout<Float>.size),
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        st = AudioUnitSetProperty(
            unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1,
            &clientFormat, UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        )
        if st != noErr {
            AudioComponentInstanceDispose(unit)
            throw NSError(domain: "CleanMic", code: Int(st), userInfo: [
                NSLocalizedDescriptionKey: "Failed to set input AudioUnit format (OSStatus \(st))."
            ])
        }

        let maxFrames: UInt32 = 8192
        var maxFramesVal = maxFrames
        _ = AudioUnitSetProperty(
            unit, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, 0,
            &maxFramesVal, UInt32(MemoryLayout<UInt32>.size)
        )
        prepareInputScratch(maxFrames: maxFrames, channels: channels)

        var cb = AURenderCallbackStruct(
            inputProc: cleanMicInputCallback,
            inputProcRefCon: Unmanaged.passUnretained(self).toOpaque()
        )
        st = AudioUnitSetProperty(
            unit, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 0,
            &cb, UInt32(MemoryLayout<AURenderCallbackStruct>.size)
        )
        if st == noErr {
            st = AudioUnitInitialize(unit)
        }
        if st != noErr {
            AudioComponentInstanceDispose(unit)
            throw NSError(domain: "CleanMic", code: Int(st), userInfo: [
                NSLocalizedDescriptionKey: "Failed to initialize input AudioUnit (OSStatus \(st))."
            ])
        }

        return (unit, sampleRate)
    }

    private func prepareInputScratch(maxFrames: UInt32, channels: UInt32) {
        if let inputScratchStorage {
            inputScratchStorage.deallocate()
        }
        if let inputBufferListStorage {
            inputBufferListStorage.deallocate()
        }
        inputScratchCapFrames = maxFrames
        inputScratchChannels = channels
        inputScratchStorage = UnsafeMutablePointer<Float>.allocate(
            capacity: Int(maxFrames * channels)
        )
        inputScratchStorage?.initialize(repeating: 0.0, count: Int(maxFrames * channels))

        let ablSize = MemoryLayout<AudioBufferList>.size + max(0, Int(channels) - 1) * MemoryLayout<AudioBuffer>.size
        inputBufferListStorage = UnsafeMutableRawPointer.allocate(
            byteCount: ablSize,
            alignment: MemoryLayout<AudioBufferList>.alignment
        )
    }

    private func freeScratchBuffers() {
        inputScratchStorage?.deallocate()
        inputScratchStorage = nil
        inputBufferListStorage?.deallocate()
        inputBufferListStorage = nil
    }

    fileprivate func handleInputRender(
        ioActionFlags: UnsafeMutablePointer<AudioUnitRenderActionFlags>,
        inTimeStamp: UnsafePointer<AudioTimeStamp>,
        inBusNumber: UInt32,
        inNumberFrames: UInt32
    ) -> OSStatus {
        guard let unit = captureUnit,
              let storage = inputScratchStorage,
              let rawAbl = inputBufferListStorage,
              inNumberFrames > 0,
              inNumberFrames <= inputScratchCapFrames
        else {
            return noErr
        }

        let ablPtr = rawAbl.assumingMemoryBound(to: AudioBufferList.self)
        let channels = Int(inputScratchChannels)
        ablPtr.pointee.mNumberBuffers = inputScratchChannels
        let buffers = UnsafeMutableAudioBufferListPointer(ablPtr)
        let byteSize = inNumberFrames * UInt32(MemoryLayout<Float>.size)
        for ch in 0..<channels {
            buffers[ch].mNumberChannels = 1
            buffers[ch].mDataByteSize = byteSize
            buffers[ch].mData = UnsafeMutableRawPointer(storage.advanced(by: ch * Int(inputScratchCapFrames)))
        }

        let st = AudioUnitRender(unit, ioActionFlags, inTimeStamp, inBusNumber, inNumberFrames, ablPtr)
        guard st == noErr else { return st }

        pushInputFn?(storage, inNumberFrames, activePhysicalSampleRate)
        return noErr
    }

    func pushProcessedAudio(samples: UnsafePointer<Float>, count: UInt32) -> (Bool, Double) {
        stateLock.lock()
        let isArmed = armed
        var pid = pushPlugInID
        let alreadyLoggedErr = didLogPushError
        let vRate = activeVirtualSampleRate
        stateLock.unlock()

        guard count > 0 else { return (true, vRate) }
        guard isArmed else { return (false, vRate) }
        if pid == 0 {
            if let resolved = findCleanMicPlugInObject() {
                pid = resolved
                stateLock.lock()
                pushPlugInID = resolved
                stateLock.unlock()
            } else {
                return (false, vRate)
            }
        }

        let st = writePlugInPCMData(pid, selector: propCleanMicPushAudio, samples: samples, count: count)
        if st == noErr {
            if alreadyLoggedErr {
                stateLock.lock()
                didLogPushError = false
                stateLock.unlock()
                CleanMicLogger.write("pushProcessedAudio(): recovered")
            }
            return (true, vRate)
        }
        if !alreadyLoggedErr {
            stateLock.lock()
            didLogPushError = true
            stateLock.unlock()
            CleanMicLogger.write("pushProcessedAudio() failed (OSStatus \(st))", error: true)
        }
        return (false, vRate)
    }

    // MARK: - CoreAudio hot-plug & default mic switching

    private lazy var defaultInputListener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        self?.handleCoreAudioTopologyChange()
    }

    private lazy var devicesListener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        self?.handleCoreAudioTopologyChange()
    }

    private lazy var readerListener: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        self?.handleReaderCountChange()
    }

    private func installGlobalCoreAudioListeners() {
        guard !globalListenersInstalled else { return }
        var addrDefault = propAddr(kAudioHardwarePropertyDefaultInputDevice)
        var addrDevices = propAddr(kAudioHardwarePropertyDevices)
        AudioObjectAddPropertyListenerBlock(
            AudioObjectID(kAudioObjectSystemObject),
            &addrDefault,
            listenerQueue,
            defaultInputListener
        )
        AudioObjectAddPropertyListenerBlock(
            AudioObjectID(kAudioObjectSystemObject),
            &addrDevices,
            listenerQueue,
            devicesListener
        )
        globalListenersInstalled = true
    }

    private func installCoreAudioListeners(plugInID: AudioObjectID?) {
        installGlobalCoreAudioListeners()
        guard !listenersInstalled else { return }
        if let plugInID {
            var addrReaders = propAddr(propCleanMicInputReaders)
            AudioObjectAddPropertyListenerBlock(
                plugInID,
                &addrReaders,
                listenerQueue,
                readerListener
            )
            readerListenerPlugInID = plugInID
        } else {
            readerListenerPlugInID = 0
        }
        listenersInstalled = true
    }

    private func removeCoreAudioListeners() {
        guard listenersInstalled else { return }
        if readerListenerPlugInID != 0 {
            var addrReaders = propAddr(propCleanMicInputReaders)
            AudioObjectRemovePropertyListenerBlock(
                readerListenerPlugInID,
                &addrReaders,
                listenerQueue,
                readerListener
            )
            readerListenerPlugInID = 0
        }
        listenersInstalled = false
    }

    private func reconcileArmedState() {
        handleCoreAudioTopologyChange()
        handleReaderCountChange()
    }

    private func handleReaderCountChange() {
        stateLock.lock()
        let isArmed = armed
        let curOnDemand = onDemand
        let pid = readerListenerPlugInID
        stateLock.unlock()

        guard isArmed else { return }
        guard pid != 0 else { return }

        let readers = readPlugInInt32(pid, selector: propCleanMicInputReaders) ?? 0
        var readersChanged = false
        stateLock.lock()
        if inputReadersCount != readers {
            inputReadersCount = readers
            statusRevision &+= 1
            readersChanged = true
        }
        stateLock.unlock()
        if readersChanged {
            CleanMicLogger.write("handleReaderCountChange(): readers=\(readers) onDemand=\(curOnDemand)")
        }

        if !curOnDemand || readers > 0 {
            cancelIdleStop()
            do {
                try ensureStreamsStarted()
            } catch {
                CleanMicLogger.write("handleReaderCountChange() stream start error: \(error.localizedDescription)", error: true)
                stateLock.lock()
                lastError = error.localizedDescription
                stateLock.unlock()
            }
            return
        }

        // On-demand idle: wait 1.5s grace period so rapid dictation bursts keep zero cutoff.
        stateLock.lock()
        cancelIdleStopLocked()
        let token = idleStopToken
        let item = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.stateLock.lock()
            let stillArmed = self.armed
            let stillOnDemand = self.onDemand
            let curPid = self.readerListenerPlugInID
            let tokenValid = (self.idleStopToken == token)
            self.stateLock.unlock()
            guard stillArmed && stillOnDemand && tokenValid else { return }
            let latest = curPid != 0 ? (readPlugInInt32(curPid, selector: propCleanMicInputReaders) ?? 0) : 0
            if latest == 0 {
                self.stopStreamsOnly()
            }
        }
        idleStopWorkItem = item
        stateLock.unlock()
        listenerQueue.asyncAfter(deadline: .now() + .milliseconds(1500), execute: item)
    }

    private func handleCoreAudioTopologyChange() {
        stateLock.lock()
        let isArmed = armed
        let isStreams = streamsRunning
        let curPrefUID = preferredPhysicalUID
        let curPhysID = activePhysicalID
        let curVirtID = activeVirtualID
        statusRevision &+= 1
        stateLock.unlock()

        guard isArmed else { return }

        let devices = allAudioDevices()
        // Resolve virtual mic; recover cleanly if CoreAudio is mid-transition or watchdog tripped on sleep.
        var resolvedVirt = devices.first(where: { $0.id == curVirtID && $0.alive })
            ?? pickVirtualMic(from: devices)

        if resolvedVirt == nil, let plugInID = findCleanMicPlugInObject(),
           supportsOnDemandDriver(readPlugInVersion(plugInID)) {
            if readPlugInBool(plugInID, selector: propCleanMicActive) != true {
                stateLock.lock()
                let desiredName = activeVirtualName
                stateLock.unlock()
                if !desiredName.isEmpty {
                    _ = writePlugInString(plugInID, selector: propCleanMicDeviceName, value: desiredName)
                }
                _ = writePlugInBool(plugInID, selector: propCleanMicHeartbeat, value: true)
                _ = writePlugInBool(plugInID, selector: propCleanMicActive, value: true)
            }
            for _ in 0..<30 {
                if let id = translateUIDToDeviceID(cleanMicUID),
                   let found = deviceInfo(forID: id),
                   found.isVirtualMicCandidate {
                    resolvedVirt = found
                    break
                }
                Thread.sleep(forTimeInterval: 0.025)
            }
        }

        guard let virtDev = resolvedVirt else {
            CleanMicLogger.write("handleCoreAudioTopologyChange(): virtual mic missing after recovery poll; stopping", error: true)
            _ = stop()
            stateLock.lock()
            lastError = "Virtual microphone became unavailable."
            statusRevision &+= 1
            stateLock.unlock()
            return
        }

        if virtDev.id != curVirtID || virtDev.sampleRate != activeVirtualSampleRate {
            stateLock.lock()
            activeVirtualID = virtDev.id
            activeVirtualName = virtDev.name
            if virtDev.sampleRate > 0 {
                activeVirtualSampleRate = virtDev.sampleRate
            }
            stateLock.unlock()
        }

        let currentDefaultID = defaultInputDeviceID()
        if let currentDefaultID, currentDefaultID != virtDev.id {
            if let defDev = devices.first(where: { $0.id == currentDefaultID }),
               !defDev.isExcludedFromPhysicalCapture {
                stateLock.lock()
                savedDefaultInputUID = defDev.uid
                savedDefaultInputName = defDev.name
                stateLock.unlock()
            }
            // Keep macOS default routed to Clean Mic while armed.
            _ = setSystemDefaultInputDevice(virtDev.id)
        }

        // Re-resolve physical mic (automatically skips virtual mic & follows default switch)
        guard let nextPhys = resolvePhysicalMic(
            devices: devices,
            preferredUID: curPrefUID,
            defaultID: currentDefaultID,
            fallbackID: curPhysID
        ) else {
            return
        }

        if isStreams {
            if nextPhys.id != curPhysID {
                CleanMicLogger.write("topologyChange(): switching live physical mic id=\(curPhysID) -> '\(nextPhys.name)' (id=\(nextPhys.id))")
                switchInputDevice(to: nextPhys)
            }
        } else if nextPhys.id != curPhysID {
            let nextDisplayName = cleanMicDisplayName(forPhysicalName: nextPhys.name)
            CleanMicLogger.write("topologyChange(): updating idle physical mic to '\(nextPhys.name)' -> virtual name '\(nextDisplayName)'")
            if let pid = findCleanMicPlugInObject() {
                _ = writePlugInString(pid, selector: propCleanMicDeviceName, value: nextDisplayName)
            }
            stateLock.lock()
            activePhysicalID = nextPhys.id
            activePhysicalName = nextPhys.name
            activePhysicalUID = nextPhys.uid
            activePhysicalSampleRate = nextPhys.sampleRate
            activeVirtualName = nextDisplayName
            statusRevision &+= 1
            stateLock.unlock()
        }
    }

    private func switchInputDevice(to newDev: AudioDevInfo) {
        streamLock.lock()
        defer { streamLock.unlock() }

        let oldUnit: AudioUnit?
        stateLock.lock()
        guard armed && streamsRunning else {
            stateLock.unlock()
            return
        }
        oldUnit = captureUnit
        captureUnit = nil
        stateLock.unlock()

        if let oldUnit {
            AudioOutputUnitStop(oldUnit)
            AudioUnitUninitialize(oldUnit)
            AudioComponentInstanceDispose(oldUnit)
        }

        var lastSwitchError: String?
        for attempt in 0..<2 {
            if attempt > 0 {
                Thread.sleep(forTimeInterval: 0.25)
                stateLock.lock()
                let stillActive = armed && streamsRunning
                stateLock.unlock()
                if !stillActive { return }
            }
            do {
                let (newUnit, newRate) = try createInputUnit(device: newDev)
                let st = AudioOutputUnitStart(newUnit)
                if st != noErr {
                    AudioUnitUninitialize(newUnit)
                    AudioComponentInstanceDispose(newUnit)
                    lastSwitchError = "Failed to switch to \(newDev.name) (OSStatus \(st))."
                    continue
                }
                let nextDisplayName = cleanMicDisplayName(forPhysicalName: newDev.name)
                if let pid = findCleanMicPlugInObject() {
                    _ = writePlugInString(pid, selector: propCleanMicDeviceName, value: nextDisplayName)
                }
                stateLock.lock()
                captureUnit = newUnit
                activePhysicalID = newDev.id
                activePhysicalName = newDev.name
                activePhysicalUID = newDev.uid
                activePhysicalSampleRate = newRate
                activeVirtualName = nextDisplayName
                lastError = nil
                statusRevision &+= 1
                stateLock.unlock()
                return
            } catch {
                lastSwitchError = error.localizedDescription
            }
        }

        // Bluetooth mics occasionally fail HFP setup; fall back to Built-In rather than leaving capture dead.
        if let builtIn = allAudioDevices().first(where: {
            $0.alive && $0.hasInput && !$0.isExcludedFromPhysicalCapture
                && $0.transport == kAudioDeviceTransportTypeBuiltIn && $0.id != newDev.id
        }), let (fbUnit, fbRate) = try? createInputUnit(device: builtIn) {
            if AudioOutputUnitStart(fbUnit) == noErr {
                let nextDisplayName = cleanMicDisplayName(forPhysicalName: builtIn.name)
                if let pid = findCleanMicPlugInObject() {
                    _ = writePlugInString(pid, selector: propCleanMicDeviceName, value: nextDisplayName)
                }
                stateLock.lock()
                captureUnit = fbUnit
                activePhysicalID = builtIn.id
                activePhysicalName = builtIn.name
                activePhysicalUID = builtIn.uid
                activePhysicalSampleRate = fbRate
                activeVirtualName = nextDisplayName
                lastError = lastSwitchError
                statusRevision &+= 1
                stateLock.unlock()
                CleanMicLogger.write("switchInputDevice(): fell back to built-in '\(builtIn.name)' after error: \(lastSwitchError ?? "unknown")", error: true)
                return
            } else {
                AudioUnitUninitialize(fbUnit)
                AudioComponentInstanceDispose(fbUnit)
            }
        }

        CleanMicLogger.write("switchInputDevice() failed for '\(newDev.name)': \(lastSwitchError ?? "unknown")", error: true)

        stateLock.lock()
        lastError = lastSwitchError ?? "Failed to open \(newDev.name)."
        statusRevision &+= 1
        stateLock.unlock()
    }
}

private func cleanMicInputCallback(
    inRefCon: UnsafeMutableRawPointer,
    ioActionFlags: UnsafeMutablePointer<AudioUnitRenderActionFlags>,
    inTimeStamp: UnsafePointer<AudioTimeStamp>,
    inBusNumber: UInt32,
    inNumberFrames: UInt32,
    ioData: UnsafeMutablePointer<AudioBufferList>?
) -> OSStatus {
    let controller = Unmanaged<CleanMicController>.fromOpaque(inRefCon).takeUnretainedValue()
    return controller.handleInputRender(
        ioActionFlags: ioActionFlags,
        inTimeStamp: inTimeStamp,
        inBusNumber: inBusNumber,
        inNumberFrames: inNumberFrames
    )
}

// MARK: - C ABI exports

@_cdecl("mb_clean_mic_set_callbacks")
public func mbCleanMicSetCallbacks(
    _ pushInput: CleanMicPushInputFn?,
    _ pullOutput: CleanMicPullOutputFn?,
    _ shutdown: CleanMicShutdownFn?
) {
    CleanMicController.shared.setCallbacks(
        pushInput: pushInput,
        pullOutput: pullOutput,
        shutdown: shutdown
    )
}

@_cdecl("mb_clean_mic_status")
public func mbCleanMicStatus() -> UnsafeMutablePointer<CChar>? {
    cleanMicJSON(CleanMicController.shared.status())
}

@_cdecl("mb_clean_mic_revision")
public func mbCleanMicRevision() -> UInt64 {
    CleanMicController.shared.revision()
}

@_cdecl("mb_clean_mic_set_config")
public func mbCleanMicSetConfig(
    _ onDemand: Int32,
    _ preferredPhysicalUID: UnsafePointer<CChar>?
) -> UnsafeMutablePointer<CChar>? {
    let uid = preferredPhysicalUID.map { String(cString: $0) } ?? ""
    return cleanMicJSON(
        CleanMicController.shared.setConfig(
            onDemand: onDemand != 0,
            preferredPhysicalUID: uid
        )
    )
}

@_cdecl("mb_clean_mic_start")
public func mbCleanMicStart() -> UnsafeMutablePointer<CChar>? {
    cleanMicJSON(CleanMicController.shared.start())
}

@_cdecl("mb_clean_mic_stop")
public func mbCleanMicStop() -> UnsafeMutablePointer<CChar>? {
    cleanMicJSON(CleanMicController.shared.stop())
}

@_cdecl("mb_clean_mic_restore_default_input")
public func mbCleanMicRestoreDefaultInput(_ preferredUID: UnsafePointer<CChar>?) -> Int32 {
    let uid = preferredUID.map { String(cString: $0) }
    return CleanMicController.shared.restoreDefaultInput(preferredUID: uid) ? 1 : 0
}

@_cdecl("mb_clean_mic_request_permission")
public func mbCleanMicRequestPermission() -> UnsafeMutablePointer<CChar>? {
    cleanMicJSON(["mic_permission": CleanMicController.shared.requestMicPermission()])
}

@_cdecl("mb_clean_mic_open_mic_settings")
public func mbCleanMicOpenMicSettings() {
    CleanMicController.shared.openMicSettings()
}

@_cdecl("mb_clean_mic_install_driver")
public func mbCleanMicInstallDriver() -> UnsafeMutablePointer<CChar>? {
    cleanMicJSON(CleanMicController.shared.installDriver())
}

@_cdecl("mb_clean_mic_push_audio")
public func mbCleanMicPushAudio(
    _ samples: UnsafePointer<Float>?,
    _ frameCount: UInt32,
    _ outSampleRate: UnsafeMutablePointer<Double>?
) -> Int32 {
    guard let samples, frameCount > 0 else { return 0 }
    let (ok, rate) = CleanMicController.shared.pushProcessedAudio(samples: samples, count: frameCount)
    if let outSampleRate, rate > 0 {
        outSampleRate.pointee = rate
    }
    return ok ? 1 : 0
}

@_cdecl("mb_clean_mic_log")
public func mbCleanMicLog(_ isError: Int32, _ message: UnsafePointer<CChar>?) {
    guard let message else { return }
    let text = String(cString: message)
    if !text.isEmpty {
        CleanMicLogger.write(text, error: isError != 0)
    }
}
