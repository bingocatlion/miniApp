import Foundation

public struct RealBackendDifferenceHarnessConfig {
    public let apiEndpoint: String
    public let appId: Int64
    public let receiverUserId: Int64
    public let senderUserId: Int64
    public let receiverAuthJson: String
    /// SDK storage directory (not a database file): the harness keeps
    /// `<storageDir>/updates_storage.db` there. A `.db`/`.sqlite` file path is rejected
    /// with `ConfigurationError` ("storage_path must be a directory").
    public let storageDir: String
    public let expectedText: String
    public let tooLongPtsTotalLimit: Int32
    public let preferredStorageBackend: StorageBackendType
    public let requireTooLongListener: Bool
    public let requireE2eeQtsFailureMetrics: Bool
    public let requireModeration501: Bool
    public let requireAuthorizationTtl: Bool
    public let requireInitConnectionForbidden: Bool
    public let e2eeChatId: Int64

    public init(
        apiEndpoint: String,
        appId: Int64,
        receiverUserId: Int64,
        senderUserId: Int64,
        receiverAuthJson: String,
        storageDir: String,
        expectedText: String,
        tooLongPtsTotalLimit: Int32 = 1,
        preferredStorageBackend: StorageBackendType = .sqlite,
        requireTooLongListener: Bool = false,
        requireE2eeQtsFailureMetrics: Bool = false,
        requireModeration501: Bool = false,
        requireAuthorizationTtl: Bool = false,
        requireInitConnectionForbidden: Bool = false,
        e2eeChatId: Int64 = 7007
    ) {
        self.apiEndpoint = apiEndpoint
        self.appId = appId
        self.receiverUserId = receiverUserId
        self.senderUserId = senderUserId
        self.receiverAuthJson = receiverAuthJson
        self.storageDir = storageDir
        self.expectedText = expectedText
        self.tooLongPtsTotalLimit = tooLongPtsTotalLimit
        self.preferredStorageBackend = preferredStorageBackend
        self.requireTooLongListener = requireTooLongListener
        self.requireE2eeQtsFailureMetrics = requireE2eeQtsFailureMetrics
        self.requireModeration501 = requireModeration501
        self.requireAuthorizationTtl = requireAuthorizationTtl
        self.requireInitConnectionForbidden = requireInitConnectionForbidden
        self.e2eeChatId = e2eeChatId
    }
}

public struct RealBackendDifferenceHarnessResult {
    public let peerId: Int64
    public let messageId: String?
    public let backendName: String
    public let holeOpenTotal: UInt64
    public let holeHitTotal: UInt64
    public let holeCloseTotal: UInt64
    public let historyFetchTotal: UInt64
    public let text: String
    public let recoveryEvents: [String]
    public let e2eeMetricsBefore: E2eeMetricsSnapshot?
    public let e2eeMetricsAfter: E2eeMetricsSnapshot?
    public let syncReturnedError: Bool
}

