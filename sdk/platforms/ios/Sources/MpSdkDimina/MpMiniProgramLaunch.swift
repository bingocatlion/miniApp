import Dimina
import MpSdk
import OSLog
import UIKit

/// The platform refused admission. The host can localize the structured decision.
public struct MpLaunchRefused: Error {
    public let code = 9018
    public let errorKey = "sdk.launch_refused"
    public let reason: String?
    public let action: String?
    public let uninstallError: Error?
}

/// Local failures while presenting an allowed mini-program launch.
public enum MpMiniProgramLaunchError: Error {
    case invalidPlan
    case presentationInProgress
    case presentationFailed
    case closed
}

/// A presented Dimina container and the authorization that belongs to it.
@MainActor
public final class MpMiniProgramLaunch {
    public let appId: String
    private let sdk: MpSdk
    private let bridgeRoute: BridgeStreamRoute
    private var app: DMPApp?
    private var ticket: String?

    /// Retains the presentation and keeps the ticket private to its lifecycle.
    fileprivate init(appId: String, sdk: MpSdk, app: DMPApp, ticket: String, bridgeRoute: BridgeStreamRoute) {
        self.appId = appId
        self.sdk = sdk
        self.bridgeRoute = bridgeRoute
        self.app = app
        self.ticket = ticket
    }

    /// Binds the account to this presentation's ticket and canonical app.
    public func bindApp(hostUserToken: String? = nil) async throws -> AppSession {
        guard let ticket else { throw MpMiniProgramLaunchError.closed }
        return try await sdk.bindApp(appId: appId, options: BindOptions(
            launchTicket: ticket, hostUserToken: hostUserToken
        ))
    }

    #if MP_HOST_BRIDGE_UI_TEST
    /// Lets the fixture close the native ticket while the worker can still observe terminal events.
    func fixtureTicket() throws -> String {
        guard let ticket else { throw MpMiniProgramLaunchError.closed }
        return ticket
    }
    #endif

    /// Ends a visible presentation from host code and releases its ticket.
    public func close() async throws {
        guard let app else { return }
        try await app.closeMiniProgram()
        try containerDidClose()
    }

    /// Call after Dimina has returned to the host, including after capsule close.
    /// Discards the retained runtime so a later launch loads a fresh query.
    public func containerDidClose() throws {
        guard let ticket else { return }
        self.ticket = nil
        bridgeRoute.close()
        let closedApp = app
        app = nil
        defer { closedApp?.destroy() }
        try sdk.closeLaunchTicket(ticket: ticket, appId: appId)
    }
}

extension MpPlatform {
    private static let launchLog = Logger(subsystem: "co.mp.sdk", category: "dimina-launch")
    private static var presentingMiniProgram = false

    /// Checks the platform, then opens the canonical app in the host navigation stack.
    /// The host retains the result and retires it when the container leaves the stack.
    public static func startMiniProgram(
        sdk: MpSdk, appId: String, appName: String, navigationController: UINavigationController,
        query: [String: Any] = [:]
    ) async throws -> MpMiniProgramLaunch {
        guard !presentingMiniProgram else { throw MpMiniProgramLaunchError.presentationInProgress }
        presentingMiniProgram = true
        defer { presentingMiniProgram = false }

        let origin = navigationController.topViewController
        let plan = try await sdk.prepareLaunch(appId: appId)
        let manager = DMPAppManager.sharedInstance()
        launchLog.debug("iOS mini-program launch allowed=\(plan.allowed, privacy: .public)")
        guard plan.allowed else {
            var uninstallError: Error?
            if plan.action == "uninstall", let canonical = plan.appId {
                do {
                    try await manager.uninstallMiniProgram(appId: canonical, clearUserData: false)
                } catch {
                    uninstallError = error
                    launchLog.debug("iOS mini-program package removal failed")
                }
            }
            throw MpLaunchRefused(reason: plan.reason, action: plan.action, uninstallError: uninstallError)
        }

        guard let canonical = plan.appId, let ticket = plan.ticket else {
            throw MpMiniProgramLaunchError.invalidPlan
        }
        let app: DMPApp
        let navigator: DMPNavigator
        let entry: String
        do {
            try Task.checkCancellation()
            guard let manifestUrl = plan.manifestUrl, let entryPath = plan.entryPath else {
                throw MpMiniProgramLaunchError.invalidPlan
            }
            guard origin != nil, navigationController.topViewController === origin else {
                throw MpMiniProgramLaunchError.presentationFailed
            }
            try sdk.verifyLaunchTicket(ticket: ticket, appId: canonical)
            entry = entryPath
            var config = DMPAppConfig(appName: appName, appId: canonical)
            config.updateManifestUrl = manifestUrl
            app = manager.appWithConfig(appConfig: config)
            guard let owner = app.getNavigator() else { throw MpMiniProgramLaunchError.presentationFailed }
            // DiminaKit reuses a live instance even when appWithConfig receives another manifest.
            guard owner.getTopPageRecord() == nil else { throw MpMiniProgramLaunchError.presentationInProgress }
            navigator = owner
        } catch {
            try? sdk.closeLaunchTicket(ticket: ticket, appId: canonical)
            throw error
        }

        let bridgeRoute = BridgeStreamRoute(sdk: sdk, ticket: ticket, appId: canonical)
        var launchQuery = query
        launchQuery["__mpt"] = ticket
        launchQuery["__mpa"] = canonical
        launchQuery["__mpTransport"] = launchTransport
        launchQuery["__mpStream"] = bridgeRoute.identifier
        navigator.setup(navigationController: navigationController)
        let session = MpMiniProgramLaunch(appId: canonical, sdk: sdk, app: app, ticket: ticket, bridgeRoute: bridgeRoute)
        await app.launch(launchConfig: DMPLaunchConfig(
            appEntryPath: entry, query: launchQuery, scene: DMPScene.fromMainEntry.rawValue
        ))
        guard navigator.getTopPageRecord() != nil, navigationController.topViewController !== origin else {
            try? session.containerDidClose()
            throw MpMiniProgramLaunchError.presentationFailed
        }
        do {
            try Task.checkCancellation()
            try sdk.verifyLaunchTicket(ticket: ticket, appId: canonical)
        } catch {
            try? await session.close()
            throw error
        }
        return session
    }
}
