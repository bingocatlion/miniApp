// Compile alongside the generated Swift SDK to exercise actual UniFFI callbacks and async calls.
import CryptoKit
import Foundation

private struct Fixture: Decodable {
    let app_id: String
    let wire_app_ref: String
    let origin: String
    let host_key: String
    let host_secret: String
    let host_user_token: String
    let signer_seed: [UInt8]
    let noise_key: [UInt8]
    let bridge_request_id: String
}

private struct Command: Decodable {
    let action: String
    let conversation: String?
    let id: String?
    let text: String?
}

private enum ProbeError: Error {
    case unexpectedCommand
    case launchDenied
    case sendRejected
    case missingReceipt
    case staleHistoryAccepted
    case invalidStoreValue
    case staleStoreAccepted
    case invalidDeveloperGrant
    case localScopeCheckBypassed
    case staleAuthAccepted
}

private final class Signer: PlatformDeviceSigner {
    let identity: Curve25519.Signing.PrivateKey

    /// Uses the synthetic device enrolled by the isolated gateway fixture.
    init(identity: Curve25519.Signing.PrivateKey) {
        self.identity = identity
    }

    /// Signs the exact bytes provided by the SDK's platform port.
    func signDevice(input: Data) throws -> Data {
        try identity.signature(for: input)
    }
}

/// Serializes stdout frames from the command loop and the independent callback workers.
private final class Reporter: @unchecked Sendable {
    static let shared = Reporter()
    private let lock = NSLock()

    /// Writes only protocol receipts, keeping credentials in the input pipe.
    func send(_ marker: String, _ payload: String = "") {
        lock.lock()
        defer { lock.unlock() }
        FileHandle.standardOutput.write(Data("\(marker) \(payload)\n".utf8))
    }
}

private final class Messages: ImMessageListener {
    private struct Received: Encodable {
        let conversation: String
        let seq: Int64
        let text: String?
    }

    /// Reports only messages received from the fixture's other account.
    func onMessage(message: ImMessageEvent) {
        guard !message.outgoing else { return }
        let received = Received(
            conversation: message.conversation, seq: message.convSeq, text: message.text
        )
        guard let json = try? JSONEncoder().encode(received) else {
            preconditionFailure("could not encode Swift message receipt")
        }
        Reporter.shared.send("SWIFT_IM_MESSAGE", String(decoding: json, as: UTF8.self))
    }

    /// Fails the fixture if its five-message catch-up does not fit in the callback buffer.
    func onHistoryRequired(skipped: UInt64) {
        preconditionFailure("Swift IM probe skipped \(skipped) messages")
    }
}

private final class Readiness: EventListener {
    private struct Frame: Decodable {
        struct Payload: Decodable {
            struct Vector: Decodable {
                let connection: String
                let im: String
            }
            let vector: Vector?
        }
        let payload: Payload?
    }

    /// Acknowledges the real offline transition before the peer sends its test messages.
    func onEvent(eventJson: String) {
        let frame = try? JSONDecoder().decode(Frame.self, from: Data(eventJson.utf8))
        guard let vector = frame?.payload?.vector,
              vector.connection == "offline", vector.im == "recovering"
        else { return }
        Reporter.shared.send("SWIFT_IM_OFFLINE")
    }
}

/// Parses one stdin frame without echoing its contents to logs.
private func read<T: Decodable>(_ type: T.Type) throws -> T {
    guard let line = readLine() else { throw ProbeError.unexpectedCommand }
    return try JSONDecoder().decode(type, from: Data(line.utf8))
}

/// Waits for the native persisted Wire2 receipt.
private func receipt(_ client: ImClient, id: String) async throws -> Int64 {
    for _ in 0..<500 {
        if let status = try await client.sendStatus(clientMessageId: id) {
            switch status.state {
            case .sent:
                guard let sequence = status.convSeq else { throw ProbeError.missingReceipt }
                return sequence
            case .rejected:
                throw ProbeError.sendRejected
            case .queued:
                break
            }
        }
        try await Task.sleep(nanoseconds: 20_000_000)
    }
    throw ProbeError.missingReceipt
}