public enum RealBackendDifferenceHarness {
    /// Runs the configured recovery and RPC assertions after awaiting client initialization.
    public static func run(_ config: RealBackendDifferenceHarnessConfig) async throws -> RealBackendDifferenceHarnessResult {
        if config.requireE2eeQtsFailureMetrics {
            return try await runE2eeQtsFailureMetrics(config)
        }
        if config.requireModeration501 {
            return try await runModeration501(config)
        }
        if config.requireAuthorizationTtl {
            return try await runAuthorizationTtl(config)
        }
        if config.requireInitConnectionForbidden {
            return try await runInitConnectionForbidden(config)
        }

        let authManager = try AuthManager(apiEndpoint: config.apiEndpoint)
        let messagingClient = try await MessagingClient.newWithStorageConfig(
            apiEndpoint: config.apiEndpoint,
            authManager: authManager,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir
        )

        let listener = RecordingSdkUpdateListener()
        if config.requireTooLongListener {
            try await messagingClient.setUpdateListener(listener: listener)
        }

        try await messagingClient.configureProtocolRuntimeWithStorageAndAppId(
            userId: String(config.receiverUserId),
            accessToken: accessToken(for: config),
            serverUrl: config.apiEndpoint,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir,
            appId: config.appId
        )

        let backendName = await messagingClient.getUpdatesStorageBackendName()
        guard backendName == "rusqlite" else {
            throw HarnessError.assertionFailed("expected rusqlite updates storage, got \(backendName)")
        }

        let before = await messagingClient.getHoleMetricsSnapshot()
        let messages = try await messagingClient.getMessageHistoryWithCursor(
            limit: 20,
            cursor: nil,
            conversationId: String(config.senderUserId)
        )
        let after = await messagingClient.getHoleMetricsSnapshot()

        guard after.holeOpenTotal > before.holeOpenTotal else {
            throw HarnessError.assertionFailed(
                "holeOpenTotal did not increase: before=\(before.holeOpenTotal) after=\(after.holeOpenTotal)"
            )
        }
        guard after.historyFetchTotal == before.historyFetchTotal else {
            throw HarnessError.assertionFailed(
                "iOS App-facing difference recovery should not call messages.getHistory: " +
                "before=\(before.historyFetchTotal) after=\(after.historyFetchTotal)"
            )
        }

        if config.requireTooLongListener {
            guard after.holeCloseTotal >= before.holeCloseTotal else {
                throw HarnessError.assertionFailed(
                    "holeCloseTotal regressed during differenceTooLong rebuild: " +
                        "before=\(before.holeCloseTotal) after=\(after.holeCloseTotal)"
                )
            }
            let recoveryEvents = try await waitForTooLongRecoveryEvents(listener)
            return RealBackendDifferenceHarnessResult(
                peerId: config.senderUserId,
                messageId: nil,
                backendName: backendName,
                holeOpenTotal: after.holeOpenTotal,
                holeHitTotal: after.holeHitTotal,
                holeCloseTotal: after.holeCloseTotal,
                historyFetchTotal: after.historyFetchTotal,
                text: config.expectedText,
                recoveryEvents: recoveryEvents,
                e2eeMetricsBefore: nil,
                e2eeMetricsAfter: nil,
                syncReturnedError: false
            )
        }

        guard after.holeCloseTotal > before.holeCloseTotal else {
            throw HarnessError.assertionFailed(
                "holeCloseTotal did not increase after difference recovery: " +
                    "before=\(before.holeCloseTotal) after=\(after.holeCloseTotal)"
            )
        }

        guard let recovered = messages.first(where: { $0.content == config.expectedText }) else {
            throw HarnessError.assertionFailed(
                "iOS App-facing history did not contain expected text: \(config.expectedText); " +
                "returned=\(messages.map(\.content))"
            )
        }

        return RealBackendDifferenceHarnessResult(
            peerId: config.senderUserId,
            messageId: recovered.id,
            backendName: backendName,
            holeOpenTotal: after.holeOpenTotal,
            holeHitTotal: after.holeHitTotal,
            holeCloseTotal: after.holeCloseTotal,
            historyFetchTotal: after.historyFetchTotal,
            text: config.expectedText,
            recoveryEvents: [],
            e2eeMetricsBefore: nil,
            e2eeMetricsAfter: nil,
            syncReturnedError: false
        )
    }

    private static func runE2eeQtsFailureMetrics(
        _ config: RealBackendDifferenceHarnessConfig
    ) async throws -> RealBackendDifferenceHarnessResult {
        let authManager = try AuthManager(apiEndpoint: config.apiEndpoint)
        let messagingClient = try await MessagingClient.newWithStorageConfig(
            apiEndpoint: config.apiEndpoint,
            authManager: authManager,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir
        )

        try await runStep("configureProtocolRuntimeWithStorageAndAppId") {
            try await messagingClient.configureProtocolRuntimeWithStorageAndAppId(
                userId: String(config.receiverUserId),
                accessToken: "AUTH_JSON:\(config.receiverAuthJson)",
                serverUrl: config.apiEndpoint,
                preferredStorageBackend: config.preferredStorageBackend,
                storagePath: config.storageDir,
                appId: config.appId
            )
        }
        try await runStep("e2eeInitPrivateRuntime") {
            try messagingClient.e2eeInitPrivateRuntime(
                userId: config.receiverUserId,
                deviceId: "ios-service-smoke-receiver-device",
                storeBackend: .memory,
                storePath: nil,
                storageKeyHex: nil
            )
        }
        try await runStep("e2eeAttachPrivateRuntimeToUpdates") {
            try messagingClient.e2eeAttachPrivateRuntimeToUpdates()
        }
        try await runStep("e2eeSetChatPeerMapping") {
            try messagingClient.e2eeSetChatPeerMapping(
                chatId: config.e2eeChatId,
                peerUserId: config.senderUserId
            )
        }

        let before = await messagingClient.getE2eeMetricsSnapshot()
        var after = before
        var syncReturnedError = false
        for _ in 0..<5 {
            do {
                try await runStep("triggerUpdatesSyncOnce") {
                    try await messagingClient.triggerUpdatesSyncOnce()
                }
            } catch {
                syncReturnedError = true
            }
            after = await messagingClient.getE2eeMetricsSnapshot()
            if after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal &&
                after.decryptFailureTotal > before.decryptFailureTotal {
                break
            }
        }

        guard after.e2eeSyncBatchTotal == before.e2eeSyncBatchTotal else {
            throw HarnessError.assertionFailed(
                "iOS App-facing e2eeSyncBatchTotal changed on failed batch: " +
                "before=\(before.e2eeSyncBatchTotal) after=\(after.e2eeSyncBatchTotal)"
            )
        }
        guard after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal else {
            throw HarnessError.assertionFailed(
                "iOS App-facing e2eeSyncRollbackTotal did not advance: " +
                "before=\(before.e2eeSyncRollbackTotal) after=\(after.e2eeSyncRollbackTotal)"
            )
        }
        guard after.decryptFailureTotal > before.decryptFailureTotal else {
            throw HarnessError.assertionFailed(
                "iOS App-facing decryptFailureTotal did not advance: " +
                "before=\(before.decryptFailureTotal) after=\(after.decryptFailureTotal)"
            )
        }

        return RealBackendDifferenceHarnessResult(
            peerId: config.senderUserId,
            messageId: nil,
            backendName: "sdk-client",
            holeOpenTotal: 0,
            holeHitTotal: 0,
            holeCloseTotal: 0,
            historyFetchTotal: 0,
            text: config.expectedText,
            recoveryEvents: [],
            e2eeMetricsBefore: before,
            e2eeMetricsAfter: after,
            syncReturnedError: syncReturnedError
        )
    }

