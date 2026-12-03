// OrcaStatusBar
//
// An optional menu bar item owned by Automations that mirrors Orca's agent
// state. Orca's own status item is a template image, so another process cannot
// recolor it; this controller creates a separate item with the same Orca glyph
// and tints the whole glyph red, amber, or green.

import AppKit
import Foundation

private let orcaBundleIdentifier = "com.stablyai.orca"
private let orcaRefreshInterval: TimeInterval = 2.0
private let orcaCLITimeout: TimeInterval = 8.0

private func orcaJSONString(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

private struct OrcaQueryResult {
    var running: Bool
    var active: Bool = false
    var state: String
    var summary: String
    var error: String?
}

private final class OrcaStatusBarController: NSObject {
    static let shared = OrcaStatusBarController()

    private var statusItem: NSStatusItem?
    private var refreshTimer: Timer?
    private var isRefreshing = false
    private var enabled = false
    private var activityOnly = false
    private var showErrors = true
    private var activitySeen = false
    private var active = false
    private var installed = false
    private var running = false
    private var state = "idle"
    private var summary = "idle"
    private var errorMessage: String?
    private var appURL: URL?
    private var cliURL: URL?
    private var lastAckedAt: Date?
    private var iconCache: NSImage?

    private var summaryItem: NSMenuItem?
    private var openItem: NSMenuItem?
    private var quitItem: NSMenuItem?

    private let queryQueue = DispatchQueue(
        label: "com.nirajkhatiwada.ai-automations.orca-status",
        qos: .utility
    )

    private override init() {
        super.init()
        refreshPaths()

        let center = NSWorkspace.shared.notificationCenter
        center.addObserver(
            self,
            selector: #selector(workspaceAppChanged(_:)),
            name: NSWorkspace.didActivateApplicationNotification,
            object: nil
        )
        center.addObserver(
            self,
            selector: #selector(workspaceAppChanged(_:)),
            name: NSWorkspace.didLaunchApplicationNotification,
            object: nil
        )
        center.addObserver(
            self,
            selector: #selector(workspaceAppChanged(_:)),
            name: NSWorkspace.didTerminateApplicationNotification,
            object: nil
        )
    }

    deinit {
        refreshTimer?.invalidate()
        NSWorkspace.shared.notificationCenter.removeObserver(self)
    }

    // MARK: - Public state

    func snapshot() -> [String: Any] {
        if !Thread.isMainThread {
            var result: [String: Any] = [:]
            DispatchQueue.main.sync { result = self.snapshot() }
            return result
        }

        refreshPaths()
        if enabled && installed && statusItem == nil {
            installItem()
        }
        updateVisibility()
        return statusObject()
    }

    func setEnabled(_ makeEnabled: Bool, activityOnly: Bool) -> [String: Any] {
        if !Thread.isMainThread {
            var result: [String: Any] = [:]
            DispatchQueue.main.sync {
                result = self.setEnabled(makeEnabled, activityOnly: activityOnly)
            }
            return result
        }

        let modeChanged = self.activityOnly != activityOnly
        self.activityOnly = activityOnly
        if modeChanged && activityOnly {
            activitySeen = false
            lastAckedAt = Date()
        }

        refreshPaths()
        enabled = makeEnabled

        if makeEnabled {
            activitySeen = false
            if installed {
                installItem()
                refreshNow()
            }
        } else {
            removeItem()
        }
        updateVisibility()
        return statusObject()
    }

    func setShowErrors(_ show: Bool) -> [String: Any] {
        if !Thread.isMainThread {
            var result: [String: Any] = [:]
            DispatchQueue.main.sync { result = self.setShowErrors(show) }
            return result
        }

        showErrors = show
        if enabled && statusItem != nil {
            refreshNow()
        }
        return statusObject()
    }

    func refreshNow() {
        if !Thread.isMainThread {
            DispatchQueue.main.async { self.refreshNow() }
            return
        }
        tick()
    }

    @objc func openAutomations(_ sender: Any?) {
        openAutomationsWindow()
    }

    @objc func openOrca(_ sender: Any?) {
        refreshPaths()
        if let app = runningApplication() {
            app.activate(options: [.activateAllWindows])
            return
        }
        guard let appURL else { return }

        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(at: appURL, configuration: configuration) {
            _, error in
            if let error {
                self.errorMessage = error.localizedDescription
                DispatchQueue.main.async {
                    self.updateMenuAndIcon()
                }
            }
        }
    }

    @objc func quitOrca(_ sender: Any?) {
        for app in NSRunningApplication.runningApplications(
            withBundleIdentifier: orcaBundleIdentifier
        ) {
            app.terminate()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) {
            self.refreshNow()
        }
    }

    // MARK: - Menu bar item

    private func installItem() {
        guard statusItem == nil else { return }

        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        // Keep this item's persisted state separate from the main Automations
        // item; otherwise macOS can clear one when the other is toggled.
        item.autosaveName = "\(Bundle.main.bundleIdentifier ?? "ai-automations").orca"
        if let button = item.button {
            button.image = menuBarImage(for: state)
            button.imagePosition = .imageOnly
            button.imageScaling = .scaleProportionallyDown
            button.toolTip = summary
            button.setAccessibilityLabel("Orca agent status")
        }

        let menu = NSMenu()
        menu.autoenablesItems = false

        let summary = NSMenuItem(title: self.summary, action: nil, keyEquivalent: "")
        summary.isEnabled = false
        menu.addItem(summary)
        menu.addItem(.separator())

        let openApp = NSMenuItem(
            title: "Open Automations",
            action: #selector(openAutomations(_:)),
            keyEquivalent: ""
        )
        openApp.target = self
        menu.addItem(openApp)

        let open = NSMenuItem(
            title: "Open Orca",
            action: #selector(openOrca(_:)),
            keyEquivalent: ""
        )
        open.target = self
        menu.addItem(open)
        menu.addItem(.separator())

        let quit = NSMenuItem(
            title: "Quit Orca",
            action: #selector(quitOrca(_:)),
            keyEquivalent: ""
        )
        quit.target = self
        menu.addItem(quit)

        item.menu = menu
        statusItem = item
        summaryItem = summary
        openItem = open
        quitItem = quit
        item.isVisible = !activityOnly

        updateMenuAndIcon()
        startTimer()
    }

    private func removeItem() {
        refreshTimer?.invalidate()
        refreshTimer = nil
        if let statusItem {
            NSStatusBar.system.removeStatusItem(statusItem)
        }
        statusItem = nil
        summaryItem = nil
        openItem = nil
        quitItem = nil
        isRefreshing = false
        activitySeen = false
    }

    private func startTimer() {
        refreshTimer?.invalidate()
        let timer = Timer(timeInterval: orcaRefreshInterval, repeats: true) { [weak self] _ in
            self?.tick()
        }
        RunLoop.main.add(timer, forMode: .common)
        refreshTimer = timer
    }

    private func tick() {
        guard enabled, statusItem != nil, !isRefreshing else { return }
        isRefreshing = true

        let now = Date()
        let orcaFocused =
            NSWorkspace.shared.frontmostApplication?.bundleIdentifier == orcaBundleIdentifier
        if orcaFocused {
            lastAckedAt = now
        }
        running = runningApplication() != nil

        let ack = lastAckedAt
        let cliURL = self.cliURL
        let appInstalled = installed
        let appRunning = running
        let showErrors = self.showErrors

        queryQueue.async { [weak self] in
            guard let self else { return }
            let result = self.queryOrca(
                cliURL: cliURL,
                installed: appInstalled,
                running: appRunning,
                ack: ack,
                showErrors: showErrors
            )
            DispatchQueue.main.async {
                self.isRefreshing = false
                self.apply(result)
            }
        }
    }

    private func queryOrca(
        cliURL: URL?,
        installed: Bool,
        running: Bool,
        ack: Date?,
        showErrors: Bool
    ) -> OrcaQueryResult {
        guard installed else {
            return OrcaQueryResult(
                running: false,
                state: "idle",
                summary: "Orca not installed",
                error: nil
            )
        }
        guard running else {
            return OrcaQueryResult(
                running: false,
                state: "idle",
                summary: "Orca not running",
                error: nil
            )
        }
        guard let cliURL else {
            return OrcaQueryResult(
                running: true,
                state: "idle",
                summary: "Orca CLI unavailable",
                error: "The Orca CLI was not found inside the app bundle."
            )
        }

        let process = Process()
        process.executableURL = cliURL
        process.arguments = ["worktree", "ps", "--limit", "200", "--json"]
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice

        let timeout = DispatchWorkItem {
            if process.isRunning {
                process.terminate()
            }
        }
        DispatchQueue.global(qos: .utility).asyncAfter(
            deadline: .now() + orcaCLITimeout,
            execute: timeout
        )

        do {
            try process.run()
        } catch {
            timeout.cancel()
            return OrcaQueryResult(
                running: true,
                state: "idle",
                summary: "Orca unavailable",
                error: error.localizedDescription
            )
        }

        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        timeout.cancel()

        guard process.terminationStatus == 0 else {
            return OrcaQueryResult(
                running: true,
                state: "idle",
                summary: "Orca unavailable",
                error: "Orca CLI exited with status \(process.terminationStatus)."
            )
        }

        guard
            let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let result = root["result"] as? [String: Any],
            let worktrees = result["worktrees"] as? [[String: Any]]
        else {
            return OrcaQueryResult(
                running: true,
                state: "idle",
                summary: "Orca unavailable",
                error: "Orca returned an unreadable status."
            )
        }

        return aggregate(worktrees: worktrees, ack: ack, showErrors: showErrors)
    }

    private func aggregate(
        worktrees: [[String: Any]],
        ack: Date?,
        showErrors: Bool
    ) -> OrcaQueryResult {
        var working = 0
        var needs = 0
        var errors = 0
        var doneUnseen = 0
        let ackMilliseconds = ack.map { Int64($0.timeIntervalSince1970 * 1000) }

        for worktree in worktrees {
            let unread = worktree["unread"] as? Bool ?? false
            let agents = worktree["agents"] as? [[String: Any]] ?? []
            for agent in agents {
                guard let agentState = agent["state"] as? String else { continue }
                switch agentState {
                case "working":
                    working += 1
                case "waiting", "blocked":
                    needs += 1
                case "done":
                    let main = agent["mainAgent"] as? [String: Any]
                    let outcome = main?["outcome"] as? String
                    let interrupted = agent["interrupted"] as? Bool ?? false
                    let isError =
                        outcome == "failure"
                        || outcome == "interruption"
                        || (interrupted && outcome != "cancellation")

                    let completedAt =
                        (agent["stateStartedAt"] as? NSNumber)?.int64Value
                        ?? (agent["updatedAt"] as? NSNumber)?.int64Value
                        ?? 0
                    let activity = agent["activity"] as? [String: Any]
                    let activityUnread = activity?["unread"] as? Bool ?? unread
                    let isUnseen: Bool
                    if let ackMilliseconds {
                        isUnseen = completedAt > ackMilliseconds
                    } else {
                        isUnseen = activityUnread
                    }

                    if isError {
                        if showErrors && isUnseen {
                            errors += 1
                        }
                    } else if outcome != "cancellation" && outcome != "superseded" && isUnseen {
                        doneUnseen += 1
                    }
                default:
                    break
                }
            }
        }

        let state: String
        if needs > 0 || errors > 0 {
            state = "needs"
        } else if doneUnseen > 0 {
            state = "done"
        } else if working > 0 {
            state = "working"
        } else {
            state = "idle"
        }

        var parts: [String] = []
        if needs > 0 {
            let noun = needs == 1 ? "agent" : "agents"
            let verb = needs == 1 ? "needs" : "need"
            parts.append("\(needs) \(noun) \(verb) you")
        }
        if errors > 0 {
            let noun = errors == 1 ? "agent" : "agents"
            parts.append("\(errors) \(noun) failed")
        }
        if working > 0 {
            let noun = working == 1 ? "agent" : "agents"
            parts.append("\(working) \(noun) working")
        }
        if doneUnseen > 0 {
            let noun = doneUnseen == 1 ? "agent" : "agents"
            parts.append("\(doneUnseen) \(noun) finished")
        }
        if parts.isEmpty {
            parts.append("idle")
        }

        return OrcaQueryResult(
            running: true,
            active: working > 0 || needs > 0,
            state: state,
            summary: parts.joined(separator: " · "),
            error: nil
        )
    }

    private func apply(_ result: OrcaQueryResult) {
        running = result.running
        active = result.active
        state = result.state
        summary = result.summary
        errorMessage = result.error

        let orcaFocused =
            NSWorkspace.shared.frontmostApplication?.bundleIdentifier == orcaBundleIdentifier
        if !result.running {
            activitySeen = false
        } else if result.active {
            activitySeen = true
        } else if orcaFocused {
            activitySeen = false
        }

        if installed && enabled && statusItem == nil {
            installItem()
        }
        updateMenuAndIcon()
    }

    private func updateMenuAndIcon() {
        guard let button = statusItem?.button else { return }
        button.image = menuBarImage(for: state)
        button.image?.isTemplate = tintColor(for: state) == nil
        button.toolTip = summary
        button.contentTintColor = nil

        summaryItem?.title = summary
        openItem?.isEnabled = installed
        quitItem?.isEnabled = running
        updateVisibility()
    }

    private func updateVisibility() {
        guard let item = statusItem else { return }
        if !enabled {
            item.isVisible = false
            return
        }
        if !activityOnly {
            item.isVisible = true
            return
        }
        item.isVisible = running && activitySeen && (active || state != "idle")
    }

    private func menuBarImage(for state: String) -> NSImage? {
        guard let icon = orcaIcon() else { return nil }
        guard let color = tintColor(for: state) else {
            return icon
        }
        let tinted = NSImage(size: icon.size, flipped: false) { rect in
            color.setFill()
            rect.fill()
            icon.draw(
                in: rect,
                from: NSRect(origin: .zero, size: icon.size),
                operation: .destinationIn,
                fraction: 1.0
            )
            return true
        }
        tinted.isTemplate = false
        return tinted
    }

    private func tintColor(for state: String) -> NSColor? {
        switch state {
        case "needs":
            return .systemRed
        case "done":
            return .systemGreen
        case "working":
            return .systemOrange
        default:
            return nil
        }
    }

    private func orcaIcon() -> NSImage? {
        if let iconCache {
            return iconCache
        }

        let icon = NSImage(size: NSSize(width: 18, height: 18))
        if let appURL {
            let base = appURL.appendingPathComponent(
                "Contents/Resources/app.asar.unpacked/resources/tray/orca-menu-barTemplate.png"
            )
            let retina = appURL.appendingPathComponent(
                "Contents/Resources/app.asar.unpacked/resources/tray/orca-menu-barTemplate@2x.png"
            )
            for path in [base.path, retina.path] {
                guard let source = NSImage(contentsOfFile: path) else { continue }
                for representation in source.representations {
                    representation.size = NSSize(width: 18, height: 18)
                    icon.addRepresentation(representation)
                }
            }
        }

        if icon.representations.isEmpty,
           let fallback = NSImage(
               systemSymbolName: "terminal.fill",
               accessibilityDescription: "Orca"
           ) {
            fallback.size = NSSize(width: 17, height: 17)
            fallback.isTemplate = true
            iconCache = fallback
            return fallback
        }

        icon.isTemplate = true
        if !icon.representations.isEmpty {
            iconCache = icon
        }
        return icon.representations.isEmpty ? nil : icon
    }

    private func statusObject() -> [String: Any] {
        [
            "installed": installed,
            "enabled": enabled,
            "activity_only": activityOnly,
            "show_errors": showErrors,
            "visible": statusItem?.isVisible ?? false,
            "running": running,
            "state": state,
            "summary": summary,
            "error": errorMessage ?? NSNull(),
        ]
    }

    private func refreshPaths() {
        let workspaceURL = NSWorkspace.shared.urlForApplication(
            withBundleIdentifier: orcaBundleIdentifier
        )
        let fallbackURL = URL(fileURLWithPath: "/Applications/Orca.app")
        let foundURL = workspaceURL
            ?? (FileManager.default.fileExists(atPath: fallbackURL.path) ? fallbackURL : nil)

        appURL = foundURL
        installed = foundURL != nil

        if let foundURL {
            let candidate = foundURL.appendingPathComponent("Contents/Resources/bin/orca")
            cliURL = FileManager.default.isExecutableFile(atPath: candidate.path)
                ? candidate
                : nil
        } else {
            cliURL = nil
            running = false
        }

        if !installed && statusItem != nil {
            removeItem()
        }
        iconCache = nil
    }

    private func runningApplication() -> NSRunningApplication? {
        NSRunningApplication.runningApplications(
            withBundleIdentifier: orcaBundleIdentifier
        ).first
    }

    @objc private func workspaceAppChanged(_ notification: Notification) {
        guard
            let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication,
            app.bundleIdentifier == orcaBundleIdentifier
        else {
            return
        }

        if notification.name == NSWorkspace.didActivateApplicationNotification {
            lastAckedAt = Date()
        }
        refreshNow()
    }
}

@_cdecl("mb_orca_menu_bar_status")
public func mbOrcaMenuBarStatus() -> UnsafeMutablePointer<CChar>? {
    orcaJSONString(OrcaStatusBarController.shared.snapshot())
}

@_cdecl("mb_set_orca_menu_bar")
public func mbSetOrcaMenuBar(
    _ enabled: Int32,
    _ activityOnly: Int32
) -> UnsafeMutablePointer<CChar>? {
    orcaJSONString(
        OrcaStatusBarController.shared.setEnabled(
            enabled != 0,
            activityOnly: activityOnly != 0
        )
    )
}

@_cdecl("mb_set_orca_show_errors")
public func mbSetOrcaShowErrors(_ show: Int32) -> UnsafeMutablePointer<CChar>? {
    orcaJSONString(OrcaStatusBarController.shared.setShowErrors(show != 0))
}

@_cdecl("mb_open_orca")
public func mbOpenOrca() {
    OrcaStatusBarController.shared.openOrca(nil)
}
