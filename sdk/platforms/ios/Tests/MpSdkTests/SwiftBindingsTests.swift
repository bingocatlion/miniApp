import XCTest
@testable import MpSdk

final class SwiftBindingsTests: XCTestCase {

    func testSdkMetadataIsAvailable() {
        XCTAssertFalse(sdkVersion().isEmpty)
        XCTAssertFalse(sdkGitSha().isEmpty)
    }

    func testSdkConfigModel() {
        let config = SdkConfig(
            appId: 1,
            invokeLayer: 1,
            apiEndpoint: "https://api.example.com",
            storagePath: nil,
            cacheSizeLimit: 50 * 1024 * 1024,
            chunkSize: 512 * 1024,
            enableAutoRetry: true,
            maxConcurrentUploads: 2,
            maxConcurrentDownloads: 2,
            messagingServerUrl: nil,
            maxMessageHistorySize: 1000,
            reconnectMaxAttempts: 5,
            reconnectDelayMs: 1_000,
            deviceName: "iOS Test",
            systemVersion: "iOS Test",
            appVersion: "0.1.0-test",
            deviceId: nil,
            refreshBeforeExpirySecs: 300,
            connectTimeoutSecs: 30,
            requestTimeoutSecs: 30,
            fileOperationTimeoutSecs: 60,
            authTimeoutSecs: 30,
            messagingTimeoutSecs: 30,
            debugLogging: true,
            enableMetrics: false,
            enableCrashReporting: false,
            preferredStorageBackend: nil,
            fileTransportMode: .auto,
            fileTransferConnections: FileTransferConnectionConfig(
                maxConnectionsPerDevice: 4,
                idleTimeoutMs: 30_000,
                requestTimeoutMs: 30_000
            ),
            storageEncryptionKeySize: 256,
            enableStorageCompression: false,
            maxRetryAttempts: 3,
            retryDelayMs: 1_000,
            enableNetworkCaching: true,
            networkCacheSizeLimit: 10 * 1024 * 1024,
            verifySslCertificates: true,
            trustedCaCertificates: nil,
            enableCertificatePinning: false,
            legacySecretChatEnabled: false,
            allowPlaceholderRpcTransport: true
        )

        XCTAssertEqual(config.apiEndpoint, "https://api.example.com")
        XCTAssertEqual(config.deviceName, "iOS Test")
        XCTAssertTrue(config.enableAutoRetry)
        XCTAssertEqual(config.fileTransferConnections.maxConnectionsPerDevice, 4)
    }

    func testMessageModel() {
        let message = Message(
            id: "msg_1",
            content: "hello",
            sender: "user_a",
            recipient: "user_b",
            timestamp: 1_710_000_000,
            messageType: "text",
            metadata: ["k": "v"],
            isEncrypted: true,
            replyToId: nil,
            attachments: [],
            expiresAt: nil,
            isRead: false,
            isDelivered: false
        )

        XCTAssertEqual(message.id, "msg_1")
        XCTAssertEqual(message.messageType, "text")
        XCTAssertTrue(message.isEncrypted)
    }

    func testMessagingStorageRuntimeApiSurfaceIsReachable() {
        let constructor: (String, AuthManager, StorageBackendType?, String?) async throws -> MessagingClient =
            MessagingClient.newWithStorageConfig
        let configure: (MessagingClient) -> (String, String, String?, StorageBackendType?, String?) async throws -> Void =
            MessagingClient.configureProtocolRuntimeWithStorage
        let backendName: (MessagingClient) -> () async -> String =
            MessagingClient.getUpdatesStorageBackendName
        let holeMetrics: (MessagingClient) -> () async -> HoleMetricsSnapshot =
            MessagingClient.getHoleMetricsSnapshot
        let e2eeMetrics: (MessagingClient) -> () async -> E2eeMetricsSnapshot =
            MessagingClient.getE2eeMetricsSnapshot
        let zeroMetrics = HoleMetricsSnapshot(
            holeOpenTotal: 0,
            holeHitTotal: 0,
            holeCloseTotal: 0,
            historyFetchTotal: 0
        )
        let zeroE2eeMetrics = E2eeMetricsSnapshot(
            e2eeSyncBatchTotal: 0,
            e2eeSyncRollbackTotal: 0,
            decryptFailureTotal: 0
        )

        XCTAssertNotNil(constructor)
        XCTAssertNotNil(configure)
        XCTAssertNotNil(backendName)
        XCTAssertNotNil(holeMetrics)
        XCTAssertNotNil(e2eeMetrics)
        XCTAssertEqual(zeroMetrics.holeOpenTotal, 0)
        XCTAssertEqual(zeroMetrics.holeHitTotal, 0)
        XCTAssertEqual(zeroMetrics.holeCloseTotal, 0)
        XCTAssertEqual(zeroMetrics.historyFetchTotal, 0)
        XCTAssertEqual(zeroE2eeMetrics.e2eeSyncBatchTotal, 0)
        XCTAssertEqual(zeroE2eeMetrics.e2eeSyncRollbackTotal, 0)
        XCTAssertEqual(zeroE2eeMetrics.decryptFailureTotal, 0)
    }

