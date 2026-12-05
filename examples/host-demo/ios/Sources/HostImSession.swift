import Foundation
#if canImport(MpSdk)
import MpSdk
#endif

/// One ticket-bound private chat session. The caller retains the SDK until this session closes.
@MainActor
final class HostImSession {
    private let sdk: MpSdk
    private let app: AppSession
    private let appID: String
    private let ticket: String
    private let interactiveConsent: Bool
    private var messages: Subscription?
    private var readiness: Subscription?
    private var im: ImClient?

    /// Binds an approved launch ticket to the separately authenticated host account.
    static func bind(sdk: MpSdk, appID: String, ticket: String, hostUserToken: String) async throws -> HostImSession {
        try sdk.verifyLaunchTicket(ticket: ticket, appId: appID)
        let app = try await sdk.bindApp(
            appId: appID,
            options: BindOptions(launchTicket: ticket, hostUserToken: hostUserToken)
        )
        return HostImSession(sdk: sdk, app: app, appID: appID, ticket: ticket)
    }

    /// Retains only this launch's SDK and application handles.
    init(sdk: MpSdk, app: AppSession, appID: String, ticket: String, interactiveConsent: Bool = false) {
        self.sdk = sdk
        self.app = app
        self.appID = appID
        self.ticket = ticket
        self.interactiveConsent = interactiveConsent
    }

    /// Initializes callbacks before the first connection so initial synchronization is observable.
    func subscribe(messageListener: ImMessageListener, readinessListener: EventListener) async throws {
        guard messages == nil, readiness == nil else { return }
        let messageSubscription = try app.subscribeImMessages(listener: messageListener)
        do {
            let request: [String: Any] = [
                "__mp": ["v": 1, "appId": appID, "ticket": ticket, "rid": UUIDv7.new()]
            ]
            let json = try JSONSerialization.data(withJSONObject: request)
            _ = try await sdk.bridgeInvoke(
                module: "MPUpdate", event: "MPUpdate.watch",
                dataJson: String(decoding: json, as: UTF8.self), platformAppId: appID
            )
            readiness = try sdk.bridgeSubscribe(
                module: "MPUpdate", ticket: ticket, listener: readinessListener, platformAppId: appID
            )
            messages = messageSubscription
        } catch {
            messageSubscription.cancel()
            throw error
        }
    }

    /// Opens or reopens the SDK connection with the same ticket, subscriptions and outbox.
    func connect() async throws {
        im = try await interactiveConsent ? app.imWithConsent() : app.im()
    }

    /// Reads the account confirmed by the current Wire2 session.
    func userID() throws -> String {
        String(try requireClient().userId())
    }

    /// Pauses the current transport without discarding the ticket or cached history.
    func disconnect() async throws {
        try await requireClient().disconnect()
    }

    /// Registers this device for the APNs environment used by the signed host build.
    func registerPushToken(_ token: String) async throws {
        #if MP_HOST_APNS_PRODUCTION
        let provider = ImPushTokenProvider.apns
        #else
        let provider = ImPushTokenProvider.apnsSandbox
        #endif
        try await requireClient().registerPushToken(provider: provider, token: token)
    }

    /// Reopens the bound channel and resolves a notification after account synchronization.
    func resolveNotification(_ reference: String) async throws -> String? {
        try await connect()
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(10))
        while try app.readiness().im != .caughtUp {
            guard clock.now < deadline else { throw SessionError.synchronizationTimeout }
            try await clock.sleep(for: .milliseconds(100))
        }
        return try await requireClient().resolvePrivatePushPeer(sessionRef: reference).map { String($0) }
    }

    /// Reads the most recent messages from the authenticated conversation.
    func history(conversation: String, limit: Int32 = 50) async throws -> ImHistoryPage {
        let query = ImHistoryQuery(beforeConvSeq: nil, afterConvSeq: nil, aroundConvSeq: nil, limit: limit)
        return try await requireClient().history(conversation: conversation, query: query)
    }

    /// Persists a private text submission under its caller-owned UUIDv7.
    func send(conversation: String, id: String, text: String) async throws {
        try await requireClient().send(conversation: conversation, clientMessageId: id, text: text)
    }

    /// Reads the persistent receipt for the given submission.
    func sendStatus(id: String) async throws -> ImSendStatus? {
        try await requireClient().sendStatus(clientMessageId: id)
    }

    /// Cancels callbacks and closes this launch without signing out other applications.
    func close() throws {
        readiness?.cancel()
        messages?.cancel()
        readiness = nil
        messages = nil
        im = nil
        try sdk.closeLaunchTicket(ticket: ticket, appId: appID)
    }

    /// Blocks operations before the application has completed an IM connection.
    private func requireClient() throws -> ImClient {
        guard let im else { throw SessionError.notConnected }
        return im
    }

    private enum SessionError: Error {
        case notConnected
        case synchronizationTimeout
    }
}