/// Exercises binary values, expiry, scoped pagination and deletion through the generated bindings.
private func verifyStore(_ store: StoreClient) async throws {
    let key = "native-probe"
    let value = Data([0x00, 0x7f, 0xff])
    guard try await store.get(key: key) == nil else { throw ProbeError.invalidStoreValue }
    try await store.set(key: key, value: value, ttlSecs: nil)
    guard try await store.get(key: key) == value else { throw ProbeError.invalidStoreValue }
    try await store.set(key: "expired", value: value, ttlSecs: 0)
    guard try await store.get(key: "expired") == nil else { throw ProbeError.invalidStoreValue }
    try await store.delete(key: key)
    guard try await store.get(key: key) == nil else { throw ProbeError.invalidStoreValue }
    try await store.set(key: "draft_1", value: value, ttlSecs: nil)
    try await store.set(key: "draft_2", value: value, ttlSecs: nil)
    let first = try await store.query(prefix: "draft_", limit: 1, cursor: nil)
    guard first.items.map(\.key) == ["draft_1"], first.items.first?.value == value,
          let cursor = first.nextCursor else { throw ProbeError.invalidStoreValue }
    let second = try await store.query(prefix: "draft_", limit: 1, cursor: cursor)
    guard second.items.map(\.key) == ["draft_2"], second.nextCursor == nil,
          try await store.clear() == 3 else { throw ProbeError.invalidStoreValue }
    let cleared = try await store.query(prefix: "draft_", limit: 0, cursor: nil)
    guard cleared.items.isEmpty else { throw ProbeError.invalidStoreValue }
}

/// Checks developer grants and reports only the public PKCE challenges for the database contract.
private func verifyDeveloperAuth(_ auth: AuthClient) async throws {
    do {
        _ = try await auth.authorize(scopes: ["profile"], prompt: .none)
        throw ProbeError.localScopeCheckBypassed
    } catch NativeAccountError.Platform(code: 3412) {}

    let profile = try await auth.getUserInfo(withScopes: [])
    guard profile.openid().hasPrefix("o_"), profile.nickname() == nil,
          profile.email() == nil, profile.phoneNumber() == nil else {
        throw ProbeError.invalidDeveloperGrant
    }
    let receipts = try await auth.getAuthorizations()
    guard receipts.count == 1, UUID(uuidString: receipts[0].id) != nil,
          receipts[0].scopes == ["im.session"], !receipts[0].grantedAt.isEmpty else {
        throw ProbeError.invalidDeveloperGrant
    }
    let login = try await auth.login()
    let authorization = try await auth.authorize(scopes: ["im.session"], prompt: .consent)
    guard login.grantedScopes() == ["openid"], authorization.grantedScopes() == ["im.session"],
          login.expiresIn() == 60, authorization.expiresIn() == 60,
          !login.code().isEmpty, !authorization.code().isEmpty,
          login.code() != authorization.code() else { throw ProbeError.invalidDeveloperGrant }
    let challenges = [login, authorization].map {
        Data(SHA256.hash(data: Data($0.codeVerifier().utf8))).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }
    guard challenges[0] != challenges[1] else { throw ProbeError.invalidDeveloperGrant }
    let payload = try JSONEncoder().encode(challenges)
    Reporter.shared.send("SWIFT_IM_DEVELOPER_AUTH", String(decoding: payload, as: UTF8.self))
}

