import Foundation

private final class OfflineSigner: PlatformDeviceSigner {
    /// Rejected requests never reach signing or a network operation.
    func signDevice(input: Data) throws -> Data {
        fatalError("a rejected bridge request asked for a device signature")
    }
}

private final class UnusedListener: EventListener {
    /// Rejected subscriptions never attach a callback.
    func onEvent(eventJson: String) {
        fatalError("a rejected bridge subscription delivered an event")
    }
}

@main
private enum BridgeFailureProbe {
    /// Calls the real exported methods and compares the decoded errors with the shared fixtures.
    static func main() async throws {
        let fixture = URL(fileURLWithPath: CommandLine.arguments[1])
        let catalog = try JSONSerialization.jsonObject(with: Data(contentsOf: fixture)) as! [String: Any]
        let failure = (catalog["failures"] as! [[String: Any]]).first { $0["name"] as? String == "ticket_mismatch" }!
        var expected = failure["result"] as! [String: Any]
        var envelope = catalog["envelope"] as! [String: Any]
        let appID = envelope["appId"] as! String
        envelope["ticket"] = "missing"
        let data = String(decoding: try JSONSerialization.data(withJSONObject: ["__mp": envelope]), as: UTF8.self)
        let directory = Foundation.FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? Foundation.FileManager.default.removeItem(at: directory) }
        let config = MpConfig(
            hostKey: "hk_" + String(repeating: "A", count: 24),
            hostSecret: String(repeating: "A", count: 43),
            baseUrl: "http://127.0.0.1:1",
            authIssuer: nil,
            storageRoot: directory.path,
            deviceId: "ffi-bridge-probe",
            platform: "ios",
            devicePublicKey: Data(repeating: 2, count: 32),
            virtualFilePrefix: nil
        )
        let sdk = try await MpSdkBuilder(config: config, signer: OfflineSigner()).build()
        do {
            _ = try await sdk.bridgeInvokeWithDetails(
                module: "MPUpdate", event: "MPUpdate.watch", dataJson: data, platformAppId: appID
            )
            fatalError("expected a native invocation rejection")
        } catch let BridgeCallError.Rejected(failureJson) {
            let actual = try JSONSerialization.jsonObject(with: Data(failureJson.utf8)) as! NSDictionary
            precondition(actual.isEqual(to: expected), "invocation rejection drifted from the shared fixture")
        }
        do {
            _ = try sdk.bridgeSubscribeWithDetails(
                module: "MPUpdate", ticket: "missing", listener: UnusedListener(), platformAppId: appID
            )
            fatalError("expected a native subscription rejection")
        } catch let BridgeCallError.Rejected(failureJson) {
            expected["request_id"] = NSNull()
            expected["errMsg"] = "MPUpdate.onEvent:fail ticket mismatch"
            let actual = try JSONSerialization.jsonObject(with: Data(failureJson.utf8)) as! NSDictionary
            precondition(actual.isEqual(to: expected), "subscription rejection drifted from the shared fixture")
        }
        do {
            _ = try await sdk.bridgeInvoke(
                module: "MPUpdate", event: "MPUpdate.watch", dataJson: data, platformAppId: appID
            )
            fatalError("expected a legacy invocation rejection")
        } catch SdkError.ApiError {
            // Older generated clients continue to receive the same error variant.
        }
        try await sdk.shutdown()
        print("NATIVE_SWIFT_BRIDGE_FAILURES_PASS invoke=1302 subscribe=1302 legacy=ApiError")
    }
}
