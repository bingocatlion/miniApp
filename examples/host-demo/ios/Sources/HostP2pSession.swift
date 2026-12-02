#if MP_HOST_P2P
import Foundation
#if canImport(MpSdk)
import MpSdk
#endif

/// Owns one app's typed P2P handles and its explicit mailbox batch.
@MainActor
final class HostP2pSession {
    let appID: String
    private let sdk: MpSdk
    private let ticket: String
    private let client: P2pClient
    private var connection: P2pConnection?
    private var mailbox: P2pMailboxBatch?
    private var closed = false

    /// Admits a signed launch and obtains its application-scoped P2P client.
    static func bind(sdk: MpSdk, selector: String, hostUserToken: String) async throws -> HostP2pSession {
        let plan = try await sdk.prepareLaunch(appId: selector)
        guard plan.allowed, let appID = plan.appId, let ticket = plan.ticket else {
            throw SessionError.launchDenied
        }
        do {
            try sdk.verifyLaunchTicket(ticket: ticket, appId: appID)
            let app = try await sdk.bindApp(appId: appID, options: BindOptions(
                launchTicket: ticket, hostUserToken: hostUserToken
            ))
            return HostP2pSession(sdk: sdk, appID: appID, ticket: ticket, client: try app.p2p())
        } catch {
            try? sdk.closeLaunchTicket(ticket: ticket, appId: appID)
            throw error
        }
    }

    /// Stores the exact granted app, ticket and typed native client for this presentation.
    private init(sdk: MpSdk, appID: String, ticket: String, client: P2pClient) {
        self.sdk = sdk
        self.appID = appID
        self.ticket = ticket
        self.client = client
    }

    /// Starts or renews registration for the device's authenticated listener.
    func listen() async throws -> P2pPeerId {
        try ensureOpen()
        return try await client.listen()
    }

    /// Reads the online application-scoped peer directory.
    func discover() async throws -> [P2pPeer] {
        try ensureOpen()
        return try await client.discover()
    }

    /// Opens a discovery stream for headless or interactive observers.
    func peerEvents() throws -> P2pPeerSubscription {
        try ensureOpen()
        return try client.onPeer()
    }

    /// Replaces the retained connection only after the selected peer is authenticated.
    func connect(peer: P2pPeerId) async throws {
        try ensureOpen()
        connection = try await client.connect(peer: peer)
    }

    /// Sends exactly the supplied bytes on the last authenticated connection or its mailbox fallback.
    func send(payload: Data) async throws -> P2pSendReceipt {
        try ensureOpen()
        guard let connection else { throw SessionError.notConnected }
        guard HostP2pPayload.validSize(payload) else { throw HostP2pPayloadError.invalidBase64 }
        return try await connection.send(encryptedPayload: payload)
    }

    /// Drains direct deliveries from the authenticated listener.
    func receive() async throws -> [P2pReceivedMessage] {
        try ensureOpen()
        return try await client.receive()
    }

    /// Stores the current mailbox batch without deleting anything from the server.
    func syncMailbox() async throws -> [P2pMailboxItem] {
        try ensureOpen()
        let batch = try await client.mailboxSync(limit: 10)
        let items = batch.items()
        mailbox = items.isEmpty ? nil : batch
        return items
    }

    /// Acknowledges the batch selected by the preceding pull and clears it on success.
    func acknowledgeMailbox() async throws -> P2pMailboxAcknowledgement {
        try ensureOpen()
        guard let mailbox else { throw SessionError.noMailboxBatch }
        let acknowledgement = try await mailbox.acknowledge()
        self.mailbox = nil
        return acknowledgement
    }

    /// Closes only this ticket and leaves unrelated applications on the SDK untouched.
    func close() throws {
        guard !closed else { return }
        try sdk.closeLaunchTicket(ticket: ticket, appId: appID)
        mailbox = nil
        connection = nil
        closed = true
    }

    /// Prevents using cached handles after the app's presentation closed.
    private func ensureOpen() throws {
        if closed { throw SessionError.closed }
    }

    enum SessionError: Error {
        case launchDenied
        case notConnected
        case noMailboxBatch
        case closed
    }
}
#endif
