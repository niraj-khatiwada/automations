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
import Carbon
import CoreMedia
import CoreVideo
import Darwin
import ScreenCaptureKit

public typealias PinToTopShowAllSpacesFn = @convention(c) (Int32) -> Void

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
    var windowID: CGWindowID
    let pid: pid_t
    let appName: String
    var title: String
    let panel: PinPanel
    let videoView: PinVideoView
    let config: SCStreamConfiguration
    var stream: SCStream?
    var lastQuartzFrame: CGRect
    var displayFrame: CGRect
    var lastPixelSize: CGSize
    var scale: CGFloat
    var desiredVisible = false
    var desiredSince = Date.distantPast
    var suppressUntil = Date.distantPast
    var missingSince: Date?
    var rebinding = false
    var lastRebindAttempt = Date.distantPast

    init(
        windowID: CGWindowID,
        pid: pid_t,
        appName: String,
        title: String,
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
        self.title = title
        self.panel = panel
        self.videoView = videoView
        self.config = config
        self.lastQuartzFrame = quartzFrame
        self.displayFrame = quartzFrame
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
        DispatchQueue.main.async { [weak self] in
            guard let self, self.stream === stream else { return }
            PinToTopController.shared.removePin(windowID: self.windowID, error: error)
        }
    }
}

@available(macOS 12.3, *)
final class PinToTopController: NSObject {
    private typealias AXWindowIDFunction = @convention(c) (
        AXUIElement,
        UnsafeMutablePointer<CGWindowID>
    ) -> AXError

    static let shared = PinToTopController()

    /// Maps an Accessibility window to its CGWindowID. This is the only
    /// reliable way to tell two same-frame windows of one app apart.
    private static let axWindowIDFunction: AXWindowIDFunction? = {
        guard
            let symbol = dlsym(
                UnsafeMutableRawPointer(bitPattern: -2),
                "_AXUIElementGetWindow"
            )
        else { return nil }
        return unsafeBitCast(symbol, to: AXWindowIDFunction.self)
    }()

    private var pins: [CGWindowID: Pin] = [:]
    private var timer: Timer?
    private var activationObserver: NSObjectProtocol?
    private var terminateObserver: NSObjectProtocol?
    private var hotKeyRef: EventHotKeyRef?
    private var hotKeyHandler: EventHandlerRef?
    private var hotKeyCounter: UInt32 = 0
    private var lastExternalPID: pid_t = 0
    private(set) var showOnAllSpaces = true
    private var showAllSpacesCallback: PinToTopShowAllSpacesFn?

