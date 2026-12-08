// PinToTop
//
// Keeps any on-screen window visually on top by mirroring it with
// ScreenCaptureKit in a floating, non-activating panel. The source window is
// never modified: the panel shows a live capture at the window's frame, and a
// click brings the real app forward and hides the mirror until another app
// takes focus.
//
// This is the same approach KeepTop uses: ScreenCaptureKit +
// AVSampleBufferDisplayLayer + an NSPanel at NSFloatingWindowLevel. No
// Accessibility, no private APIs.

import AppKit
import ApplicationServices
import AVFoundation
import CoreMedia
import CoreVideo
import ScreenCaptureKit

private let pinDebug = ProcessInfo.processInfo.environment["MB_DEBUG"] == "1"

private func pinLog(_ message: @autoclosure () -> String) {
    guard pinDebug else { return }
    FileHandle.standardError.write(Data(("PinToTop: " + message() + "\n").utf8))
}

@available(macOS 12.3, *)
private struct PinWindowEntry {
    let windowID: CGWindowID
    let pid: pid_t
    let appName: String
    let title: String
    let bounds: CGRect
}

@available(macOS 12.3, *)
private final class PinVideoView: NSView {
    let displayLayer = AVSampleBufferDisplayLayer()
    var onClick: ((NSEvent) -> Void)?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer = displayLayer
        displayLayer.videoGravity = .resizeAspect
        displayLayer.backgroundColor = NSColor.clear.cgColor
        displayLayer.isOpaque = false
        displayLayer.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func layout() {
        super.layout()
        displayLayer.frame = bounds
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        displayLayer.contentsScale = window?.backingScaleFactor
            ?? NSScreen.main?.backingScaleFactor
            ?? 2
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool {
        true
    }

    override func mouseDown(with event: NSEvent) {
        pinLog("mouseDown in mirror")
        onClick?(event)
    }

    override func rightMouseDown(with event: NSEvent) {
        pinLog("rightMouseDown in mirror")
        onClick?(event)
    }

    override func scrollWheel(with event: NSEvent) {
        pinLog("scrollWheel in mirror")
        onClick?(event)
    }
}

@available(macOS 12.3, *)
private final class PinPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

@available(macOS 12.3, *)
private final class Pin: NSObject, SCStreamOutput, SCStreamDelegate {
    let windowID: CGWindowID
    let pid: pid_t
    let appName: String
    let panel: PinPanel
    let videoView: PinVideoView
    let config: SCStreamConfiguration
    var stream: SCStream?
    var lastQuartzFrame: CGRect
    var lastPixelSize: CGSize
    var scale: CGFloat

    init(
        windowID: CGWindowID,
        pid: pid_t,
        appName: String,
        panel: PinPanel,
        videoView: PinVideoView,
        config: SCStreamConfiguration,
        quartzFrame: CGRect,
        pixelSize: CGSize,
        scale: CGFloat
    ) {
        self.windowID = windowID
        self.pid = pid
        self.appName = appName
        self.panel = panel
        self.videoView = videoView
        self.config = config
        self.lastQuartzFrame = quartzFrame
        self.lastPixelSize = pixelSize
        self.scale = scale
        super.init()
    }

    func stream(
        _ stream: SCStream,
        didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
        of type: SCStreamOutputType
    ) {
        guard type == .screen, sampleBuffer.isValid else { return }
        guard
            let attachments = CMSampleBufferGetSampleAttachmentsArray(
                sampleBuffer,
                createIfNecessary: false
            ) as? [[SCStreamFrameInfo: Any]],
            let rawStatus = attachments.first?[.status] as? Int,
            let status = SCFrameStatus(rawValue: rawStatus),
            status == .complete
        else { return }

        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            if self.videoView.displayLayer.status == .failed {
                self.videoView.displayLayer.flushAndRemoveImage()
            }
            self.videoView.displayLayer.enqueue(sampleBuffer)
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        DispatchQueue.main.async {
            PinToTopController.shared.removePin(windowID: self.windowID, error: error)
        }
    }
}

@available(macOS 12.3, *)
final class PinToTopController: NSObject {
    static let shared = PinToTopController()

    private var pins: [CGWindowID: Pin] = [:]
    private var timer: Timer?
    private var activationObserver: NSObjectProtocol?
    private var terminateObserver: NSObjectProtocol?
    private var clickMonitor: Any?

