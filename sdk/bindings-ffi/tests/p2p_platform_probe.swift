// Process fixture used by the PostgreSQL/WSS P2P contract.
// Compile it alongside the generated Swift bindings and link the native SDK.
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

private struct Peer: Codable {
    let app_id: Int64
    let account_id: Int64
    let device_id: Int64
    let endpoint_id: String

    /// Captures the peer coordinates for the test runner.
    init(_ value: P2pPeerId) {
        app_id = value.appId
        account_id = value.accountId
        device_id = value.deviceId
        endpoint_id = value.endpointId
    }

    /// Restores the application's typed peer identifier.
    func identifier() -> P2pPeerId {
        P2pPeerId(appId: app_id, accountId: account_id, deviceId: device_id, endpointId: endpoint_id)
    }
}

private struct Command: Decodable {
    let action: String
    let peer: Peer?
    let found: Bool?
    let trace_id: String?
}

private final class Signer: PlatformDeviceSigner {
    let identity: Curve25519.Signing.PrivateKey

    /// Retains the fixture key for SDK callbacks.
    init(identity: Curve25519.Signing.PrivateKey) {
        self.identity = identity
    }

    /// Signs the exact proof with the fixture's enrolled device key.
    func signDevice(input: Data) throws -> Data {
        try identity.signature(for: input)
    }
}

private enum ProbeError: Error {
    case unexpectedInput
    case missingReceipt
}

/// Reads a JSON command over the isolated fixture pipe.
private func read<T: Decodable>(_ type: T.Type) throws -> T {
    guard let line = readLine() else {
        throw ProbeError.unexpectedInput
    }
    return try JSONDecoder().decode(type, from: Data(line.utf8))
}

/// Writes an immediate receipt to the runner's pipe.
private func report(_ line: String) {
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}

/// Polls until the authenticated listener receives the transported bytes.
private func receive(_ client: P2pClient, from peer: Peer) async throws -> P2pReceivedMessage {
    for _ in 0..<750 {
        let messages = try await client.receive()
        if let message = messages.first {
            precondition(messages.count == 1)
            precondition(message.endpointId == peer.endpoint_id)
            precondition(message.encryptedPayload == Data(repeating: 0x6e, count: 1024))
            return message
        }
        try await Task.sleep(nanoseconds: 20_000_000)
    }
    throw ProbeError.missingReceipt
}

/// Checks receipt, unconfirmed replay and idempotent acknowledgement.
private func syncMailbox(_ client: P2pClient, trace: String) async throws {
    let first = try await client.mailboxSync(limit: 10)
    let repeatBatch = try await client.mailboxSync(limit: 10)
    precondition(first.received() == 1 && repeatBatch.received() == 1)
    let item = first.items()[0]
    precondition(item.traceId == trace)
    precondition(item.encryptedPayload == Data(repeating: 0x71, count: 1024))
    precondition(repeatBatch.items()[0].itemId == item.itemId)
    let ack = try await repeatBatch.acknowledge()
    precondition(ack.deletedItemIds == [item.itemId])
    let replay = try await first.acknowledge()
    precondition(replay.missingItemIds == [item.itemId])
    let empty = try await client.mailboxSync(limit: 10)
    precondition(empty.received() == 0)
}

@main
private struct P2pPlatformProbe {
    /// Drives one native host using the gateway fixture's registered identity.
    static func main() async throws {
        let fixture = try read(Fixture.self)
        let identity = try Curve25519.Signing.PrivateKey(rawRepresentation: Data(fixture.signer_seed))
        let files = Foundation.FileManager.default
        let storage = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: storage) }
        let configuration = MpConfig(
            hostKey: fixture.host_key,
            hostSecret: fixture.host_secret,
            baseUrl: fixture.origin,
            authIssuer: nil,
            storageRoot: storage.path,
            deviceId: "ffi-p2p-listener",
            platform: "ios",
            devicePublicKey: identity.publicKey.rawRepresentation,
            virtualFilePrefix: nil,
            im: MpWire2Config(appRef: fixture.wire_app_ref, noisePrivateKey: Data(fixture.noise_key))
        )
        let sdk = try await MpSdkBuilder(
            config: configuration,
            signer: Signer(identity: identity)
        ).build()
        let plan = try await sdk.prepareLaunch(appId: fixture.app_id)
        guard let ticket = plan.ticket else { throw ProbeError.missingReceipt }
        try sdk.verifyLaunchTicket(ticket: ticket, appId: fixture.app_id)
        let app = try await sdk.bindApp(
            appId: fixture.app_id,
            options: BindOptions(launchTicket: ticket, hostUserToken: fixture.host_user_token)
        )
        let client = try app.p2p()
        async let first = client.listen()
        async let second = client.listen()
        let (firstPeer, secondPeer) = try await (first, second)
        precondition(firstPeer.endpointId == secondPeer.endpointId)
        let address = try JSONEncoder().encode(Peer(firstPeer))
        report("BOUND_P2P_LISTENER \(String(decoding: address, as: UTF8.self))")

        var watch: P2pPeerSubscription?
        var connection: P2pConnection?
        commandLoop: while true {
            let command = try read(Command.self)
            switch command.action {
            case "send":
                guard let peer = command.peer else { throw ProbeError.unexpectedInput }
                let peers = try await client.discover()
                precondition(peers.contains { $0.id.endpointId == peer.endpoint_id && !$0.sameUser })
                let link = try await client.connect(peer: peer.identifier())
                let ack = try await link.send(encryptedPayload: Data(repeating: 0x6e, count: 1024))
                precondition(ack.delivery == P2pDelivery.sent)
                connection = link
                report("BOUND_P2P_SENT \(ack.traceId)")
            case "receive":
                guard let peer = command.peer else { throw ProbeError.unexpectedInput }
                let message = try await receive(client, from: peer)
                report("BOUND_P2P_RECEIVED \(message.traceId)")
            case "peer_event":
                guard let peer = command.peer, let found = command.found else { throw ProbeError.unexpectedInput }
                let subscription = try watch ?? client.onPeer()
                watch = subscription
                let event = try await subscription.next()
                precondition(event.state == (found ? P2pPeerState.found : P2pPeerState.lost))
                precondition(event.peer.id.endpointId == peer.endpoint_id)
                report("BOUND_P2P_PEER_EVENT \(found)")
            case "send_offline":
                guard let link = connection else { throw ProbeError.unexpectedInput }
                let ack = try await link.send(encryptedPayload: Data(repeating: 0x71, count: 1024))
                precondition(ack.delivery == .queued)
                report("BOUND_P2P_QUEUED \(ack.traceId)")
            case "check_mailbox_empty":
                let batch = try await client.mailboxSync(limit: 10)
                precondition(batch.received() == 0)
                report("BOUND_P2P_MAILBOX_EMPTY")
            case "sync_mailbox":
                guard let trace = command.trace_id else { throw ProbeError.unexpectedInput }
                try await syncMailbox(client, trace: trace)
                report("BOUND_P2P_MAILBOX_SYNC \(trace)")
            case "unbind":
                break commandLoop
            default:
                throw ProbeError.unexpectedInput
            }
        }
        watch?.cancel()
        try await sdk.unbindApp(appId: fixture.app_id, keepData: true)
        try await sdk.shutdown()
    }
}
