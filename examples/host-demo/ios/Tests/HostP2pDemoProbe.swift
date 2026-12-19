#if MP_HOST_P2P
import Foundation
#if canImport(MpSdk)
import MpSdk
#endif

/// Credentials supplied in memory by the PostgreSQL and WSS process fixture.
private struct Fixture: Decodable {
    let app_id: String
    let wire_app_ref: String
    let origin: String
    let auth_issuer: String?
    let host_key: String
    let host_secret: String
    let host_user_token: String
    let signer_seed: [UInt8]
    let noise_key: [UInt8]

    /// Uses the same SDK configuration path as the SwiftUI host.
    func configuration() -> HostDemoConfiguration {
        HostDemoConfiguration(
            appId: app_id, wireAppRef: wire_app_ref, origin: origin, authIssuer: auth_issuer,
            hostKey: host_key, hostSecret: host_secret, hostUserToken: host_user_token, nativeAccount: nil,
            signerSeed: signer_seed, noiseKey: noise_key, deviceId: "ffi-p2p-listener", imUserId: "1"
        )
    }
}

private struct Peer: Codable {
    let app_id: Int64
    let account_id: Int64
    let device_id: Int64
    let endpoint_id: String

    /// Encodes discovery coordinates in the process fixture's field names.
    init(_ value: P2pPeerId) {
        app_id = value.appId
        account_id = value.accountId
        device_id = value.deviceId
        endpoint_id = value.endpointId
    }

    /// Restores the application-scoped peer coordinates for the Swift API.
    func identifier() -> P2pPeerId {
        P2pPeerId(appId: app_id, accountId: account_id, deviceId: device_id, endpointId: endpoint_id)
    }
}

private struct Command: Decodable {
    let action: String
    let peer: Peer?
    let found: Bool?
    let trace_id: String?
    let payload_byte: UInt8?
}

private enum ProbeError: Error {
    case invalidCommand
    case missingReceipt
}

/// Keeps short-lived fixture grants inside the unsigned command-line test process.
private final class ProbeSecureStorage: SecureStorage {
    private let lock = NSLock()
    private var records: [String: [String: Data]] = [:]

    /// Reads a record for the requested SDK namespace and key.
    func get(namespace: String, key: String) -> Data? {
        lock.lock()
        defer { lock.unlock() }
        return records[namespace]?[key]
    }

    /// Updates a record without persisting test credentials to disk.
    func put(namespace: String, key: String, value: Data) {
        lock.lock()
        defer { lock.unlock() }
        records[namespace, default: [:]][key] = value
    }

    /// Removes the requested record when the SDK logs out.
    func delete(namespace: String, key: String) {
        lock.lock()
        defer { lock.unlock() }
        records[namespace]?.removeValue(forKey: key)
    }
}

/// Reads the fixture pipe without emitting configuration or command content.
private func read<T: Decodable>(_ type: T.Type) throws -> T {
    guard let line = readLine() else { throw ProbeError.invalidCommand }
    return try JSONDecoder().decode(type, from: Data(line.utf8))
}

/// Writes a status marker only after verifying the native result.
private func report(_ line: String) {
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}

/// Verifies the sender and direct ciphertext before returning its receipt trace.
@MainActor
private func receive(_ session: HostP2pSession, from peer: Peer, payloadByte: UInt8) async throws -> String {
    for _ in 0..<750 {
        let messages = try await session.receive()
        if let message = messages.first {
            precondition(messages.count == 1 && message.endpointId == peer.endpoint_id)
            precondition(message.encryptedPayload == Data(repeating: payloadByte, count: 1024))
            return message.traceId
        }
        try await Task.sleep(nanoseconds: 20_000_000)
    }
    throw ProbeError.missingReceipt
}

/// Verifies pending replay and requires a separate acknowledgement before the mailbox is empty.
@MainActor
private func syncMailbox(_ session: HostP2pSession, trace: String) async throws {
    let batch = try await session.syncMailbox()
    let replay = try await session.syncMailbox()
    precondition(batch.count == 1 && batch == replay)
    let item = batch[0]
    precondition(item.traceId == trace && item.encryptedPayload == Data(repeating: 0x71, count: 1024))
    let ack = try await session.acknowledgeMailbox()
    precondition(ack.deletedItemIds == [item.itemId] && ack.missingItemIds.isEmpty)
    let empty = try await session.syncMailbox()
    precondition(empty.isEmpty)
}

@main
private struct HostP2pDemoProbe {
    /// Drives the shipped Swift session adapter using the existing two-process P2P fixture.
    @MainActor
    static func main() async throws {
        let fixture = try read(Fixture.self)
        let config = fixture.configuration()
        let files = Foundation.FileManager.default
        let storage = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: storage) }
        let sdk = try await config.makeSDK(storage: storage, secureStorage: ProbeSecureStorage())
        let session = try await HostP2pSession.bind(
            sdk: sdk, selector: config.appId, hostUserToken: fixture.host_user_token
        )
        let address = try await session.listen()
        let renewed = try await session.listen()
        precondition(address == renewed)
        let json = try JSONEncoder().encode(Peer(address))
        report("BOUND_P2P_LISTENER \(String(decoding: json, as: UTF8.self))")

        var watch: P2pPeerSubscription?
        commandLoop: while true {
            let command = try read(Command.self)
            switch command.action {
            case "send":
                guard let peer = command.peer else { throw ProbeError.invalidCommand }
                let peers = try await session.discover()
                precondition(peers.contains { $0.id == peer.identifier() && !$0.sameUser })
                try await session.connect(peer: peer.identifier())
                let encoded = Data(repeating: command.payload_byte ?? 0x6e, count: 1024).base64EncodedString()
                let receipt = try await session.send(payload: HostP2pPayload.decode(encoded))
                precondition(receipt.delivery == .sent)
                report("BOUND_P2P_SENT \(receipt.traceId)")
            case "receive":
                guard let peer = command.peer else { throw ProbeError.invalidCommand }
                let trace = try await receive(session, from: peer, payloadByte: command.payload_byte ?? 0x6e)
                report("BOUND_P2P_RECEIVED \(trace)")
            case "peer_event":
                guard let peer = command.peer, let found = command.found else { throw ProbeError.invalidCommand }
                let subscription = try watch ?? session.peerEvents()
                watch = subscription
                let event = try await subscription.next()
                precondition(event.state == (found ? .found : .lost) && event.peer.id == peer.identifier())
                report("BOUND_P2P_PEER_EVENT \(found)")
            case "send_offline":
                let encoded = Data(repeating: 0x71, count: 1024).base64EncodedString()
                let receipt = try await session.send(payload: HostP2pPayload.decode(encoded))
                precondition(receipt.delivery == .queued)
                report("BOUND_P2P_QUEUED \(receipt.traceId)")
            case "check_mailbox_empty":
                let empty = try await session.syncMailbox()
                precondition(empty.isEmpty)
                report("BOUND_P2P_MAILBOX_EMPTY")
            case "sync_mailbox":
                guard let trace = command.trace_id else { throw ProbeError.invalidCommand }
                try await syncMailbox(session, trace: trace)
                report("BOUND_P2P_MAILBOX_SYNC \(trace)")
            case "unbind":
                break commandLoop
            default:
                throw ProbeError.invalidCommand
            }
        }
        watch?.cancel()
        try session.close()
        try session.close()
        do {
            _ = try await session.listen()
            preconditionFailure("closed host session still admitted a listen")
        } catch HostP2pSession.SessionError.closed {}
        try await sdk.shutdown()
    }
}
#endif
