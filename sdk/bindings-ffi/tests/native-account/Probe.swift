import CryptoKit
import Foundation

final class DeviceSigner: PlatformDeviceSigner, @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()

    func signDevice(input: Data) throws -> Data { try key.signature(for: input) }
}

@main struct Probe {
    static func main() async throws {
        let base = CommandLine.arguments[1]
        let storage = CommandLine.arguments[2]
        let appId = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
        let userRef = "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
        let loginId = "fixture@example.org"
        let password = "fixture-password"
        let signer = DeviceSigner()
        let config = MpConfig(hostKey: "hk_" + String(repeating: "A", count: 24),
                              hostSecret: String(repeating: "A", count: 43),
                              baseUrl: base, authIssuer: nil, storageRoot: storage,
                              deviceId: "native-account-probe", platform: "ios",
                              devicePublicKey: signer.key.publicKey.rawRepresentation, virtualFilePrefix: nil)
        let sdk = try await MpSdkBuilder.forNativeAccount(config: config, signer: signer).build()

        do {
            _ = try await sdk.requestNativeOtp(loginId: loginId, purpose: .register)
            fatalError("expected rate limit")
        } catch NativeAccountError.Platform(let code) {
            precondition(code == 1005)
        }
        let ttl = try await sdk.requestNativeOtp(loginId: loginId, purpose: .register)
        precondition(ttl == 600)
        let registered = try await sdk.registerNativeAccount(
            loginId: loginId, kind: .email, password: password, otp: "012345"
        )
        precondition(registered == userRef)
        let launch = try await sdk.prepareLaunch(appId: appId)
        let bound = try await sdk.bindApp(appId: appId, options: BindOptions(launchTicket: launch.ticket!, hostUserToken: nil))
        let boundUser = try bound.userRef()
        precondition(boundUser == userRef)
        try await sdk.onHostLogout()
        do {
            _ = try bound.userRef()
            fatalError("logged-out application remains bound")
        } catch is SdkError {}

        do {
            _ = try await sdk.loginNativeAccount(loginId: loginId, proof: .password(password: password))
            fatalError("expected OTP requirement")
        } catch NativeAccountError.Platform(let code) {
            precondition(code == 1104)
        }
        let loginTtl = try await sdk.requestNativeOtp(loginId: loginId, purpose: .login)
        precondition(loginTtl == 600)
        let authenticated = try await sdk.loginNativeAccount(loginId: loginId, proof: .otp(otp: "032145"))
        precondition(authenticated == userRef)
        try await sdk.onHostLogout()
        try await sdk.shutdown()
    }
}
