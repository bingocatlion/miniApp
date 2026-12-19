import CryptoKit
import Foundation

final class DeviceSigner: PlatformDeviceSigner, @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()

    func signDevice(input: Data) throws -> Data { try key.signature(for: input) }
}

@main struct Probe {
    /// Writes a control marker to the parent process without logging any OTPs.
    private static func control(_ operation: String) {
        FileHandle.standardOutput.write(Data("native-account-control:\(operation)\n".utf8))
    }

    /// Gets the next value from the fixture's private pipe.
    private static func fixtureReply(_ operation: String) -> String {
        control(operation)
        guard let value = readLine() else { fatalError("fixture closed its response pipe") }
        return value
    }

    /// Verifies the exact platform error exposed by the generated binding.
    private static func expectPlatformCode<T>(_ wanted: Int32, _ operation: () async throws -> T) async throws {
        do {
            _ = try await operation()
            fatalError("expected a native account platform rejection")
        } catch NativeAccountError.Platform(let code) {
            precondition(code == wanted)
        }
    }

    static func main() async throws {
        let environment = ProcessInfo.processInfo.environment
        let liveOrigin = environment["MP_TEST_NATIVE_DIST_ORIGIN"]
        let live = liveOrigin != nil
        let base = liveOrigin ?? CommandLine.arguments[1]
        let storage = environment["MP_TEST_NATIVE_STORAGE"] ?? CommandLine.arguments[2]
        let appId = environment["MP_TEST_NATIVE_APP"] ?? "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
        let loginId = environment["MP_TEST_NATIVE_CONTACT"] ?? "fixture@example.org"
        let password = environment["MP_TEST_NATIVE_PASSWORD"] ?? "fixture-password"
        let signer = DeviceSigner()
        let config = MpConfig(hostKey: environment["MP_TEST_NATIVE_HOST_KEY"] ?? "hk_" + String(repeating: "A", count: 24),
                              hostSecret: environment["MP_TEST_NATIVE_HOST_SECRET"] ?? String(repeating: "A", count: 43),
                              baseUrl: base, authIssuer: environment["MP_TEST_NATIVE_AUTH_ORIGIN"], storageRoot: storage,
                              deviceId: "native-account-probe", platform: "ios",
                              devicePublicKey: signer.key.publicKey.rawRepresentation, virtualFilePrefix: nil)
        let sdk = try await MpSdkBuilder.forNativeAccount(config: config, signer: signer).build()

        if !live {
            try await expectPlatformCode(1005) { try await sdk.requestNativeOtp(loginId: loginId, purpose: .register) }
        }
        try await expectPlatformCode(1302) { try await sdk.bindNativeApp(appId: appId, launchTicket: "invalid") }
        let firstLaunch = live ? try await sdk.prepareLaunch(appId: appId) : nil
        if let firstLaunch {
            precondition(firstLaunch.allowed && firstLaunch.ticket != nil)
            try await expectPlatformCode(9011) { try await sdk.bindNativeApp(appId: appId, launchTicket: firstLaunch.ticket!) }
        }
        let ttl = try await sdk.requestNativeOtp(loginId: loginId, purpose: .register)
        precondition(ttl == 600)
        let registrationCode = live ? fixtureReply("code") : "012345"
        let registered = try await sdk.registerNativeAccount(
            loginId: loginId, kind: .email, password: password, otp: registrationCode
        )
        if !live { precondition(registered == "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ") }
        let launch: LaunchPlan
        if let firstLaunch { launch = firstLaunch } else { launch = try await sdk.prepareLaunch(appId: appId) }
        precondition(launch.allowed && launch.ticket != nil)
        let bound = try await sdk.bindNativeApp(appId: appId, launchTicket: launch.ticket!)
        let boundUser = try bound.userRef()
        precondition(boundUser == registered)
        try await sdk.onHostLogout()
        do {
            _ = try bound.userRef()
            fatalError("logged-out application remains bound")
        } catch is SdkError {}
        try await expectPlatformCode(1302) { try await sdk.bindNativeApp(appId: appId, launchTicket: launch.ticket!) }
        do {
            try sdk.verifyLaunchTicket(ticket: launch.ticket!, appId: appId)
            fatalError("logged-out launch ticket remains active")
        } catch is SdkError {}

        if live {
            let passwordUser = try await sdk.loginNativeAccount(loginId: loginId, proof: .password(password: password))
            precondition(passwordUser == registered)
            try await sdk.onHostLogout()
            for code: Int32 in [1100, 1100, 1100, 1100, 1104] {
                try await expectPlatformCode(code) {
                    try await sdk.loginNativeAccount(loginId: loginId, proof: .password(password: "invalid-fixture-password"))
                }
            }
        }
        try await expectPlatformCode(1104) {
            try await sdk.loginNativeAccount(loginId: loginId, proof: .password(password: password))
        }
        if live {
            try await expectPlatformCode(1005) { try await sdk.requestNativeOtp(loginId: loginId, purpose: .login) }
            precondition(fixtureReply("age-registration") == "ready")
        }
        let loginTtl = try await sdk.requestNativeOtp(loginId: loginId, purpose: .login)
        precondition(loginTtl == 600)
        let loginCode = live ? fixtureReply("code") : "032145"
        let authenticated = try await sdk.loginNativeAccount(loginId: loginId, proof: .otp(otp: loginCode))
        precondition(authenticated == registered)
        try await sdk.onHostLogout()
        let readiness = try sdk.readinessJson()
        precondition(readiness.contains("\"account\":\"unbound\""))
        try await sdk.shutdown()
        if live { control("user:\(authenticated)") }
    }
}