@main
private struct ImPlatformProbe {
    /// Drives one generated Swift host for a seeded, isolated application account.
    static func main() async throws {
        let fixture = try read(Fixture.self)
        let identity = try Curve25519.Signing.PrivateKey(rawRepresentation: Data(fixture.signer_seed))
        let files = Foundation.FileManager.default
        let storage = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: storage) }
        let config = MpConfig(
            hostKey: fixture.host_key,
            hostSecret: fixture.host_secret,
            baseUrl: fixture.origin,
            authIssuer: nil,
            storageRoot: storage.path,
            deviceId: "ffi-swift-im-probe",
            platform: "ios",
            devicePublicKey: identity.publicKey.rawRepresentation,
            virtualFilePrefix: nil,
            im: MpWire2Config(appRef: fixture.wire_app_ref, noisePrivateKey: Data(fixture.noise_key))
        )
        let sdk = try await MpSdkBuilder(config: config, signer: Signer(identity: identity)).build()
        let plan = try await sdk.prepareLaunch(appId: fixture.app_id)
        guard plan.allowed, let ticket = plan.ticket else { throw ProbeError.launchDenied }
        try sdk.verifyLaunchTicket(ticket: ticket, appId: fixture.app_id)
        let app = try await sdk.bindApp(
            appId: fixture.app_id,
            options: BindOptions(launchTicket: ticket, hostUserToken: fixture.host_user_token)
        )
        let auth = try app.auth()
        try await verifyDeveloperAuth(auth)
        let store = try app.store()
        try await verifyStore(store)
        Reporter.shared.send("SWIFT_IM_STORE")
        let subscription = try app.subscribeImMessages(listener: Messages())
        let watch = try JSONSerialization.data(withJSONObject: [
            "__mp": ["v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": fixture.bridge_request_id],
        ])
        _ = try await sdk.bridgeInvoke(
            module: "MPUpdate", event: "MPUpdate.watch", dataJson: String(decoding: watch, as: UTF8.self),
            platformAppId: fixture.app_id
        )
        let readiness = try sdk.bridgeSubscribe(
            module: "MPUpdate", ticket: ticket, listener: Readiness(), platformAppId: fixture.app_id
        )
        var client = try await app.im()
        Reporter.shared.send("SWIFT_IM_READY")

        let latest = ImHistoryQuery(beforeConvSeq: nil, afterConvSeq: nil, aroundConvSeq: nil, limit: 5)
        var loggedOut = false
        commandLoop: while true {
            let command = try read(Command.self)
            switch command.action {
            case "send":
                guard let conversation = command.conversation, let id = command.id, let text = command.text
                else { throw ProbeError.unexpectedCommand }
                try await client.send(conversation: conversation, clientMessageId: id, text: text)
                Reporter.shared.send("SWIFT_IM_SENT", String(try await receipt(client, id: id)))
            case "reconnect":
                client = try await app.im()
            case "history":
                guard let conversation = command.conversation else { throw ProbeError.unexpectedCommand }
                let history = try await client.history(conversation: conversation, query: latest)
                let sequences = try JSONEncoder().encode(history.messages.map(\.convSeq))
                Reporter.shared.send("SWIFT_IM_HISTORY", String(decoding: sequences, as: UTF8.self))
            case "revoke":
                let receipts = try await auth.getAuthorizations()
                guard receipts.count == 1 else { throw ProbeError.invalidDeveloperGrant }
                try await auth.revokeAuthorization(id: receipts[0].id)
                Reporter.shared.send("SWIFT_IM_AUTHORIZATION_REVOKED")
            case "logout":
                guard let conversation = command.conversation else { throw ProbeError.unexpectedCommand }
                try await sdk.onHostLogout()
                do {
                    _ = try await auth.login()
                    throw ProbeError.staleAuthAccepted
                } catch NativeAccountError.Platform(code: 9010) {
                    Reporter.shared.send("SWIFT_IM_DEVELOPER_AUTH_CLOSED")
                }
                do {
                    _ = try await store.get(key: "native-probe")
                    throw ProbeError.staleStoreAccepted
                } catch SdkError.ApiError(_) {
                    Reporter.shared.send("SWIFT_IM_STORE_CLOSED")
                }
                do {
                    _ = try await client.history(conversation: conversation, query: latest)
                    throw ProbeError.staleHistoryAccepted
                } catch SdkError.ApiError(_) {
                    loggedOut = true
                }
                Reporter.shared.send("SWIFT_IM_LOGOUT")
            case "unbind":
                break commandLoop
            default:
                throw ProbeError.unexpectedCommand
            }
        }
        readiness.cancel()
        subscription.cancel()
        if !loggedOut {
            try await sdk.unbindApp(appId: fixture.app_id, keepData: true)
        }
        try await sdk.shutdown()
    }
}
