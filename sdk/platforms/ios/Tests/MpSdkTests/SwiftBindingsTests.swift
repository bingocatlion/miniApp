import XCTest
@testable import MpSdk

final class SwiftBindingsTests: XCTestCase {

    func testSdkMetadataIsAvailable() {
        XCTAssertFalse(sdkVersion().isEmpty)
        XCTAssertFalse(sdkGitSha().isEmpty)
    }

    func testPlatformConfigModel() {
        let config = MpConfig(
            hostKey: "hk_" + String(repeating: "A", count: 24),
            hostSecret: String(repeating: "A", count: 43),
            baseUrl: "http://127.0.0.1:1",
            authIssuer: nil,
            storageRoot: "/tmp/swift-platform-test",
            deviceId: "swift-bindings-test",
            platform: "ios",
            devicePublicKey: Data(repeating: 2, count: 32),
            virtualFilePrefix: nil,
            im: nil
        )

        XCTAssertEqual(config.baseUrl, "http://127.0.0.1:1")
        XCTAssertEqual(config.storageRoot, "/tmp/swift-platform-test")
        XCTAssertEqual(config.platform, "ios")
        XCTAssertEqual(config.devicePublicKey.count, 32)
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
        let setListener: (MessagingClient) -> (SdkUpdateListener?) async throws -> Void =
            MessagingClient.setUpdateListener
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

    func testRealBackendDifferenceHarnessApiShapeIsStable() async throws {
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
        do {
            _ = try await run(config)
            XCTFail("reserved E2EE mode unexpectedly succeeded")
        } catch PlatformImOpenError.EncryptionUnavailable(let code) {
            XCTAssertEqual(code, 9012)
        }
    }

    /// The generated entry must reject E2EE before asking the host to sign.
    func testPlatformImRejectsReservedModeBeforeSigning() async throws {
        final class UnexpectedSigner: PlatformImDeviceSigner {
            func signImDeviceProof(input: Data) throws -> Data {
                XCTFail("reserved E2EE mode requested a device signature")
                return Data()
            }
        }

        do {
            _ = try await ImClient.fromPlatformWithEncryption(
                authOrigin: "https://127.0.0.1:1",
                wireAppRef: "app_test",
                deviceSession: "mpdv_test",
                appAccessToken: nil,
                noisePrivateKey: Data(),
                deviceSigner: UnexpectedSigner(),
                encryption: .e2ee
            )
            XCTFail("reserved E2EE mode unexpectedly succeeded")
        } catch PlatformImOpenError.EncryptionUnavailable(let code) {
            XCTAssertEqual(code, 9012)
        }
    }

    func testApiError501BindingCarriesStableStatusMessage() {
        let failure = PlatformRequestFailure(
            code: 501, errorKey: "error.general", displayMessage: "Backend API error: 501",
            requestId: "fixture-501", retryable: false, detailsJson: nil, retryClass: "R0"
        )
        let error = SdkError.ApiError501(failure: failure)
        guard case let .ApiError501(record) = error else {
            return XCTFail("ApiError501 binding changed shape")
        }
        XCTAssertEqual(record.code, 501)
        XCTAssertEqual(record.displayMessage, "Backend API error: 501")
        XCTAssertEqual(record.requestId, "fixture-501")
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
