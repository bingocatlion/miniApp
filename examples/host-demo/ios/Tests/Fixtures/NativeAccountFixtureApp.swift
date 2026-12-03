import CryptoKit
import SwiftUI

/// A minimal simulator host for the same binder and SwiftUI sheet shipped in the demo.
@main
struct NativeAccountFixtureApp: App {
    @StateObject private var host = FixtureHost()
    @StateObject private var consent = NativeConsentPresenter()

    var body: some Scene {
        WindowGroup {
            VStack {
                Text(host.result).accessibilityIdentifier("fixture-result")
                Text(host.received).accessibilityIdentifier("fixture-received")
                Group {
                    Button("Check ticket") { Task { await host.bind(invalid: true) } }
                        .accessibilityIdentifier("fixture-invalid")
                    Button("Bind") { Task { await host.bind() } }
                        .accessibilityIdentifier("fixture-bind")
                    Button("Sign out") { Task { await host.signOut() } }
                        .accessibilityIdentifier("fixture-logout")
                    Button("Require OTP") { Task { await host.requireOTP() } }
                        .accessibilityIdentifier("fixture-require-otp")
                    if host.wireEnabled {
                        Button("Connect IM") { Task { await host.connect() } }
                            .accessibilityIdentifier("fixture-connect")
                        Button("Send message") { Task { await host.send() } }
                            .accessibilityIdentifier("fixture-send")
                    }
                }
                .buttonStyle(.bordered)
                .disabled(host.busy)
            }
            .sheet(item: $host.prompt) { NativeAccountSheet(prompt: $0) }
            .overlay { NativeConsentOverlay(presenter: consent) }
            .task { await host.start(consent: consent) }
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
    let wireEndpoint: String?
    let wireCertificate: String?
    let peerAccount: String?
}

private final class FixtureSigner: PlatformDeviceSigner, @unchecked Sendable {
    let key = Curve25519.Signing.PrivateKey()

    /// Signs the real local Auth challenge for this simulator's isolated identity.
    func signDevice(input: Data) throws -> Data { try key.signature(for: input) }
}

private final class FixtureMessages: ImMessageListener {
    private let receive: @Sendable (ImMessageEvent) -> Void

    init(receive: @escaping @Sendable (ImMessageEvent) -> Void) { self.receive = receive }

    /// Forwards committed events without touching UI state on the callback worker.
    func onMessage(message: ImMessageEvent) { receive(message) }

    /// The two-message fixture must never overflow its event stream.
    func onHistoryRequired(skipped: UInt64) { preconditionFailure("fixture message stream overflow") }
}

@MainActor
private final class FixtureHost: ObservableObject {
    @Published var prompt: NativeAccountPrompt?
    @Published private(set) var result = "starting"
    @Published private(set) var busy = true
    @Published private(set) var wireEnabled = false
    @Published private(set) var received = ""

    private var sdk: MpSdk?
    private var binder: MpNativeAccountBinder?
    private var profile: FixtureProfile?
    private var ticket: String?
    private var bound: AppSession?
    private var im: ImClient?
    private var messages: Subscription?

    /// Receives isolated fixture credentials only from the local test process.
    func start(consent: PlatformConsentUi) async {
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
            let wire = try trustFixtureGateway(profile)
            let config = MpConfig(hostKey: profile.host, hostSecret: profile.secret, baseUrl: profile.origin,
                                  authIssuer: profile.auth, storageRoot: location.path, deviceId: "ios-native-ui",
                                  platform: "ios", devicePublicKey: signer.key.publicKey.rawRepresentation,
                                  virtualFilePrefix: nil, im: wire)
            let builder = try MpSdkBuilder.forNativeAccount(config: config, signer: signer)
            try builder.setSecureCredentialStore(store: KeychainSecureCredentialStore())
            if wire != nil { try builder.setConsentUi(ui: consent) }
            let sdk = try await builder.build()
            self.sdk = sdk
            self.profile = profile
            binder = MpNativeAccountBinder(sdk: sdk)
            wireEnabled = wire != nil
            result = "ready"
            busy = false
        } catch {
            result = "fixture-start-failed"
        }
    }

    /// Trusts the ephemeral certificate only in this simulator fixture process.
    private func trustFixtureGateway(_ profile: FixtureProfile) throws -> MpWire2Config? {
        guard let endpoint = profile.wireEndpoint else { return nil }
        guard let url = URL(string: endpoint), url.scheme == "wss", url.host == "127.0.0.1",
              let certificate = profile.wireCertificate, let peer = profile.peerAccount,
              let id = Int64(peer), id > 0 else { throw CocoaError(.fileReadCorruptFile) }
        let file = URL.temporaryDirectory.appendingPathComponent("\(UUID().uuidString)-wire.pem")
        try certificate.write(to: file, atomically: true, encoding: .utf8)
        setenv("SSL_CERT_FILE", file.path, 1)
        return MpWire2Config(appRef: profile.app, noisePrivateKey: Data((0..<32).map { _ in UInt8.random(in: .min ... .max) }))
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
            self.bound = bound
            result = try bound.userRef()
        } catch NativeAccountError.Platform(let code) {
            result = "platform-\(code)"
        } catch {
            result = "bind-failed"
        }
    }

    /// Uses the already bound application on the same SDK to authorize and open Wire2.
    func connect() async {
        guard !busy, let bound else { return }
        busy = true
        defer { busy = false }
        do {
            let client = try await bound.imWithConsent()
            let local = try client.userId()
            let peer = try peerID()
            guard local > 0, local != peer else { throw CocoaError(.fileReadCorruptFile) }
            let conversation = "dm:\(min(local, peer)):\(max(local, peer))"
            messages = try bound.subscribeImMessages(listener: FixtureMessages { [weak self] event in
                guard !event.outgoing, event.conversation == conversation, event.convSeq == 2,
                      event.authorUserId == peer, event.text == "peer to ios" else { return }
                Task { @MainActor in self?.received = "peer to ios #2" }
            })
            im = client
            result = "im-online"
        } catch NativeAccountError.Platform(let code) {
            result = "platform-\(code)"
        } catch {
            result = "im-connect-failed"
        }
    }

    /// Queues one private message and checks the server's committed sequence.
    func send() async {
        guard !busy, let im else { return }
        busy = true
        defer { busy = false }
        do {
            let local = try im.userId()
            let peer = try peerID()
            let conversation = "dm:\(min(local, peer)):\(max(local, peer))"
            let id = "0194de1d-2b00-7000-8000-000000000001"
            try await im.send(conversation: conversation, clientMessageId: id, text: "ios to peer")
            for _ in 0..<180 {
                if let status = try await im.sendStatus(clientMessageId: id), status.state == .sent {
                    result = "im-sent-\(status.convSeq ?? 0)"
                    return
                }
                try await Task.sleep(nanoseconds: 30_000_000)
            }
        } catch { }
        result = "im-send-failed"
    }

    /// Resolves only the peer identifier supplied by the disposable server fixture.
    private func peerID() throws -> Int64 {
        guard let value = profile?.peerAccount, let peer = Int64(value), peer > 0 else {
            throw CocoaError(.fileReadCorruptFile)
        }
        return peer
    }

    /// Retires the test account and checks that its previous application ticket reports 1302.
    func signOut() async {
        guard !busy, let sdk, let profile, let ticket else { return }
        busy = true
        defer { busy = false }
        do {
            try await sdk.onHostLogout()
            if let im, (try? im.userId()) != nil {
                result = "im-still-authorized"
                return
            }
            messages?.cancel()
            messages = nil
            im = nil
            bound = nil
            received = ""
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
