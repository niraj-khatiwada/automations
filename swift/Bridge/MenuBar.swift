// MenuBarBridge
//
// The app's menu bar presence. Closing the main window hides it and switches
// the app to the accessory activation policy; the status item stays so the
// window can be reopened or the app quit. The event tap and timers keep running
// because the window is hidden, not destroyed.
//
// The status item uses the same lightning mark as the app icon, as a template
// image so it adapts to light and dark menu bars.

import AppKit
import Carbon

private let menuDebug = ProcessInfo.processInfo.environment["MB_DEBUG"] == "1"

private func menuLog(_ message: @autoclosure () -> String) {
    guard menuDebug else { return }
    FileHandle.standardError.write(Data(("MenuBar: " + message() + "\n").utf8))
}

public typealias MenuBarToggleDenoiserFn = @convention(c) (Int32) -> Void
public typealias MenuBarSelectInputFn = @convention(c) (UnsafePointer<CChar>?) -> Void

private final class MenuBarController: NSObject, NSMenuDelegate {
    static let shared = MenuBarController()

    private var statusItem: NSStatusItem?
    private var mainWindow: NSWindow?
    private var appName = "Automations"
    private var iconVisible = true
    private var quitting = false
    private var activity: NSObjectProtocol?
    private let audioQueue = DispatchQueue(label: "com.automations.menubar.audio", qos: .userInitiated)
    private let callbackLock = NSLock()
    private var onToggleDenoiserFn: MenuBarToggleDenoiserFn?
    private var onSelectInputFn: MenuBarSelectInputFn?

    func install(appName: String) {
        if let statusItem {
            statusItem.isVisible = iconVisible
            return
        }
        self.appName = appName
        // A hidden menu bar app with no visible window is a candidate for the
        // system's automatic termination. Hold an activity for the lifetime of
        // the process so AppKit/TAL cannot quit it behind our back.
        activity = ProcessInfo.processInfo.beginActivity(
            options: [
                .userInitiatedAllowingIdleSystemSleep,
                .automaticTerminationDisabled,
                .suddenTerminationDisabled,
            ],
            reason: "Automations are running"
        )
        Self.keepAlive()
        mainWindow = appWindow()
        menuLog("install name=\(appName) window=\(mainWindow?.title ?? "nil") windows=\(NSApp.windows.map { "\($0.title)#\($0.isVisible)" }.joined(separator: ","))")

        // TAL sends a Quit AppleEvent to idle background apps. Refuse it while
        // automations are running; the status menu and Cmd+Q quit explicitly.
        NSAppleEventManager.shared().setEventHandler(
            self,
            andSelector: #selector(handleQuitAppleEvent(_:withReplyEvent:)),
            forEventClass: AEEventClass(kCoreEventClass),
            andEventID: AEEventID(kAEQuitApplication)
        )

        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        // Automations owns a second, optional status item for Orca. Without
        // explicit names macOS auto-assigns generic Item-N slots and can clear
        // this item's state when the Orca item is removed or toggled.
        item.autosaveName = "\(Bundle.main.bundleIdentifier ?? "ai-automations").menu-bar"
        item.isVisible = iconVisible
        if let button = item.button {
            button.image = Self.boltImage()
            button.image?.isTemplate = true
            button.toolTip = appName
            button.setAccessibilityLabel(appName)
        }

        let menu = NSMenu()
        menu.delegate = self
        rebuildMenu(menu)

        item.menu = menu
        statusItem = item
    }

    func setAudioCallbacks(
        toggleDenoiser: MenuBarToggleDenoiserFn?,
        selectInput: MenuBarSelectInputFn?
    ) {
        callbackLock.lock()
        onToggleDenoiserFn = toggleDenoiser
        onSelectInputFn = selectInput
        callbackLock.unlock()
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        rebuildMenu(menu)
    }

    private func sectionHeader(_ title: String) -> NSMenuItem {
        if #available(macOS 14.0, *) {
            return NSMenuItem.sectionHeader(title: title)
        }
        let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        item.isEnabled = false
        return item
    }