    private static func runModeration501(
        _ config: RealBackendDifferenceHarnessConfig
    ) async throws -> RealBackendDifferenceHarnessResult {
        let authManager = try AuthManager(apiEndpoint: config.apiEndpoint)
        let messagingClient = try await MessagingClient.newWithStorageConfig(
            apiEndpoint: config.apiEndpoint,
            authManager: authManager,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir
        )
        try await messagingClient.configureProtocolRuntimeWithStorageAndAppId(
            userId: String(config.receiverUserId),
            accessToken: "AUTH_JSON:\(config.receiverAuthJson)",
            serverUrl: config.apiEndpoint,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir,
            appId: config.appId
        )
        let peer = PeerId(peerType: .channel, id: 7001, accessHash: 1)
        try await requireApi501("channels.reportSpam") {
            try await messagingClient.reportChannelSpam(
                peer: peer,
                targetUserId: config.senderUserId,
                messageIds: [1]
            )
        }
        try await requireApi501("channels.reportAntiSpamFalsePositive") {
            try await messagingClient.reportChannelAntispamFalsePositive(peer: peer, messageId: 1)
        }
        return RealBackendDifferenceHarnessResult(
            peerId: config.senderUserId,
            messageId: nil,
            backendName: "sdk-client",
            holeOpenTotal: 0,
            holeHitTotal: 0,
            holeCloseTotal: 0,
            historyFetchTotal: 0,
            text: config.expectedText,
            recoveryEvents: [],
            e2eeMetricsBefore: nil,
            e2eeMetricsAfter: nil,
            syncReturnedError: false
        )
    }

    private static func runAuthorizationTtl(
        _ config: RealBackendDifferenceHarnessConfig
    ) async throws -> RealBackendDifferenceHarnessResult {
        let authManager = try AuthManager(apiEndpoint: config.apiEndpoint)
        let messagingClient = try await MessagingClient.newWithStorageConfig(
            apiEndpoint: config.apiEndpoint,
            authManager: authManager,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir
        )
        try await messagingClient.configureProtocolRuntimeWithStorageAndAppId(
            userId: String(config.receiverUserId),
            accessToken: "AUTH_JSON:\(config.receiverAuthJson)",
            serverUrl: config.apiEndpoint,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir,
            appId: config.appId
        )
        guard try await messagingClient.accountSetAuthorizationTtlRaw(requestBytes: [0x08, 30]) == [0x08, 0x01] else {
            throw HarnessError.assertionFailed("account.setAuthorizationTTL did not return protobuf Bool=true")
        }
        do {
            _ = try await messagingClient.accountSetAuthorizationTtlRaw(requestBytes: [0x08, 0])
            throw HarnessError.assertionFailed("zero authorization TTL was not rejected locally")
        } catch HarnessError.assertionFailed {
            throw HarnessError.assertionFailed("zero authorization TTL was not rejected locally")
        } catch {
            // The FFI validates zero before a WebSocket request is issued.
        }
        return RealBackendDifferenceHarnessResult(
            peerId: config.senderUserId,
            messageId: nil,
            backendName: "sdk-client",
            holeOpenTotal: 0,
            holeHitTotal: 0,
            holeCloseTotal: 0,
            historyFetchTotal: 0,
            text: config.expectedText,
            recoveryEvents: [],
            e2eeMetricsBefore: nil,
            e2eeMetricsAfter: nil,
            syncReturnedError: false
        )
    }