    private override init() {
        super.init()
        activationObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.updateVisibility()
        }
        terminateObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.unpinAll()
        }
        // The panel normally receives the click itself. This monitor is a
        // fallback for the first click after another app was active.
        clickMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.leftMouseDown, .rightMouseDown]
        ) { [weak self] _ in
            self?.handleGlobalClick()
        }
    }

    // MARK: - Menu

    func menuItem() -> NSMenuItem {
        let root = NSMenuItem(title: "Pin window to top", action: nil, keyEquivalent: "")
        let submenu = NSMenu(title: "Pin window to top")
        submenu.autoenablesItems = false
        root.submenu = submenu
        rebuild(submenu)
        return root
    }

    private func rebuild(_ menu: NSMenu) {
        menu.removeAllItems()

        if !CGPreflightScreenCaptureAccess() {
            let grant = NSMenuItem(
                title: "Grant Screen Recording…",
                action: #selector(grantScreenRecording(_:)),
                keyEquivalent: ""
            )
            grant.target = self
            menu.addItem(grant)
            menu.addItem(.separator())
        }

        if !pins.isEmpty {
            let unpin = NSMenuItem(
                title: "Unpin All",
                action: #selector(unpinAllAction(_:)),
                keyEquivalent: ""
            )
            unpin.target = self
            menu.addItem(unpin)
            menu.addItem(.separator())
        }

        let windows = listWindows()
        if windows.isEmpty {
            let empty = NSMenuItem(title: "No Windows", action: nil, keyEquivalent: "")
            empty.isEnabled = false
            menu.addItem(empty)
            return
        }

        var counts: [String: Int] = [:]
        for window in windows {
            let item = NSMenuItem(
                title: "",
                action: #selector(togglePin(_:)),
                keyEquivalent: ""
            )
            item.target = self
            item.representedObject = NSNumber(value: window.windowID)
            item.state = pins[window.windowID] != nil ? .on : .off

            let trimmed = window.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let title = trimmed.isEmpty
                ? "\(Int(window.bounds.width))×\(Int(window.bounds.height))"
                : (trimmed.count > 64 ? String(trimmed.prefix(63)) + "…" : trimmed)
            let key = "\(window.appName)\u{1F}\(title)"
            let count = (counts[key] ?? 0) + 1
            counts[key] = count
            let suffix = count > 1 ? " (\(count))" : ""

            let label = NSMutableAttributedString(
                string: window.appName,
                attributes: [.font: NSFont.menuFont(ofSize: 0)]
            )
            label.append(NSAttributedString(
                string: " — \(title)\(suffix)",
                attributes: [
                    .font: NSFont.menuFont(ofSize: 0),
                    .foregroundColor: NSColor.secondaryLabelColor,
                ]
            ))
            item.attributedTitle = label
            item.toolTip = trimmed.isEmpty ? window.appName : "\(window.appName) — \(trimmed)"
            menu.addItem(item)
        }
    }

    // MARK: - Window list

    private func listWindows() -> [PinWindowEntry] {
        guard let list = CGWindowListCopyWindowInfo(
            [.optionOnScreenOnly, .excludeDesktopElements],
            kCGNullWindowID
        ) as? [[String: Any]] else {
            return []
        }

        let myPID = ProcessInfo.processInfo.processIdentifier
        var seen = Set<CGWindowID>()
        var windows: [PinWindowEntry] = []

        for info in list {
            guard
                let number = info[kCGWindowNumber as String] as? NSNumber,
                let pidNumber = info[kCGWindowOwnerPID as String] as? NSNumber,
                let layerNumber = info[kCGWindowLayer as String] as? NSNumber,
                layerNumber.intValue == 0,
                let boundsDict = info[kCGWindowBounds as String] as? [String: Any],
                let bounds = CGRect(dictionaryRepresentation: boundsDict as CFDictionary)
            else { continue }

            let pid = pid_t(pidNumber.int32Value)
            if pid == myPID { continue }
            if bounds.width < 120 || bounds.height < 80 { continue }

            // Window managers such as OmniWM park other Spaces by moving
            // windows off-screen. Only list windows whose centre is actually
            // on a display, otherwise the menu fills up with unusable entries.
            let centre = appKitPoint(fromQuartz: CGPoint(x: bounds.midX, y: bounds.midY))
            guard NSScreen.screens.contains(where: { $0.frame.contains(centre) }) else {
                continue
            }

            let alpha = (info[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 1
            if alpha < 0.05 { continue }

            let app = info[kCGWindowOwnerName as String] as? String ?? "App"
            if ["Window Server", "Dock", "Control Center", "SystemUIServer"].contains(app) {
                continue
            }

            let id = CGWindowID(number.uint32Value)
            guard seen.insert(id).inserted else { continue }

            windows.append(PinWindowEntry(
                windowID: id,
                pid: pid,
                appName: app,
                title: info[kCGWindowName as String] as? String ?? "",
                bounds: bounds
            ))
        }

        windows.sort {
            let aPinned = pins[$0.windowID] != nil
            let bPinned = pins[$1.windowID] != nil
            if aPinned != bPinned { return aPinned }
            let byApp = $0.appName.localizedCaseInsensitiveCompare($1.appName)
            if byApp != .orderedSame { return byApp == .orderedAscending }
            return $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending
        }
        return windows
    }

    // MARK: - Pin actions

    @objc private func togglePin(_ sender: NSMenuItem) {
        guard let number = sender.representedObject as? NSNumber else { return }
        let windowID = CGWindowID(number.uint32Value)
        if pins[windowID] != nil {
            removePin(windowID: windowID)
            sender.state = .off
        } else {
            sender.state = .on
            pin(windowID)
        }
    }

    @objc private func unpinAllAction(_ sender: NSMenuItem) {
        unpinAll()
    }

    @objc private func grantScreenRecording(_ sender: NSMenuItem) {
        CGRequestScreenCaptureAccess()
        openScreenRecordingSettings()
    }

    private func pin(_ windowID: CGWindowID) {
        guard pins[windowID] == nil else { return }
        guard ensureScreenRecording() else { return }

        SCShareableContent.getExcludingDesktopWindows(
            false,
            onScreenWindowsOnly: true
        ) { [weak self] content, error in
            guard let self else { return }
            if let error {
                DispatchQueue.main.async {
                    self.showAlert("Could Not Pin Window", error.localizedDescription)
                }
                return
            }
            guard let window = content?.windows.first(where: { $0.windowID == windowID }) else {
                DispatchQueue.main.async {
                    self.showAlert("Window Not Available", "That window is no longer on screen.")
                }
                return
            }
            DispatchQueue.main.async {
                self.startPin(window)
            }
        }
    }

    private func startPin(_ window: SCWindow) {
        let quartzFrame = window.frame
        let scale = screenScale(forQuartz: quartzFrame)
        let pixelSize = pixelSize(for: quartzFrame, scale: scale)
        let frame = appKitFrame(fromQuartz: quartzFrame)

        let panel = PinPanel(
            contentRect: frame,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        panel.becomesKeyOnlyIfNeeded = true
        panel.isFloatingPanel = true

        let videoView = PinVideoView(frame: CGRect(origin: .zero, size: frame.size))
        videoView.autoresizingMask = [.width, .height]
        panel.contentView = videoView

        let config = SCStreamConfiguration()
        config.width = Int(pixelSize.width)
        config.height = Int(pixelSize.height)
        config.minimumFrameInterval = CMTime(value: 1, timescale: 30)
        config.queueDepth = 3
        config.showsCursor = false
        config.pixelFormat = kCVPixelFormatType_32BGRA

        let pin = Pin(
            windowID: window.windowID,
            pid: window.owningApplication?.processID ?? 0,
            appName: window.owningApplication?.applicationName ?? "App",
            panel: panel,
            videoView: videoView,
            config: config,
            quartzFrame: quartzFrame,
            pixelSize: pixelSize,
            scale: scale
        )
        videoView.onClick = { [weak self, weak pin] event in
            guard let self, let pin else { return }
            self.activate(pin, event: event)
        }

        let filter = SCContentFilter(desktopIndependentWindow: window)
        let stream = SCStream(filter: filter, configuration: config, delegate: pin)
        let queue = DispatchQueue(
            label: "com.automations.pintotop.stream",
            qos: .userInitiated
        )
        do {
            try stream.addStreamOutput(pin, type: .screen, sampleHandlerQueue: queue)
        } catch {
            showAlert("Could Not Pin Window", error.localizedDescription)
            return
        }
        pin.stream = stream

        pins[window.windowID] = pin
        startTimerIfNeeded()
        panel.orderFrontRegardless()

        stream.startCapture { [weak self] error in
            guard let error else {
                pinLog("pinned \(window.windowID) \(pin.appName)")
                return
            }
            DispatchQueue.main.async {
                self?.removePin(windowID: window.windowID, error: error)
            }
        }
    }

    func removePin(windowID: CGWindowID, error: Error? = nil) {
        guard let pin = pins.removeValue(forKey: windowID) else { return }
        pin.stream?.stopCapture { _ in }
        pin.panel.orderOut(nil)
        pin.panel.close()
        if pins.isEmpty { stopTimer() }

        if let error {
            pinLog("stream stopped: \(error.localizedDescription)")
            showAlert("Pin Stopped", error.localizedDescription)
        }
    }

    func unpinAll() {
        for id in Array(pins.keys) {
            removePin(windowID: id)
        }
    }

    private func handleGlobalClick() {
        let point = NSEvent.mouseLocation
        for pin in pins.values where pin.panel.isVisible && pin.panel.frame.contains(point) {
            pinLog("global click in mirror")
            activate(pin)
            return
        }
    }

    private func activate(_ pin: Pin, event: NSEvent? = nil) {
        pin.panel.orderOut(nil)
        guard pin.pid > 0 else { return }

        // NSRunningApplication.activate is advisory on modern macOS. The
        // Accessibility frontmost attribute is authoritative and this app
        // already has Accessibility for the mouse engine.
        let appElement = AXUIElementCreateApplication(pin.pid)
        let result = AXUIElementSetAttributeValue(
            appElement,
            kAXFrontmostAttribute as CFString,
            kCFBooleanTrue
        )
        pinLog("activate pid=\(pin.pid) ax=\(result.rawValue)")
        if result != .success {
            NSRunningApplication(processIdentifier: pin.pid)?
                .activate(options: [.activateIgnoringOtherApps, .activateAllWindows])
        }

        if let event {
            forward(event)
        }
    }

    /// Replays the click or scroll that activated the mirror so the first
    /// interaction lands in the real window instead of only focusing it.
    private func forward(_ event: NSEvent) {
        let point = quartzPoint(fromAppKit: NSEvent.mouseLocation)
        let source = CGEventSource(stateID: .combinedSessionState)

        switch event.type {
        case .leftMouseDown, .rightMouseDown:
            let isRight = event.type == .rightMouseDown
            let downType: CGEventType = isRight ? .rightMouseDown : .leftMouseDown
            let upType: CGEventType = isRight ? .rightMouseUp : .leftMouseUp
            let button: CGMouseButton = isRight ? .right : .left

            guard
                let down = CGEvent(
                    mouseEventSource: source,
                    mouseType: downType,
                    mouseCursorPosition: point,
                    mouseButton: button
                ),
                let up = CGEvent(
                    mouseEventSource: source,
                    mouseType: upType,
                    mouseCursorPosition: point,
                    mouseButton: button
                )
            else { return }

            let clicks = Int64(max(1, event.clickCount))
            let flags = cgFlags(from: event.modifierFlags)
            for cg in [down, up] {
                cg.setIntegerValueField(.mouseEventClickState, value: clicks)
                cg.flags = flags
            }

            // Give the WindowServer a beat to bring the real window forward,
            // then replay the full click so the first tap acts immediately.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                down.post(tap: .cghidEventTap)
                up.post(tap: .cghidEventTap)
            }

        case .scrollWheel:
            guard let cg = event.cgEvent else { return }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                cg.post(tap: .cghidEventTap)
            }

        default:
            break
        }
    }

    private func quartzPoint(fromAppKit point: CGPoint) -> CGPoint {
        let mainHeight = NSScreen.screens.first?.frame.maxY ?? 0
        return CGPoint(x: point.x, y: mainHeight - point.y)
    }

    private func cgFlags(from flags: NSEvent.ModifierFlags) -> CGEventFlags {
        var result: CGEventFlags = []
        if flags.contains(.shift) { result.insert(.maskShift) }
        if flags.contains(.control) { result.insert(.maskControl) }
        if flags.contains(.option) { result.insert(.maskAlternate) }
        if flags.contains(.command) { result.insert(.maskCommand) }
        if flags.contains(.capsLock) { result.insert(.maskAlphaShift) }
        if flags.contains(.function) { result.insert(.maskSecondaryFn) }
        return result
    }

    // MARK: - Follow and visibility

    private func startTimerIfNeeded() {
        guard timer == nil else { return }
        let timer = Timer(timeInterval: 1.0 / 30.0, repeats: true) { [weak self] _ in
            self?.tick()
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func stopTimer() {
        timer?.invalidate()
        timer = nil
    }

    private func tick() {
        guard !pins.isEmpty else {
            stopTimer()
            return
        }

        let infos = windowInfoMap()
        let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier

        for (id, pin) in pins {
            guard let info = infos[id] else {
                if pin.panel.isVisible { pin.panel.orderOut(nil) }
                continue
            }

            let frame = appKitFrame(fromQuartz: info)
            if pin.panel.frame != frame {
                pin.panel.setFrame(frame, display: true)
            }

            if pin.lastQuartzFrame.size != info.size {
                pin.lastQuartzFrame = info
                updateStreamSize(pin)
            } else {
                pin.lastQuartzFrame = info
            }

            if frontmost == pin.pid {
                if pin.panel.isVisible { pin.panel.orderOut(nil) }
            } else if !pin.panel.isVisible {
                pin.panel.orderFrontRegardless()
            }
        }
    }

    private func updateVisibility() {
        let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier
        for pin in pins.values {
            if frontmost == pin.pid {
                if pin.panel.isVisible { pin.panel.orderOut(nil) }
            } else if !pin.panel.isVisible {
                pin.panel.orderFrontRegardless()
            }
        }
    }

    private func windowInfoMap() -> [CGWindowID: CGRect] {
        guard let list = CGWindowListCopyWindowInfo(
            [.optionOnScreenOnly, .excludeDesktopElements],
            kCGNullWindowID
        ) as? [[String: Any]] else {
            return [:]
        }

        var map: [CGWindowID: CGRect] = [:]
        for info in list {
            guard
                let number = info[kCGWindowNumber as String] as? NSNumber,
                let boundsDict = info[kCGWindowBounds as String] as? [String: Any],
                let bounds = CGRect(dictionaryRepresentation: boundsDict as CFDictionary)
            else { continue }

            let centre = appKitPoint(fromQuartz: CGPoint(x: bounds.midX, y: bounds.midY))
            guard NSScreen.screens.contains(where: { $0.frame.contains(centre) }) else {
                continue
            }
            map[CGWindowID(number.uint32Value)] = bounds
        }
        return map
    }

    private func updateStreamSize(_ pin: Pin) {
        let scale = screenScale(forQuartz: pin.lastQuartzFrame)
        pin.scale = scale
        let size = pixelSize(for: pin.lastQuartzFrame, scale: scale)
        guard size != pin.lastPixelSize else { return }
        pin.lastPixelSize = size
        pin.config.width = Int(size.width)
        pin.config.height = Int(size.height)
        guard let stream = pin.stream else { return }
        stream.updateConfiguration(pin.config) { _ in }
    }

    // MARK: - Geometry

    private func appKitFrame(fromQuartz rect: CGRect) -> CGRect {
        let mainHeight = NSScreen.screens.first?.frame.maxY ?? 0
        return CGRect(
            x: rect.origin.x,
            y: mainHeight - rect.maxY,
            width: rect.width,
            height: rect.height
        )
    }

    private func appKitPoint(fromQuartz point: CGPoint) -> CGPoint {
        let mainHeight = NSScreen.screens.first?.frame.maxY ?? 0
        return CGPoint(x: point.x, y: mainHeight - point.y)
    }

    private func screenScale(forQuartz rect: CGRect) -> CGFloat {
        let frame = appKitFrame(fromQuartz: rect)
        let screens = NSScreen.screens.filter { $0.frame.intersects(frame) }
        return screens.map(\.backingScaleFactor).max()
            ?? NSScreen.main?.backingScaleFactor
            ?? 2
    }

    private func pixelSize(for quartz: CGRect, scale: CGFloat) -> CGSize {
        CGSize(
            width: max(2, (quartz.width * scale).rounded()),
            height: max(2, (quartz.height * scale).rounded())
        )
    }

    // MARK: - Permission

    @discardableResult
    private func ensureScreenRecording() -> Bool {
        if CGPreflightScreenCaptureAccess() { return true }

        let alert = NSAlert()
        alert.messageText = "Screen Recording Permission Needed"
        alert.informativeText = """
        Automations mirrors the window with ScreenCaptureKit, so macOS needs \
        Screen Recording access. Enable Automations in System Settings → \
        Privacy & Security → Screen Recording, then quit and reopen Automations.
        """
        alert.addButton(withTitle: "Open Settings")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertFirstButtonReturn {
            CGRequestScreenCaptureAccess()
            openScreenRecordingSettings()
        }
        return false
    }

    private func openScreenRecordingSettings() {
        guard let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        ) else { return }
        NSWorkspace.shared.open(url)
    }

    private func showAlert(_ title: String, _ message: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}