    private func rebuildMenu(_ menu: NSMenu) {
        menu.removeAllItems()

        let open = NSMenuItem(
            title: "Open \(appName)",
            action: #selector(openWindow(_:)),
            keyEquivalent: ""
        )
        open.target = self
        menu.addItem(open)
        menu.addItem(.separator())

        let audio = CleanMicController.shared.menuBarAudioSnapshot()

        menu.addItem(sectionHeader("Output"))
        if audio.outputs.isEmpty {
            let empty = NSMenuItem(title: "No Output Devices", action: nil, keyEquivalent: "")
            empty.isEnabled = false
            menu.addItem(empty)
        } else {
            for dev in audio.outputs {
                let item = NSMenuItem(
                    title: dev.name,
                    action: #selector(selectOutputDevice(_:)),
                    keyEquivalent: ""
                )
                item.target = self
                item.state = dev.isSelected ? .on : .off
                item.representedObject = dev.uid
                menu.addItem(item)
            }
        }

        menu.addItem(.separator())
        menu.addItem(sectionHeader(audio.denoiserOn ? "Input · Denoiser On" : "Input"))
        if audio.inputs.isEmpty {
            let empty = NSMenuItem(title: "No Input Devices", action: nil, keyEquivalent: "")
            empty.isEnabled = false
            menu.addItem(empty)
        } else {
            for dev in audio.inputs {
                let item = NSMenuItem(
                    title: dev.name,
                    action: #selector(selectInputDevice(_:)),
                    keyEquivalent: ""
                )
                item.target = self
                item.state = dev.isSelected ? .on : .off
                item.representedObject = dev.uid
                menu.addItem(item)
            }
        }

        let denoiserTitle = (audio.denoiserOn || audio.canEnableDenoiser)
            ? "Global Clean Mic"
            : "Global Clean Mic (Setup in App…)"
        let denoiserItem = NSMenuItem(
            title: denoiserTitle,
            action: #selector(toggleDenoiser(_:)),
            keyEquivalent: ""
        )
        denoiserItem.target = self
        denoiserItem.state = audio.denoiserOn ? .on : .off
        menu.addItem(denoiserItem)

        if #available(macOS 12.3, *) {
            menu.addItem(.separator())
            menu.addItem(PinToTopController.shared.menuItem())
        }

        menu.addItem(.separator())