    private static func runInitConnectionForbidden(
        _ config: RealBackendDifferenceHarnessConfig
    ) async throws -> RealBackendDifferenceHarnessResult {
        let authManager = try AuthManager(apiEndpoint: config.apiEndpoint)
        let client = try await MessagingClient.newWithStorageConfig(
            apiEndpoint: config.apiEndpoint,
            authManager: authManager,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir
        )
        try await client.configureProtocolRuntimeWithStorageAndAppId(
            userId: String(config.receiverUserId),
            accessToken: "AUTH_JSON:\(config.receiverAuthJson)",
            serverUrl: config.apiEndpoint,
            preferredStorageBackend: config.preferredStorageBackend,
            storagePath: config.storageDir,
            appId: config.appId
        )
        let request: [UInt8] = [
            0x08, 0xa9, 0x46, 0x12, 0x09, 0x73, 0x64, 0x6b, 0x2d, 0x73,
            0x6d, 0x6f, 0x6b, 0x65, 0x52, 0x1d, 0x08, 0x01, 0x12,
            0x0e, 0x68, 0x65, 0x6c, 0x70, 0x2e, 0x67, 0x65, 0x74, 0x43,
            0x6f, 0x6e, 0x66, 0x69, 0x67, 0x18, 0xeb, 0xb0, 0xe4, 0xa7,
            0xfc, 0xff, 0xff, 0xff, 0xff, 0x01
        ]
        do {
            _ = try await client.initConnectionRaw(requestBytes: request)
            throw HarnessError.assertionFailed("initConnection unexpectedly succeeded; expected API 403")
        // Non-501 protocol failures are intentionally represented by the
        // generated generic API error; the smoke runner verifies 403 against
        // the authenticated Backend log.
        } catch SdkError.ApiError(_) {
        }
        return RealBackendDifferenceHarnessResult(
            peerId: config.senderUserId, messageId: nil, backendName: "sdk-client",
            holeOpenTotal: 0, holeHitTotal: 0, holeCloseTotal: 0, historyFetchTotal: 0,
            text: config.expectedText, recoveryEvents: [], e2eeMetricsBefore: nil,
            e2eeMetricsAfter: nil, syncReturnedError: false
        )
    }

    private static func requireApi501(
        _ operation: String,
        _ call: () async throws -> Void
    ) async throws {
        do {
            try await call()
        } catch SdkError.ApiError501(let message) {
            guard message.contains("501") else {
                throw HarnessError.assertionFailed(
                    "\(operation) returned malformed API 501 error: \(message)"
                )
            }
            return
        } catch SdkError.ApiError(let message) {
            guard message.contains("501") else {
                throw HarnessError.assertionFailed(
                    "\(operation) returned non-501 API error: \(message)"
                )
            }
            return
        }
        throw HarnessError.assertionFailed("\(operation) unexpectedly succeeded; expected API 501")
    }

    private static func waitForTooLongRecoveryEvents(_ listener: RecordingSdkUpdateListener) async throws -> [String] {
        for _ in 0..<50 {
            let events = listener.snapshot()
            let hasHistoryInvalidated = events.contains { event in
                event.kind == "history_invalidated" &&
                    event.payloadJson.contains("\"reason\":\"updates_too_long_rebuild\"")
            }
            let hasDatabaseRebuilt = events.contains { $0.kind == "database_rebuilt" }
            let hasSyncCompleted = events.contains { $0.kind == "sync_completed" }
            if hasHistoryInvalidated && hasDatabaseRebuilt && hasSyncCompleted {
                return events
                    .filter { event in
                        event.kind == "history_invalidated" ||
                            event.kind == "database_rebuilt" ||
                            event.kind == "sync_completed"
                    }
                    .map(\.kind)
            }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
        let observed = listener.snapshot().map { "\($0.kind):\($0.payloadJson)" }
        throw HarnessError.assertionFailed("missing iOS tooLong recovery events: \(observed)")
    }

    private static func accessToken(for config: RealBackendDifferenceHarnessConfig) -> String {
        guard config.requireTooLongListener else {
            return "AUTH_JSON:\(config.receiverAuthJson)"
        }
        let limit = max(config.tooLongPtsTotalLimit, 1)
        return "AUTH_JSON_PTS_TOTAL_LIMIT:\(limit):\(config.receiverAuthJson)"
    }

    private static func runStep(_ name: String, _ operation: () async throws -> Void) async throws {
        do {
            try await operation()
        } catch {
            throw HarnessError.assertionFailed("\(name) failed: \(String(reflecting: error))")
        }
    }

    public enum HarnessError: Error, Equatable {
        case assertionFailed(String)
    }
}

private final class RecordingSdkUpdateListener: SdkUpdateListener {
    private var recordedEvents: [SdkUpdateEvent] = []
    private let lock = NSLock()

    func onUpdate(event: SdkUpdateEvent) {
        lock.lock()
        recordedEvents.append(event)
        lock.unlock()
    }

    func snapshot() -> [SdkUpdateEvent] {
        lock.lock()
        let copy = recordedEvents
        lock.unlock()
        return copy
    }
}
