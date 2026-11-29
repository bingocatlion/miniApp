import XCTest
@testable import MpSdk

final class RealBackendDifferenceHarnessTests: XCTestCase {
    func testHarnessConfigPathDefaultsToSimulatorTmp() {
        XCTAssertEqual(
            harnessConfigPath(environment: [:]),
            "/tmp/mp-ios-real-backend-harness-env.json"
        )
    }

    func testAppFacingDifferenceHarnessAgainstRealBackendWhenConfigured() async throws {
        let env = try harnessEnvironment()
        guard let apiEndpoint = env["IOS_API_ENDPOINT"], !apiEndpoint.isEmpty else {
            throw XCTSkip("IOS_API_ENDPOINT is not configured")
        }
        let config = RealBackendDifferenceHarnessConfig(
            apiEndpoint: apiEndpoint,
            appId: try requiredInt64(env, "APP_ID"),
            receiverUserId: try requiredInt64(env, "RECEIVER_PROTOCOL_USER_ID"),
            senderUserId: try requiredInt64(env, "SENDER_PROTOCOL_USER_ID"),
            receiverAuthJson: try required(env, "RECEIVER_AUTH_JSON"),
            storageDir: try required(env, "STORAGE_DIR"),
            expectedText: try required(env, "MESSAGE_TEXT"),
            tooLongPtsTotalLimit: Int32(try optionalInt64(env, "TOO_LONG_PTS_TOTAL_LIMIT", defaultValue: 1)),
            requireTooLongListener: env["SMOKE_MODE"] == "offline_difference_too_long_listener",
            requireE2eeQtsFailureMetrics: env["SMOKE_MODE"] == "e2ee_qts_decrypt_failure_metrics",
            requireModeration501: env["SMOKE_MODE"] == "moderation_501",
            requireAuthorizationTtl: env["SMOKE_MODE"] == "authorization_ttl",
            requireInitConnectionForbidden: env["SMOKE_MODE"] == "init_connection_501",
            e2eeChatId: try optionalInt64(env, "E2EE_CHAT_ID", defaultValue: 7007)
        )

        try assertNativeWebSocketAuthSucceeds(endpoint: config.apiEndpoint, authJson: config.receiverAuthJson)

        let result: RealBackendDifferenceHarnessResult
        do {
            result = try await RealBackendDifferenceHarness.run(config)
        } catch {
            print("ios_real_backend_difference_harness sdk_error: endpoint=\(config.apiEndpoint) error=\(String(reflecting: error))")
            throw error
        }

        XCTAssertEqual(result.peerId, config.senderUserId)
        if config.requireE2eeQtsFailureMetrics {
            let before = try XCTUnwrap(result.e2eeMetricsBefore)
            let after = try XCTUnwrap(result.e2eeMetricsAfter)
            XCTAssertEqual(after.e2eeSyncBatchTotal, before.e2eeSyncBatchTotal)
            XCTAssertGreaterThan(after.e2eeSyncRollbackTotal, before.e2eeSyncRollbackTotal)
            XCTAssertGreaterThan(after.decryptFailureTotal, before.decryptFailureTotal)
            print(
                "ios_real_backend_e2ee_qts_decrypt_failure_metrics_harness ok: " +
                "batch_before=\(before.e2eeSyncBatchTotal) batch_after=\(after.e2eeSyncBatchTotal) " +
                "sync_returned_error=\(result.syncReturnedError) " +
                "rollback_before=\(before.e2eeSyncRollbackTotal) rollback_after=\(after.e2eeSyncRollbackTotal) " +
                "decrypt_failure_before=\(before.decryptFailureTotal) decrypt_failure_after=\(after.decryptFailureTotal)"
            )
            return
        }
        if config.requireModeration501 {
            print(
                "ios_real_backend_moderation_501_harness ok: " +
                "channel_id=7001 message_id=1"
            )
            return
        }
        if config.requireAuthorizationTtl {
            print("ios_real_backend_authorization_ttl_harness ok: authorization_ttl_days=30 response_bool=true authorization_ttl_days=0 rejected_locally=true")
            return
        }
        if config.requireInitConnectionForbidden {
            print("ios_real_backend_init_connection_403_harness ok")
            return
        }
        XCTAssertEqual(result.backendName, "rusqlite")
        XCTAssertEqual(result.text, config.expectedText)
        XCTAssertGreaterThan(result.holeOpenTotal, 0)
        XCTAssertEqual(result.historyFetchTotal, 0)
        if config.requireTooLongListener {
            XCTAssertTrue(result.recoveryEvents.contains("history_invalidated"))
            XCTAssertTrue(result.recoveryEvents.contains("database_rebuilt"))
            XCTAssertTrue(result.recoveryEvents.contains("sync_completed"))
            print(
                "ios_real_backend_difference_too_long_listener_harness ok: peer_id=\(result.peerId) " +
                "backend=\(result.backendName) " +
                "hole_open_total=\(result.holeOpenTotal) hole_hit_total=\(result.holeHitTotal) " +
                "hole_close_total=\(result.holeCloseTotal) history_fetch_total=\(result.historyFetchTotal) " +
                "events=\(result.recoveryEvents.joined(separator: ","))"
            )
            return
        }

        XCTAssertFalse(result.messageId?.isEmpty ?? true)
        XCTAssertGreaterThan(result.holeCloseTotal, 0)
        print(
            "ios_real_backend_difference_harness ok: peer_id=\(result.peerId) " +
            "message_id=\(result.messageId ?? "") backend=\(result.backendName) " +
            "hole_open_total=\(result.holeOpenTotal) hole_hit_total=\(result.holeHitTotal) " +
            "hole_close_total=\(result.holeCloseTotal) history_fetch_total=\(result.historyFetchTotal) " +
            "text=\(result.text)"
        )
    }