        let quit = NSMenuItem(
            title: "Quit \(appName)",
            action: #selector(quitApp(_:)),
            keyEquivalent: "q"
        )
        quit.keyEquivalentModifierMask = [.command]
        quit.target = self
        menu.addItem(quit)
    }

    @objc private func selectOutputDevice(_ sender: NSMenuItem) {
        guard let uid = sender.representedObject as? String, !uid.isEmpty else { return }
        audioQueue.async {
            _ = CleanMicController.shared.selectOutputDevice(uid: uid)
        }
    }

    @objc private func selectInputDevice(_ sender: NSMenuItem) {
        guard let uid = sender.representedObject as? String, !uid.isEmpty else { return }
        callbackLock.lock()
        let selectFn = onSelectInputFn
        callbackLock.unlock()

        audioQueue.async {
            let ok = CleanMicController.shared.selectInputDeviceFromMenuBar(uid: uid)
            if ok, let selectFn {
                uid.withCString { cstr in
                    selectFn(cstr)
                }
            }
        }
    }

    @objc private func toggleDenoiser(_ sender: NSMenuItem) {
        let snapshot = CleanMicController.shared.menuBarAudioSnapshot()
        if !snapshot.denoiserOn && !snapshot.canEnableDenoiser {
            openWindow(sender)
            return
        }
        let nextOn = !snapshot.denoiserOn
        callbackLock.lock()
        let toggleFn = onToggleDenoiserFn
        callbackLock.unlock()
        toggleFn?(nextOn ? 1 : 0)
    }

    /// Returns true when the close was handled by hiding the window.
    /// During a real quit, returns false so the window can close.
    func hideWindow() -> Bool {
        menuLog("hide quitting=\(quitting) window=\(mainWindow?.title ?? "nil")")
        guard !quitting else {
            return false
        }
        guard let window = appWindow() else {
            menuLog("hide: no window")
            NSApp.setActivationPolicy(.accessory)
            return false
        }
        window.orderOut(nil)
        NSApp.setActivationPolicy(.accessory)
        Self.keepAlive()
        menuLog("hide: ordered out \(window.title)")
        return true
    }

    func beginQuit() {
        menuLog("begin quit")
        quitting = true
    }

    func setIconVisible(_ visible: Bool) {
        if !Thread.isMainThread {
            DispatchQueue.main.async { self.setIconVisible(visible) }
            return
        }
        iconVisible = visible
        statusItem?.isVisible = visible
        menuLog("icon visible=\(visible)")
    }

    @objc func openWindow(_ sender: Any?) {
        menuLog("open")
        NSApp.setActivationPolicy(.regular)
        if let window = appWindow() {
            if window.isMiniaturized {
                window.deminiaturize(nil)
            }
            window.makeKeyAndOrderFront(nil)
        }
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowVisible() -> Bool {
        if NSApp.activationPolicy() != .regular {
            return false
        }
        guard let window = appWindow() else {
            return NSApp.windows.contains { $0.isVisible && !$0.isMiniaturized }
        }
        return window.isVisible && !window.isMiniaturized
    }

    @objc private func quitApp(_ sender: Any?) {
        menuLog("quit menu")
        quitting = true
        NSApp.terminate(nil)
    }

    @objc private func handleQuitAppleEvent(
        _ event: NSAppleEventDescriptor,
        withReplyEvent reply: NSAppleEventDescriptor
    ) {
        let reason = event.paramDescriptor(forKeyword: AEKeyword(kAEQuitReason))
            ?? event.attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason))
        // System logout, restart and shutdown include a quit reason. TAL's
        // background quit does not, so refuse that one while automations run.
        let isSystemQuit = reason != nil
        menuLog(
            "quit apple event quitting=\(quitting) reason=\(String(describing: reason))"
        )
        if quitting || isSystemQuit {
            quitting = true
            NSApp.reply(toApplicationShouldTerminate: true)
        } else {
            NSApp.reply(toApplicationShouldTerminate: false)
        }
    }

    private func appWindow() -> NSWindow? {
        if let window = mainWindow {
            return window
        }
        let found = NSApp.keyWindow
            ?? NSApp.mainWindow
            ?? NSApp.windows.first { window in
                window.styleMask.contains(.titled) && window.canBecomeMain
            }
        mainWindow = found
        return found
    }

    private static func keepAlive() {
        ProcessInfo.processInfo.disableAutomaticTermination("Automations are running")
        ProcessInfo.processInfo.disableSuddenTermination()
    }

    private static func boltImage() -> NSImage {
        let size = NSSize(width: 18, height: 18)
        let image = NSImage(size: size, flipped: false) { _ in
            NSColor.black.setFill()
            let bolt = NSBezierPath()
            bolt.move(to: NSPoint(x: 10.8, y: 17.2))
            bolt.line(to: NSPoint(x: 4.2, y: 9.8))
            bolt.line(to: NSPoint(x: 8.4, y: 9.8))
            bolt.line(to: NSPoint(x: 6.9, y: 0.8))
            bolt.line(to: NSPoint(x: 13.8, y: 8.8))
            bolt.line(to: NSPoint(x: 9.6, y: 8.8))
            bolt.close()
            bolt.lineJoinStyle = .round
            bolt.fill()
            return true
        }
        image.isTemplate = true
        return image
    }
}

