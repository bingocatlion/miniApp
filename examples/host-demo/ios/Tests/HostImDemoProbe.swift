// Drives the demo session with the shared loopback Swift Wire2 contract.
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
private func receipt(_ client: HostImSession, id: String) async throws -> Int64 {
    for _ in 0..<500 {
        if let status = try await client.sendStatus(id: id) {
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
        let client = try await HostImSession.bind(
            sdk: sdk, appID: fixture.app_id, ticket: ticket, hostUserToken: fixture.host_user_token
        )
        try await client.subscribe(messageListener: Messages(), readinessListener: Readiness())
        try await client.connect()
        let authenticatedID = try client.userID()
        precondition(Int64(authenticatedID).map { $0 > 0 } == true)
        Reporter.shared.send("SWIFT_IM_READY")

        var loggedOut = false
        commandLoop: while true {
            let command = try read(Command.self)
            switch command.action {
            case "send":
                guard let conversation = command.conversation, let id = command.id, let text = command.text
                else { throw ProbeError.unexpectedCommand }
                precondition(conversation.split(separator: ":").dropFirst().contains(Substring(authenticatedID)))
                try await client.send(conversation: conversation, id: id, text: text)
                Reporter.shared.send("SWIFT_IM_SENT", String(try await receipt(client, id: id)))
            case "reconnect":
                try await client.connect()
            case "history":
                guard let conversation = command.conversation else { throw ProbeError.unexpectedCommand }
                let history = try await client.history(conversation: conversation, limit: 5)
                let sequences = try JSONEncoder().encode(history.messages.map(\.convSeq))
                Reporter.shared.send("SWIFT_IM_HISTORY", String(decoding: sequences, as: UTF8.self))
            case "logout":
                guard let conversation = command.conversation else { throw ProbeError.unexpectedCommand }
                try await sdk.onHostLogout()
                do {
                    _ = try client.userID()
                    preconditionFailure("signed-out IM handle still has account authority")
                } catch is SdkError { }
                do {
                    _ = try await client.history(conversation: conversation, limit: 5)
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
        if !loggedOut {
            try client.close()
            try await sdk.unbindApp(appId: fixture.app_id, keepData: true)
        }
        try await sdk.shutdown()
    }
}
