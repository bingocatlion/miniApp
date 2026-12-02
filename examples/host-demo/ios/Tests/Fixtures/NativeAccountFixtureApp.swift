import CryptoKit
import SwiftUI

/// A minimal simulator host for the same binder and SwiftUI sheet shipped in the demo.
@main
struct NativeAccountFixtureApp: App {
    @StateObject private var host = FixtureHost()

    var body: some Scene {
        WindowGroup {
            VStack {
                Text(host.result).accessibilityIdentifier("fixture-result")
                Group {
                    Button("Check ticket") { Task { await host.bind(invalid: true) } }
                        .accessibilityIdentifier("fixture-invalid")
                    Button("Bind") { Task { await host.bind() } }
                        .accessibilityIdentifier("fixture-bind")
                    Button("Sign out") { Task { await host.signOut() } }
                        .accessibilityIdentifier("fixture-logout")
                    Button("Require OTP") { Task { await host.requireOTP() } }
                        .accessibilityIdentifier("fixture-require-otp")
                }
                .buttonStyle(.bordered)
                .disabled(host.busy)
            }
            .sheet(item: $host.prompt) { NativeAccountSheet(prompt: $0) }
            .task { await host.start() }
        }
    }
}

private struct FixtureProfile: Decodable {
    let origin: String
    let auth: String
    let app: String
    let host: String
    let secret: String
    let contact: String
}

private final class FixtureSigner: PlatformDeviceSigner, @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()

    /// Signs the real local Auth challenge for this simulator's isolated identity.
    func signDevice(input: Data) throws -> Data { try key.signature(for: input) }
}

@MainActor
private final class FixtureHost: ObservableObject {
    @Published var prompt: NativeAccountPrompt?
    @Published private(set) var result = "starting"
    @Published private(set) var busy = true

    private var sdk: MpSdk?
    private var binder: MpNativeAccountBinder?
    private var profile: FixtureProfile?
    private var ticket: String?

    /// Receives isolated fixture credentials only from the local test process.
    func start() async {
        guard sdk == nil else { return }
        do {
            guard let value = ProcessInfo.processInfo.environment["MP_TEST_NATIVE_IOS_ENDPOINT"],
                  let base = URL(string: value), base.scheme == "http", base.host == "127.0.0.1" else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let (data, _) = try await URLSession.shared.data(from: base.appendingPathComponent("profile"))
            let profile = try JSONDecoder().decode(FixtureProfile.self, from: data)
            let signer = FixtureSigner()
            let location = URL.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            let config = MpConfig(hostKey: profile.host, hostSecret: profile.secret, baseUrl: profile.origin,
                                  authIssuer: profile.auth, storageRoot: location.path, deviceId: "ios-native-ui",
                                  platform: "ios", devicePublicKey: signer.key.publicKey.rawRepresentation,
                                  virtualFilePrefix: nil, im: nil)
            let sdk = try await MpSdkBuilder.forNativeAccount(config: config, signer: signer).build()
            self.sdk = sdk
            self.profile = profile
            binder = MpNativeAccountBinder(sdk: sdk)
            result = "ready"
            busy = false
        } catch {
            result = "fixture-start-failed"
        }
    }

    /// Requests a real launch once and retries it after the user dismisses the sheet.
    func bind(invalid: Bool = false) async {
        guard !busy, let sdk, let profile, let binder else { return }
        busy = true
        defer { busy = false }
        do {
            let input: String
            if invalid {
                input = "invalid"
            } else if let ticket {
                input = ticket
            } else {
                let plan = try await sdk.prepareLaunch(appId: profile.app)
                guard plan.allowed, let issued = plan.ticket else { throw CocoaError(.fileReadNoPermission) }
                ticket = issued
                input = issued
            }
            let bound = try await binder.bind(appID: profile.app, ticket: input) { self.prompt = $0 }
            result = try bound.userRef()
        } catch NativeAccountError.Platform(let code) {
            result = "platform-\(code)"
        } catch {
            result = "bind-failed"
        }
    }

    /// Retires the test account and checks that its previous application ticket reports 1302.
    func signOut() async {
        guard !busy, let sdk, let profile, let ticket else { return }
        busy = true
        defer { busy = false }
        do {
            try await sdk.onHostLogout()
            do {
                _ = try await sdk.bindNativeApp(appId: profile.app, launchTicket: ticket)
                result = "ticket-still-valid"
            } catch NativeAccountError.Platform(1302) {
                self.ticket = nil
                result = "signed-out"
            }
        } catch {
            result = "logout-failed"
        }
    }

    /// Applies the real password failure threshold before the next visible sign-in.
    func requireOTP() async {
        guard !busy, let sdk, let profile else { return }
        busy = true
        defer { busy = false }
        do {
            for expected: Int32 in [1100, 1100, 1100, 1100, 1104] {
                do {
                    _ = try await sdk.loginNativeAccount(loginId: profile.contact, proof: .password(password: "invalid-fixture-password"))
                    result = "incorrect-password-accepted"
                    return
                } catch NativeAccountError.Platform(let actual) where actual == expected { }
            }
            result = "otp-required"
        } catch {
            result = "threshold-failed"
        }
    }
}