    func testSdkUpdateListenerRecoveryEventSurfaceIsReachable() {
        let setListener: (SdkClient) -> (SdkUpdateListener?) async throws -> Void =
            SdkClient.setUpdateListener
        let listener = RecordingSdkUpdateListener()
        let historyInvalidated = SdkUpdateEvent(
            kind: "history_invalidated",
            payloadJson: #"{"peer_id":42,"reason":"updates_too_long_rebuild"}"#
        )
        let encryptedSessionGap = SdkUpdateEvent(
            kind: "encrypted_session_gap",
            payloadJson: #"{"chat_id":77,"from_qts":5,"to_qts":8}"#
        )

        listener.onUpdate(event: historyInvalidated)
        listener.onUpdate(event: encryptedSessionGap)

        XCTAssertNotNil(setListener)
        XCTAssertEqual(listener.events.count, 2)
        XCTAssertEqual(listener.events[0].kind, "history_invalidated")
        XCTAssertTrue(listener.events[0].payloadJson.contains("updates_too_long_rebuild"))
        XCTAssertEqual(listener.events[1].kind, "encrypted_session_gap")
        XCTAssertTrue(listener.events[1].payloadJson.contains("from_qts"))
    }

    func testRealBackendDifferenceHarnessApiShapeIsStable() {
        let config = RealBackendDifferenceHarnessConfig(
            apiEndpoint: "ws://127.0.0.1:18082/ws/integrated",
            appId: 9,
            receiverUserId: 42002,
            senderUserId: 42001,
            receiverAuthJson: #"{"token":"receiver"}"#,
            storageDir: "/tmp/ios-sdk-storage",
            expectedText: "ios-app-facing-difference",
            requireE2eeQtsFailureMetrics: true,
            e2eeChatId: 7007
        )
        let run: (RealBackendDifferenceHarnessConfig) async throws -> RealBackendDifferenceHarnessResult =
            RealBackendDifferenceHarness.run

        XCTAssertEqual(config.preferredStorageBackend, .sqlite)
        XCTAssertTrue(config.requireE2eeQtsFailureMetrics)
        XCTAssertEqual(config.e2eeChatId, 7007)
        XCTAssertNotNil(run)
    }

    func testApiError501BindingCarriesStableStatusMessage() {
        let error = SdkError.ApiError501(message: "Backend API error: 501")
        guard case let .ApiError501(message) = error else {
            return XCTFail("ApiError501 binding changed shape")
        }
        XCTAssertTrue(message.contains("501"))
    }

    func testAuthTokenModel() {
        let token = AuthToken(
            accessToken: "access_123",
            refreshToken: "refresh_123",
            expiresAt: 1_710_000_000,
            tokenType: "Bearer",
            scopes: ["im:read"],
            userId: "user_1",
            claims: ["tenant": "demo"]
        )

        XCTAssertEqual(token.accessToken, "access_123")
        XCTAssertEqual(token.tokenType, "Bearer")
        XCTAssertEqual(token.userId, "user_1")
    }

    func testFileInfoModel() {
        let file = FileInfo(
            id: "file_1",
            filename: "demo.txt",
            originalFilename: "demo-original.txt",
            size: 128,
            mimeType: "text/plain",
            checksum: "abc",
            createdAt: 1_710_000_000,
            modifiedAt: nil,
            metadata: ["bucket": "default"],
            isEncrypted: false,
            encryptionKeyId: nil
        )

        XCTAssertEqual(file.id, "file_1")
        XCTAssertEqual(file.filename, "demo.txt")
        XCTAssertEqual(file.size, 128)
    }
}

private final class RecordingSdkUpdateListener: SdkUpdateListener {
    private(set) var events: [SdkUpdateEvent] = []

    func onUpdate(event: SdkUpdateEvent) {
        events.append(event)
    }
}
