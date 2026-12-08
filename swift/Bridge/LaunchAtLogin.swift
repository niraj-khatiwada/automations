// LaunchAtLoginBridge
//
// Registers the app itself as a macOS login item with SMAppService. macOS keeps
// the registration, so the UI reads the live status instead of storing a copy.
// Only a signed app bundle can register; a plain `cargo run` binary reports
// that the option is unavailable.

import AppKit
import Carbon
import Foundation
import ServiceManagement

private func launchAtLoginJSON(_ object: [String: Any]) -> UnsafeMutablePointer<CChar>? {
    guard
        let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
        let text = String(data: data, encoding: .utf8)
    else {
        return strdup("{}")
    }
    return text.withCString { strdup($0) }
}

private func isAppBundle() -> Bool {
    Bundle.main.bundleURL.pathExtension.lowercased() == "app"
}

private func launchAtLoginSnapshot(error: String? = nil) -> [String: Any] {
    var snapshot: [String: Any] = [
        "supported": false,
        "bundled": isAppBundle(),
        "enabled": false,
        "requires_approval": false,
    ]

    #if compiler(>=5.8)
    if #available(macOS 13.0, *), isAppBundle() {
        snapshot["supported"] = true
        switch SMAppService.mainApp.status {
        case .enabled:
            snapshot["enabled"] = true
        case .requiresApproval:
            // Registered, but macOS is waiting for the user to allow it in
            // System Settings. Keep the switch on so the user's choice is
            // visible, and show the approval note in the settings page.
            snapshot["enabled"] = true
            snapshot["requires_approval"] = true
        case .notRegistered, .notFound:
            // macOS 27 reports .notFound for an app that has never been
            // registered. Both mean the same thing here: the option is off.
            break
        @unknown default:
            break
        }
    }
    #endif

    if let error {
        snapshot["error"] = error
    }
    return snapshot
}

/// {"supported":bool,"bundled":bool,"enabled":bool,"requires_approval":bool}
@_cdecl("mb_launch_at_login_status")
public func mbLaunchAtLoginStatus() -> UnsafeMutablePointer<CChar>? {
    launchAtLoginJSON(launchAtLoginSnapshot())
}

/// Register or unregister the main app as a login item. Returns the same
/// snapshot as `mb_launch_at_login_status`, plus an `error` when the change
/// was refused by macOS.
@_cdecl("mb_set_launch_at_login")
public func mbSetLaunchAtLogin(_ enabled: Int32) -> UnsafeMutablePointer<CChar>? {
    var failure: String?

    #if compiler(>=5.8)
    if #available(macOS 13.0, *), isAppBundle() {
        let service = SMAppService.mainApp
        do {
            if enabled != 0 {
                try service.register()
            } else {
                try service.unregister()
            }
        } catch {
            // Already registered/unregistered is harmless: report the live
            // status and let the switch settle on the truth.
            failure = error.localizedDescription
        }
    }
    #endif

    return launchAtLoginJSON(launchAtLoginSnapshot(error: failure))
}

/// Open System Settings → General → Login Items.
@_cdecl("mb_open_login_items_settings")
public func mbOpenLoginItemsSettings() {
    if #available(macOS 13.0, *) {
        SMAppService.openSystemSettingsLoginItems()
    } else {
        NSWorkspace.shared.open(
            URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension")!
        )
    }
}

/// Returns 1 when macOS launched the app as a login item (SMAppService /
/// Login Items), or 0 for a normal user launch. Query synchronously inside
/// applicationDidFinishLaunching while the initial kAEOpenApplication Apple
/// Event is still current.
@_cdecl("mb_launched_at_login")
public func mbLaunchedAtLogin() -> Int32 {
    if ProcessInfo.processInfo.environment["MB_LAUNCHED_AT_LOGIN"] == "1" {
        return 1
    }
    guard let event = NSAppleEventManager.shared().currentAppleEvent else {
        return 0
    }
    guard
        event.eventClass == AEEventClass(kCoreEventClass),
        event.eventID == AEEventID(kAEOpenApplication)
    else {
        return 0
    }
    if event.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
        == OSType(keyAELaunchedAsLogInItem)
    {
        return 1
    }
    if event.paramDescriptor(forKeyword: AEKeyword(keyAELaunchedAsLogInItem)) != nil {
        return 1
    }
    return 0
}
