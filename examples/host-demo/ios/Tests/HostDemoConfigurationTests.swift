import Foundation

@main
struct HostDemoConfigurationTests {
    /// Checks the shared base URL and legacy alias through the real JSON parser.
    static func main() throws {
        let localOrigin = "http://127.0.0.1:8080"
        let legacyOrigin = "http://127.0.0.1:8081"
        var profile: [String: Any] = [
            "app_id": "demo_app",
            "wire_app_ref": "fixture-wire",
            "host_key": "fixture-key",
            "host_secret": "fixture-secret",
            "host_user_token": "mphu_fixture",
            "signer_seed": Array(repeating: 0, count: 32),
            "noise_key": Array(repeating: 0, count: 32),
            "device_id": "fixture-device",
            "im_user_id": "42",
            "base_url": localOrigin
        ]
        let testCanonical = try HostDemoConfiguration.parse(JSONSerialization.data(withJSONObject: profile))
        precondition(testCanonical.origin == localOrigin)
        profile["origin"] = legacyOrigin
        let testPriority = try HostDemoConfiguration.parse(JSONSerialization.data(withJSONObject: profile))
        precondition(testPriority.origin == localOrigin)
        profile.removeValue(forKey: "base_url")
        let testLegacy = try HostDemoConfiguration.parse(JSONSerialization.data(withJSONObject: profile))
        precondition(testLegacy.origin == legacyOrigin)
        profile.removeValue(forKey: "host_user_token")
        profile.removeValue(forKey: "im_user_id")
        profile["native_account"] = true
        let native = try HostDemoConfiguration.parse(JSONSerialization.data(withJSONObject: profile))
        precondition(native.nativeAccount == true && native.hostUserToken == nil && native.imUserId == nil)
        profile["native_account"] = false
        do {
            _ = try HostDemoConfiguration.parse(JSONSerialization.data(withJSONObject: profile))
            preconditionFailure("mapped configuration requires its account inputs")
        } catch HostDemoConfigurationError.invalidConfiguration { }
        print("HostDemoConfiguration URL and account modes passed")
    }
}