    private override init() {
        super.init()
        activationObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let self else { return }
            if let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication,
               app.processIdentifier != ProcessInfo.processInfo.processIdentifier {
                self.lastExternalPID = app.processIdentifier
            }
            self.updateVisibility()
        }
        terminateObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            self?.unpinAll()
        }
        if let front = NSWorkspace.shared.frontmostApplication,
           front.processIdentifier != ProcessInfo.processInfo.processIdentifier {
            lastExternalPID = front.processIdentifier
        }
        installHotKeyHandler()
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

        let showAll = NSMenuItem(
            title: "Show on all spaces",
            action: #selector(toggleShowAllSpaces(_:)),
            keyEquivalent: ""
        )
        showAll.target = self
        showAll.state = showOnAllSpaces ? .on : .off
        menu.addItem(showAll)
        menu.addItem(.separator())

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

            // Tiling window managers and Spaces can park windows off-screen.
            // Only list windows whose centre is actually on a display,
            // otherwise the menu fills up with unusable entries.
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

    @objc private func toggleShowAllSpaces(_ sender: NSMenuItem) {
        let next = !showOnAllSpaces
        setShowOnAllSpaces(next)
        sender.state = next ? .on : .off
        showAllSpacesCallback?(next ? 1 : 0)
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
        panel.collectionBehavior = showOnAllSpaces
            ? [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle, .stationary]
            : [.fullScreenAuxiliary, .ignoresCycle]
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
            title: window.title ?? "",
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

    // MARK: - Global shortcut

    func setShowAllSpacesCallback(_ callback: PinToTopShowAllSpacesFn?) {
        showAllSpacesCallback = callback
    }

    func setShowOnAllSpaces(_ on: Bool) {
        guard showOnAllSpaces != on else { return }
        showOnAllSpaces = on
        let behavior: NSWindow.CollectionBehavior = on
            ? [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle, .stationary]
            : [.fullScreenAuxiliary, .ignoresCycle]
        for pin in pins.values {
            pin.panel.collectionBehavior = behavior
        }
        tick()
    }

    func setHotkey(keyCode: UInt32, flags: UInt64) -> Bool {
        guard keyCode != 0 else {
            unregisterHotKey()
            return true
        }
        installHotKeyHandler()

        var carbonModifiers: UInt32 = 0
        if flags & 0x0010_0000 != 0 { carbonModifiers |= UInt32(cmdKey) }
        if flags & 0x0002_0000 != 0 { carbonModifiers |= UInt32(shiftKey) }
        if flags & 0x0008_0000 != 0 { carbonModifiers |= UInt32(optionKey) }
        if flags & 0x0004_0000 != 0 { carbonModifiers |= UInt32(controlKey) }

        hotKeyCounter &+= 1
        let hotKeyID = EventHotKeyID(
            signature: OSType(0x5049_4E54), // 'PINT'
            id: hotKeyCounter
        )
        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(
            keyCode,
            carbonModifiers,
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &ref
        )
        guard status == noErr, let ref else {
            pinLog("hotkey register failed: \(status)")
            return false
        }
        if let old = hotKeyRef {
            UnregisterEventHotKey(old)
        }
        hotKeyRef = ref
        pinLog("hotkey registered key=\(keyCode) mods=\(carbonModifiers)")
        return true
    }

    private func unregisterHotKey() {
        if let hotKeyRef {
            UnregisterEventHotKey(hotKeyRef)
            self.hotKeyRef = nil
        }
    }

    private func installHotKeyHandler() {
        guard hotKeyHandler == nil else { return }
        var eventType = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        let handler: EventHandlerUPP = { _, _, userData in
            guard let userData else { return OSStatus(eventNotHandledErr) }
            let controller = Unmanaged<PinToTopController>
                .fromOpaque(userData)
                .takeUnretainedValue()
            controller.toggleFrontmostPin()
            return noErr
        }
        let status = InstallEventHandler(
            GetApplicationEventTarget(),
            handler,
            1,
            &eventType,
            Unmanaged.passUnretained(self).toOpaque(),
            &hotKeyHandler
        )
        if status != noErr {
            pinLog("hotkey handler install failed: \(status)")
        }
    }

    private func toggleFrontmostPin() {
        let ownPID = ProcessInfo.processInfo.processIdentifier
        let front = NSWorkspace.shared.frontmostApplication
        let pid = front?.processIdentifier == ownPID
            ? lastExternalPID
            : front?.processIdentifier
        guard let pid, pid > 0 else {
            NSSound.beep()
            return
        }
        guard let focused = focusedWindow(pid: pid),
              let windowID = axWindowID(focused) else {
            pinLog("hotkey: no focused window for pid \(pid)")
            NSSound.beep()
            return
        }
        pinLog("hotkey: toggle window \(windowID) pid \(pid)")
        if pins[windowID] != nil {
            removePin(windowID: windowID)
        } else {
            pin(windowID)
        }
    }

    private func activate(_ pin: Pin, event: NSEvent? = nil) {
        pin.suppressUntil = Date().addingTimeInterval(0.6)
        pin.desiredVisible = false
        pin.desiredSince = Date()
        pin.panel.orderOut(nil)
        guard pin.pid > 0 else { return }

        focus(pin)

        if let event {
            forward(event)
        }
    }

    /// Brings the exact pinned window forward, not just its app. Activating an
    /// app with several windows otherwise raises whichever window was last
    /// key, which is why a pinned sibling could stay buried.
    private func focus(_ pin: Pin) {
        let appElement = AXUIElementCreateApplication(pin.pid)

        // NSRunningApplication.activate is advisory on modern macOS. The
        // Accessibility frontmost attribute is authoritative and this app
        // already has Accessibility for the mouse engine.
        let front = AXUIElementSetAttributeValue(
            appElement,
            kAXFrontmostAttribute as CFString,
            kCFBooleanTrue
        )

        if let windows = axValue(appElement, kAXWindowsAttribute) as? [AXUIElement] {
            let target = windows.first(where: { axWindowID($0) == pin.windowID })
                ?? matchingWindow(for: pin, in: windows)
            if let target {
                AXUIElementPerformAction(target, kAXRaiseAction as CFString)
                AXUIElementSetAttributeValue(
                    target,
                    kAXMainAttribute as CFString,
                    kCFBooleanTrue
                )
                AXUIElementSetAttributeValue(
                    target,
                    kAXFocusedAttribute as CFString,
                    kCFBooleanTrue
                )
            }
        }

        pinLog("activate pid=\(pin.pid) ax=\(front.rawValue)")
        if front != .success {
            NSRunningApplication(processIdentifier: pin.pid)?
                .activate(options: [.activateIgnoringOtherApps, .activateAllWindows])
        }
    }

    private func matchingWindow(for pin: Pin, in windows: [AXUIElement]) -> AXUIElement? {
        let target = pin.lastQuartzFrame
        var best: (window: AXUIElement, score: CGFloat, titleMatches: Bool)?

        for window in windows {
            guard let frame = axFrame(window) else { continue }
            let score =
                abs(frame.origin.x - target.origin.x)
                + abs(frame.origin.y - target.origin.y)
                + abs(frame.width - target.width)
                + abs(frame.height - target.height)
            if score > 12 { continue }

            let title = axString(window, kAXTitleAttribute)
            let titleMatches = titlesMatch(pin.title, title)

            if let current = best {
                if titleMatches && !current.titleMatches {
                    best = (window, score, true)
                } else if titleMatches == current.titleMatches && score < current.score {
                    best = (window, score, titleMatches)
                }
            } else {
                best = (window, score, titleMatches)
            }
        }
        return best?.window
    }

    private func titlesMatch(_ left: String, _ right: String) -> Bool {
        let a = left.trimmingCharacters(in: .whitespacesAndNewlines)
        let b = right.trimmingCharacters(in: .whitespacesAndNewlines)
        if a.isEmpty || b.isEmpty { return false }
        // ScreenCaptureKit reports the window title; Accessibility may append
        // the app name ("Home / X" vs "Home / X - Brave Canary").
        return a == b || a.hasPrefix(b) || b.hasPrefix(a)
    }

    private func axValue(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
        var value: CFTypeRef?
        AXUIElementCopyAttributeValue(element, attribute as CFString, &value)
        return value
    }

    private func axString(_ element: AXUIElement, _ attribute: String) -> String {
        (axValue(element, attribute) as? String) ?? ""
    }

    private func axFrame(_ element: AXUIElement) -> CGRect? {
        guard
            let positionValue = axValue(element, kAXPositionAttribute),
            let sizeValue = axValue(element, kAXSizeAttribute),
            CFGetTypeID(positionValue) == AXValueGetTypeID(),
            CFGetTypeID(sizeValue) == AXValueGetTypeID()
        else { return nil }

        var position = CGPoint.zero
        var size = CGSize.zero
        guard
            AXValueGetValue(positionValue as! AXValue, .cgPoint, &position),
            AXValueGetValue(sizeValue as! AXValue, .cgSize, &size)
        else { return nil }
        return CGRect(origin: position, size: size)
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

        let allSnapshot = windowSnapshot(options: .optionAll)
        let onScreenSnapshot = windowSnapshot(options: .optionOnScreenOnly)
        let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier
        let now = Date()

        for (id, pin) in pins {
            let allInfo = allSnapshot.frames[id]
            let onScreenInfo = onScreenSnapshot.frames[id]
            let visibleInfo = showOnAllSpaces ? allInfo : onScreenInfo

            if !showOnAllSpaces {
                // Current-workspace mode: the window must be on this Space and
                // fully visible. Otherwise the pin is hidden.
                guard let info = visibleInfo, isFullyVisible(info) else {
                    if allInfo == nil {
                        if pin.missingSince == nil {
                            pin.missingSince = now
                        }
                        if now.timeIntervalSince(pin.missingSince ?? now) < 30 {
                            rebindIfNeeded(pin)
                        }
                    } else {
                        pin.missingSince = nil
                    }
                    if pin.panel.isVisible { pin.panel.orderOut(nil) }
                    pin.desiredVisible = false
                    pin.desiredSince = now
                    continue
                }

                pin.missingSince = nil
                pin.displayFrame = info
                let previous = pin.lastQuartzFrame
                let sizeChanged = previous.size != info.size
                pin.lastQuartzFrame = info
                if sizeChanged { updateStreamSize(pin) }
                if let name = allSnapshot.names[id], !name.isEmpty {
                    pin.title = name
                }

                let frame = appKitFrame(fromQuartz: info)
                if pin.panel.frame != frame {
                    pin.panel.setFrame(frame, display: true)
                }

                let shouldShow = shouldShowMirror(
                    pin: pin,
                    frontmost: frontmost,
                    snapshot: onScreenSnapshot,
                    onScreen: true,
                    now: now
                )
                applyVisibility(pin: pin, shouldShow: shouldShow, now: now)
                continue
            }

            // All-workspaces mode: keep the pin visible even when the window
            // is parked off-screen, frozen at its last visible frame.
            guard let info = allInfo else {
                if pin.missingSince == nil {
                    pin.missingSince = now
                }
                if now.timeIntervalSince(pin.missingSince ?? now) < 30 {
                    rebindIfNeeded(pin)
                }
                continue
            }
            pin.missingSince = nil

            if let name = allSnapshot.names[id], !name.isEmpty {
                pin.title = name
            }

            let fullyVisible = isFullyVisible(info)
            if fullyVisible {
                pin.displayFrame = info
            }

            let previous = pin.lastQuartzFrame
            let sizeChanged = previous.size != info.size
            pin.lastQuartzFrame = info
            if fullyVisible && sizeChanged {
                updateStreamSize(pin)
            }

            let frame = appKitFrame(fromQuartz: pin.displayFrame)
            if pin.panel.frame != frame {
                pin.panel.setFrame(frame, display: true)
            }

            let shouldShow = shouldShowMirror(
                pin: pin,
                frontmost: frontmost,
                snapshot: allSnapshot,
                onScreen: onScreenInfo != nil,
                now: now
            )
            applyVisibility(pin: pin, shouldShow: shouldShow, now: now)
        }
    }

    private func applyVisibility(pin: Pin, shouldShow: Bool, now: Date) {
        if shouldShow != pin.desiredVisible {
            pin.desiredVisible = shouldShow
            pin.desiredSince = now
        }

        // Debounce the transition. Window order and key-window state can
        // flicker for a frame while an app raises a window; waiting a beat
        // keeps the mirror from flashing on every click.
        guard now.timeIntervalSince(pin.desiredSince) >= 0.15 else { return }
        if shouldShow {
            if !pin.panel.isVisible { pin.panel.orderFrontRegardless() }
        } else if pin.panel.isVisible {
            pin.panel.orderOut(nil)
        }
    }

    private func shouldShowMirror(
        pin: Pin,
        frontmost: pid_t?,
        snapshot: WindowSnapshot,
        onScreen: Bool,
        now: Date
    ) -> Bool {
        guard snapshot.frames[pin.windowID] != nil else { return false }
        if now < pin.suppressUntil { return false }

        // If the source window is not on the current Space/screen (another
        // workspace, or parked off-screen by a window manager), the mirror is
        // the only visible copy, so always show it regardless of which app is
        // frontmost or which window is focused.
        if !onScreen { return true }

        guard frontmost == pin.pid else { return true }

        // The app is active and its window is on this Space. Hide the mirror
        // only when the pinned window is the window the app is actually using;
        // if a sibling window is key, keep the mirror above it.
        if let focused = focusedWindow(for: pin) {
            if let focusedID = axWindowID(focused) {
                return focusedID != pin.windowID
            }
            return !axWindowMatches(pin, focused)
        }
        return snapshot.fronts[pin.pid] != pin.windowID
    }

    private func axWindowID(_ window: AXUIElement) -> CGWindowID? {
        guard let function = Self.axWindowIDFunction else { return nil }
        var id: CGWindowID = 0
        guard function(window, &id) == .success, id != 0 else { return nil }
        return id
    }

    private func focusedWindow(for pin: Pin) -> AXUIElement? {
        focusedWindow(pid: pin.pid)
    }

    private func focusedWindow(pid: pid_t) -> AXUIElement? {
        let app = AXUIElementCreateApplication(pid)
        guard
            let value = axValue(app, kAXFocusedWindowAttribute),
            CFGetTypeID(value) == AXUIElementGetTypeID()
        else { return nil }
        return (value as! AXUIElement)
    }

    private func axWindowMatches(_ pin: Pin, _ window: AXUIElement) -> Bool {
        guard let frame = axFrame(window) else { return false }
        let target = pin.lastQuartzFrame
        let score =
            abs(frame.origin.x - target.origin.x)
            + abs(frame.origin.y - target.origin.y)
            + abs(frame.width - target.width)
            + abs(frame.height - target.height)
        if score > 12 { return false }

        let title = axString(window, kAXTitleAttribute)
        if !pin.title.isEmpty && !title.isEmpty {
            return titlesMatch(pin.title, title)
        }
        return true
    }

    private func updateVisibility() {
        tick()
    }

    /// Window managers and Spaces can recreate a window (iPhone Mirroring does
    /// this). Re-resolve the source by pid + title/frame instead of leaving the
    /// pin attached to a dead CGWindowID.
    private func rebindIfNeeded(_ pin: Pin) {
        guard !pin.rebinding else { return }
        let now = Date()
        guard now.timeIntervalSince(pin.lastRebindAttempt) >= 1.5 else { return }
        pin.lastRebindAttempt = now
        pin.rebinding = true

        let pid = pin.pid
        let oldID = pin.windowID
        let oldTitle = pin.title
        let oldFrame = pin.lastQuartzFrame

        SCShareableContent.getExcludingDesktopWindows(
            false,
            onScreenWindowsOnly: !showOnAllSpaces
        ) { [weak self] content, _ in
            guard let self else { return }
            DispatchQueue.main.async {
                pin.rebinding = false
                guard let content else { return }

                let candidates = content.windows.filter {
                    $0.windowID != oldID &&
                    $0.owningApplication?.processID == pid
                }
                let titleMatch = candidates.first {
                    self.titlesMatch(oldTitle, $0.title ?? "")
                }
                let target = titleMatch ?? candidates.min {
                    self.frameScore($0.frame, oldFrame)
                        < self.frameScore($1.frame, oldFrame)
                }
                guard let target else { return }
                if titleMatch == nil && self.frameScore(target.frame, oldFrame) > 40 {
                    return
                }
                self.rebind(pin, to: target)
            }
        }
    }

    private func frameScore(_ frame: CGRect, _ target: CGRect) -> CGFloat {
        abs(frame.origin.x - target.origin.x)
            + abs(frame.origin.y - target.origin.y)
            + abs(frame.width - target.width)
            + abs(frame.height - target.height)
    }

    private func rebind(_ pin: Pin, to window: SCWindow) {
        let frame = window.frame
        let scale = screenScale(forQuartz: frame)
        let size = pixelSize(for: frame, scale: scale)

        pin.config.width = Int(size.width)
        pin.config.height = Int(size.height)

        let filter = SCContentFilter(desktopIndependentWindow: window)
        let stream = SCStream(filter: filter, configuration: pin.config, delegate: pin)
        let queue = DispatchQueue(
            label: "com.automations.pintotop.stream",
            qos: .userInitiated
        )
        do {
            try stream.addStreamOutput(pin, type: .screen, sampleHandlerQueue: queue)
        } catch {
            pinLog("rebind output failed: \(error.localizedDescription)")
            return
        }

        let oldID = pin.windowID
        let oldStream = pin.stream

        pin.windowID = window.windowID
        pin.title = window.title ?? ""
        pin.lastQuartzFrame = frame
        if isFullyVisible(frame) {
            pin.displayFrame = frame
        }
        pin.lastPixelSize = size
        pin.scale = scale
        pin.missingSince = nil
        pin.suppressUntil = Date().addingTimeInterval(0.3)
        pin.desiredVisible = false
        pin.desiredSince = Date()
        pin.stream = stream

        // The dictionary is keyed by window id; re-key it so unpin and the
        // menu checkmarks keep pointing at the same pin.
        pins.removeValue(forKey: oldID)
        pins[pin.windowID] = pin

        stream.startCapture { error in
            if let error {
                pinLog("rebind start failed: \(error.localizedDescription)")
            } else {
                pinLog("rebound \(pin.windowID) \(pin.appName)")
            }
        }
        oldStream?.stopCapture { _ in }
        pin.panel.setFrame(appKitFrame(fromQuartz: pin.displayFrame), display: true)
    }

    private struct WindowSnapshot {
        var frames: [CGWindowID: CGRect] = [:]
        var names: [CGWindowID: String] = [:]
        var fronts: [pid_t: CGWindowID] = [:]
    }

    private func windowSnapshot(options: CGWindowListOption) -> WindowSnapshot {
        var snapshot = WindowSnapshot()
        guard let list = CGWindowListCopyWindowInfo(
            options.union(.excludeDesktopElements),
            kCGNullWindowID
        ) as? [[String: Any]] else {
            return snapshot
        }

        // CGWindowListCopyWindowInfo returns windows front-to-back, so the
        // first layer-0 window for a pid is that app's front window.
        for info in list {
            guard
                let number = info[kCGWindowNumber as String] as? NSNumber,
                let pidNumber = info[kCGWindowOwnerPID as String] as? NSNumber,
                let layerNumber = info[kCGWindowLayer as String] as? NSNumber,
                layerNumber.intValue == 0,
                let boundsDict = info[kCGWindowBounds as String] as? [String: Any],
                let bounds = CGRect(dictionaryRepresentation: boundsDict as CFDictionary)
            else { continue }

            let id = CGWindowID(number.uint32Value)
            let pid = pid_t(pidNumber.int32Value)
            snapshot.frames[id] = bounds
            snapshot.names[id] = info[kCGWindowName as String] as? String ?? ""
            if snapshot.fronts[pid] == nil {
                snapshot.fronts[pid] = id
            }
        }
        return snapshot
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

    /// A pinned window only makes sense while the whole window is on a display.
    /// A window sliding to another workspace is partially off-screen and would
    /// otherwise leave the mirror trailing behind it.
    private func isFullyVisible(_ quartzFrame: CGRect) -> Bool {
        let frame = appKitFrame(fromQuartz: quartzFrame)
        let area = frame.width * frame.height
        guard area > 0 else { return false }
        let visible = NSScreen.screens.reduce(CGFloat(0)) { total, screen in
            let intersection = screen.frame.intersection(frame)
            guard !intersection.isNull else { return total }
            return total + intersection.width * intersection.height
        }
        return visible / area >= 0.98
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

@_cdecl("mb_pintotop_set_hotkey")
public func mbPinToTopSetHotkey(_ keyCode: UInt32, _ flags: UInt64) -> Int32 {
    guard #available(macOS 12.3, *) else { return 0 }
    if Thread.isMainThread {
        return PinToTopController.shared.setHotkey(keyCode: keyCode, flags: flags) ? 1 : 0
    }
    var ok = false
    DispatchQueue.main.sync {
        ok = PinToTopController.shared.setHotkey(keyCode: keyCode, flags: flags)
    }
    return ok ? 1 : 0
}

@_cdecl("mb_pintotop_set_show_on_all_spaces")
public func mbPinToTopSetShowOnAllSpaces(_ on: Int32) {
    guard #available(macOS 12.3, *) else { return }
    if Thread.isMainThread {
        PinToTopController.shared.setShowOnAllSpaces(on != 0)
    } else {
        DispatchQueue.main.async {
            PinToTopController.shared.setShowOnAllSpaces(on != 0)
        }
    }
}

@_cdecl("mb_pintotop_set_show_all_spaces_callback")
public func mbPinToTopSetShowAllSpacesCallback(_ callback: PinToTopShowAllSpacesFn?) {
    guard #available(macOS 12.3, *) else { return }
    PinToTopController.shared.setShowAllSpacesCallback(callback)
}