/// Opens the main window. The Orca status menu uses this as a fallback when
/// the main Automations menu bar icon is hidden.
func openAutomationsWindow() {
    if Thread.isMainThread {
        MenuBarController.shared.openWindow(nil)
    } else {
        DispatchQueue.main.async {
            MenuBarController.shared.openWindow(nil)
        }
    }
}

@_cdecl("mb_menu_bar_install")
public func mbMenuBarInstall(_ appName: UnsafePointer<CChar>?) {
    let name = appName.map { String(cString: $0) } ?? "Automations"
    if Thread.isMainThread {
        MenuBarController.shared.install(appName: name)
    } else {
        DispatchQueue.main.async {
            MenuBarController.shared.install(appName: name)
        }
    }
}

@_cdecl("mb_set_menu_bar_icon")
public func mbSetMenuBarIcon(_ visible: Int32) {
    MenuBarController.shared.setIconVisible(visible != 0)
}

/// Returns 1 when the window was hidden and the close should be cancelled.
@_cdecl("mb_menu_bar_hide")
public func mbMenuBarHide() -> Int32 {
    if Thread.isMainThread {
        return MenuBarController.shared.hideWindow() ? 1 : 0
    }
    DispatchQueue.main.async {
        _ = MenuBarController.shared.hideWindow()
    }
    return 1
}

@_cdecl("mb_menu_bar_open")
public func mbMenuBarOpen() {
    openAutomationsWindow()
}

@_cdecl("mb_menu_bar_set_activation_policy")
public func mbMenuBarSetActivationPolicy(_ regular: Int32) {
    let policy: NSApplication.ActivationPolicy = regular != 0 ? .regular : .accessory
    if Thread.isMainThread {
        NSApp.setActivationPolicy(policy)
    } else {
        DispatchQueue.main.async {
            NSApp.setActivationPolicy(policy)
        }
    }
}

@_cdecl("mb_menu_bar_begin_quit")
public func mbMenuBarBeginQuit() {
    if Thread.isMainThread {
        MenuBarController.shared.beginQuit()
    } else {
        DispatchQueue.main.async {
            MenuBarController.shared.beginQuit()
        }
    }
}

@_cdecl("mb_menu_bar_window_visible")
public func mbMenuBarWindowVisible() -> Int32 {
    if Thread.isMainThread {
        return MenuBarController.shared.windowVisible() ? 1 : 0
    }
    return NSApp.activationPolicy() == .regular ? 1 : 0
}

@_cdecl("mb_menu_bar_set_audio_callbacks")
public func mbMenuBarSetAudioCallbacks(
    _ toggleDenoiser: MenuBarToggleDenoiserFn?,
    _ selectInput: MenuBarSelectInputFn?
) {
    MenuBarController.shared.setAudioCallbacks(
        toggleDenoiser: toggleDenoiser,
        selectInput: selectInput
    )
}

@_cdecl("mb_menu_bar_audio_snapshot")
public func mbMenuBarAudioSnapshot() -> UnsafeMutablePointer<CChar>? {
    let snapshot = CleanMicController.shared.menuBarAudioSnapshot()
    let payload: [String: Any] = [
        "denoiser_on": snapshot.denoiserOn,
        "can_enable_denoiser": snapshot.canEnableDenoiser,
        "outputs": snapshot.outputs.map {
            ["id": Int($0.id), "uid": $0.uid, "name": $0.name, "selected": $0.isSelected]
        },
        "inputs": snapshot.inputs.map {
            ["id": Int($0.id), "uid": $0.uid, "name": $0.name, "selected": $0.isSelected]
        },
    ]
    guard let data = try? JSONSerialization.data(withJSONObject: payload, options: []),
          let json = String(data: data, encoding: .utf8) else {
        return strdup("{}")
    }
    return strdup(json)
}
