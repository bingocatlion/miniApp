import XCTest
@testable import MpSdk

final class MpSdkTests: XCTestCase {

    func testEnumsExposeExpectedCases() {
        let authStates: [AuthStatus] = [
            .notAuthenticated,
            .authenticating,
            .authenticated,
            .tokenExpired,
            .refreshingToken,
            .authenticationFailed,
        ]
        XCTAssertEqual(authStates.count, 6)

        let connectionStates: [ConnectionState] = [
            .disconnected,
            .connecting,
            .connected,
            .reconnecting,
            .error,
        ]
        XCTAssertEqual(connectionStates.count, 5)

        let backends: [StorageBackendType] = [.memory, .sqlite, .indexedDb]
        XCTAssertEqual(backends.count, 3)
    }

    func testSdkErrorLocalizedDescription() {
        let failure = PlatformRequestFailure(
            code: 1001, errorKey: "error.invalid_params", displayMessage: "invalid config",
            requestId: nil, retryable: false, detailsJson: nil, retryClass: "R0"
        )
        let err = SdkError.ConfigurationError(failure: failure)
        XCTAssertTrue(err.errorDescription?.contains("ConfigurationError") == true)
        XCTAssertTrue(err.errorDescription?.contains("invalid config") == true)
    }

    func testMessageEquatable() {
        let a = Message(
            id: "m1",
            content: "hello",
            sender: "u1",
            recipient: "u2",
            timestamp: 100,
            messageType: "text",
            metadata: ["k": "v"],
            isEncrypted: false,
            replyToId: nil,
            attachments: ["f1"],
            expiresAt: nil,
            isRead: false,
            isDelivered: true
        )
        let b = Message(
            id: "m1",
            content: "hello",
            sender: "u1",
            recipient: "u2",
            timestamp: 100,
            messageType: "text",
            metadata: ["k": "v"],
            isEncrypted: false,
            replyToId: nil,
            attachments: ["f1"],
            expiresAt: nil,
            isRead: false,
            isDelivered: true
        )
        XCTAssertEqual(a, b)
    }

    func testProgressMessageAndConnectionListenerContracts() {
        final class TestProgressListener: ProgressListener {
            var progressed = false
            func onCancelled() {}
            func onCompleted() {}
            func onError(errorMessage: String) {}
            func onProgress(current: UInt64, total: UInt64) { progressed = true }
            func onProgressWithSpeed(current: UInt64, total: UInt64, speedBytesPerSec: Double) { progressed = true }
            func onStageChanged(stageName: String, stageDescription: String) {}
        }

        final class TestMessageListener: MessageListener {
            var lastMessageId: String?
            func onMessage(message: Message) { lastMessageId = message.id }
            func onMessageDeleted(messageId: String) {}
            func onMessageDeliveryReceipt(messageId: String, deliveredAt: UInt64) {}
            func onMessageReadReceipt(messageId: String, userId: String, readAt: UInt64) {}
            func onMessageUpdated(message: Message) {}
            func onTypingIndicator(userId: String, isTyping: Bool) {}
        }

        final class TestConnectionListener: ConnectionStateListener {
            var lastState: ConnectionState?
            func onConnectionError(errorMessage: String) {}
            func onNetworkQualityChanged(qualityScore: Double) {}
            func onReconnectAttempt(attemptNumber: UInt32, maxAttempts: UInt32) {}
            func onStateChange(state: ConnectionState) { lastState = state }
        }

        let progress = TestProgressListener()
        progress.onProgress(current: 1, total: 2)
        XCTAssertTrue(progress.progressed)

        let message = Message(
            id: "listener_msg",
            content: "ok",
            sender: "u1",
            recipient: "u2",
            timestamp: 1,
            messageType: nil,
            metadata: nil,
            isEncrypted: false,
            replyToId: nil,
            attachments: nil,
            expiresAt: nil,
            isRead: false,
            isDelivered: false
        )
        let messageListener = TestMessageListener()
        messageListener.onMessage(message: message)
        XCTAssertEqual(messageListener.lastMessageId, "listener_msg")

        let connectionListener = TestConnectionListener()
        connectionListener.onStateChange(state: .connected)
        XCTAssertEqual(connectionListener.lastState, .connected)
    }
}