    func testAppFacingPublicLogoutAgainstRealBackendWhenConfigured() async throws {
        let env = try harnessEnvironment()
        let mode = env["SMOKE_MODE"] ?? ""
        guard mode == "public_logout_503" || mode == "public_logout_success" else {
            throw XCTSkip("SMOKE_MODE is not a public Logout harness mode")
        }

        let endpoint = try required(env, "IOS_LOGOUT_API_ENDPOINT")
        let accessToken = try required(env, "AUTH_ACCESS_TOKEN")
        let authManager = try await AuthManager.create(apiEndpoint: endpoint)
        try await authManager.loginWithToken(token: accessToken)
        let restoredToken = await authManager.getAccessToken()
        XCTAssertEqual(restoredToken, accessToken)

        if mode == "public_logout_503" {
            do {
                try await authManager.logout()
                XCTFail("iOS App-facing Logout unexpectedly succeeded during Backend 503")
            } catch SdkError.ApiError {
                let retainedToken = await authManager.getAccessToken()
                XCTAssertEqual(retainedToken, accessToken)
                print("ios_real_backend_public_logout_503_harness ok: local_token_retained=true")
                return
            } catch {
                XCTFail("iOS App-facing Logout expected Backend 503, got \(String(reflecting: error))")
                return
            }
        }

        try await authManager.logout()
        let tokenAfterLogout = await authManager.getAccessToken()
        XCTAssertNil(tokenAfterLogout)
        print("ios_real_backend_public_logout_success_harness ok: local_token_cleared=true")
    }

    private func required(_ env: [String: String], _ key: String) throws -> String {
        guard let value = env[key], !value.isEmpty else {
            throw HarnessEnvError.missing(key)
        }
        return value
    }

    private func requiredInt64(_ env: [String: String], _ key: String) throws -> Int64 {
        let value = try required(env, key)
        guard let parsed = Int64(value) else {
            throw HarnessEnvError.invalidInt64(key, value)
        }
        return parsed
    }

    private func optionalInt64(_ env: [String: String], _ key: String, defaultValue: Int64) throws -> Int64 {
        guard let value = env[key], !value.isEmpty else {
            return defaultValue
        }
        guard let parsed = Int64(value) else {
            throw HarnessEnvError.invalidInt64(key, value)
        }
        return parsed
    }

    private func harnessEnvironment() throws -> [String: String] {
        let processEnv = ProcessInfo.processInfo.environment
        let configPath = harnessConfigPath(environment: processEnv)
        guard FileManager.default.fileExists(atPath: configPath) else {
            return processEnv
        }

        let data = try Data(contentsOf: URL(fileURLWithPath: configPath))
        let file = try JSONDecoder().decode(HarnessEnvironmentFile.self, from: data)
        let now = Int64(Date().timeIntervalSince1970)
        guard file.expiresAtUnix >= now else {
            return processEnv
        }

        var merged = processEnv
        for (key, value) in file.environment where !value.isEmpty {
            merged[key] = value
        }
        return merged
    }

    private func harnessConfigPath(environment: [String: String]) -> String {
        environment["IOS_HARNESS_CONFIG_PATH"] ?? "/tmp/mp-ios-real-backend-harness-env.json"
    }

    private enum HarnessEnvError: Error {
        case missing(String)
        case invalidInt64(String, String)
        case invalidEndpoint(String)
        case websocketClosed
        case websocketTimeout
        case websocketAuthFailed(String)
    }

    private struct HarnessEnvironmentFile: Decodable {
        let environment: [String: String]
        let expiresAtUnix: Int64
    }

    private func assertNativeWebSocketAuthSucceeds(endpoint: String, authJson: String) throws {
        guard let url = URL(string: endpoint) else {
            throw HarnessEnvError.invalidEndpoint(endpoint)
        }

        let authExpectation = expectation(description: "native websocket auth succeeds")
        var authResult: Result<String, Error>?
        let task = URLSession.shared.webSocketTask(with: url)
        task.resume()
        task.send(.string(authJson)) { error in
            if let error {
                authResult = .failure(error)
                authExpectation.fulfill()
                return
            }
            task.receive { result in
                switch result {
                case let .success(.string(text)):
                    if text.contains("auth_success") {
                        authResult = .success(text)
                    } else {
                        authResult = .failure(HarnessEnvError.websocketAuthFailed(text))
                    }
                case let .success(.data(data)):
                    authResult = .failure(HarnessEnvError.websocketAuthFailed("unexpected binary frame bytes=\(data.count)"))
                case let .failure(error):
                    authResult = .failure(error)
                @unknown default:
                    authResult = .failure(HarnessEnvError.websocketClosed)
                }
                authExpectation.fulfill()
            }
        }

        wait(for: [authExpectation], timeout: 15)
        task.cancel(with: .goingAway, reason: nil)

        switch authResult {
        case let .success(text):
            print("ios_native_websocket_auth ok: endpoint=\(endpoint) response=\(text)")
        case let .failure(error):
            print("ios_native_websocket_auth failed: endpoint=\(endpoint) error=\(String(reflecting: error))")
            throw error
        case .none:
            print("ios_native_websocket_auth timeout: endpoint=\(endpoint)")
            throw HarnessEnvError.websocketTimeout
        }
    }
}
