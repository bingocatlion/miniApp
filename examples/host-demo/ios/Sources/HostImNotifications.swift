import Foundation
import SwiftUI
import UIKit
import UserNotifications

/// Bridges system notification responses and APNs registration to the demo window.
@MainActor
final class HostImNotifications: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate, ObservableObject {
    @Published private(set) var openedReference: String?
    @Published private(set) var deviceToken: String?
    @Published private(set) var registrationFailed = false

    /// Installs the delegate early enough to handle a notification that launches the app.
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        return true
    }

    /// Requests alert permission on user action and registers provisioned iOS devices with APNs.
    func enable() async throws -> Bool {
        registrationFailed = false
        let allowed = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
        #if !targetEnvironment(simulator)
        if allowed { UIApplication.shared.registerForRemoteNotifications() }
        #endif
        return allowed
    }

    /// Receives the current APNs token without exposing it through UI or logs.
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        deviceToken = token.map { String(format: "%02x", $0) }.joined()
    }

    /// Reports a registration failure without exposing system or token details.
    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        registrationFailed = true
    }

    /// Hands the pending system tap to the window once, including on cold launch.
    func takeOpenedReference() -> String? {
        guard let reference = openedReference else { return nil }
        openedReference = nil
        return reference
    }

    /// Accepts taps on ordinary IM notifications and leaves authorization to the bound IM session.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping @Sendable () -> Void
    ) {
        let payload = response.notification.request.content.userInfo
        let reference = response.actionIdentifier == UNNotificationDefaultActionIdentifier && payload["type"] as? String == "im"
            ? payload["session_ref"] as? String : nil
        // UIKit restores the scene as part of the system's completion callback.
        Task { @MainActor in
            if let reference, reference.hasPrefix("conv_"), reference.utf8.count == 31 {
                self.openedReference = reference
            }
            completionHandler()
        }
    }
}
