import CryptoKit
import Foundation
#if canImport(MpSdk)
import MpSdk
#endif

/// Credentials supplied via the system file picker. The app keeps no copy of the imported file.
struct HostDemoConfiguration: Decodable {
    let appId: String
    let wireAppRef: String
    let origin: String
    let authIssuer: String?
    let hostKey: String
    let hostSecret: String
    let hostUserToken: String?
    let nativeAccount: Bool?
    let signerSeed: [UInt8]
    let noiseKey: [UInt8]
    let deviceId: String
    let imUserId: String?

    /// Constructs a native SDK using the imported host, device and Wire2 configuration.
    func makeSDK(
        storage: URL, consent: PlatformConsentUi? = nil, secureStorage: SecureStorage = KeychainSecureStorage()
    ) async throws -> MpSdk {
        let signer = try HostImSigner(seed: signerSeed)
        let config = MpConfig(
            hostKey: hostKey, hostSecret: hostSecret, baseUrl: origin,
            authIssuer: authIssuer, storageRoot: storage.path, deviceId: deviceId, platform: "ios",
            devicePublicKey: signer.identity.publicKey.rawRepresentation, virtualFilePrefix: nil,
            im: MpWire2Config(appRef: wireAppRef, noisePrivateKey: Data(noiseKey))
        )
        let builder = try nativeAccount == true
            ? MpSdkBuilder.forNativeAccount(config: config, signer: signer)
            : MpSdkBuilder(config: config, signer: signer)
        if nativeAccount == true, let consent { try builder.setConsentUi(ui: consent) }
        try builder.setSecureStorage(storage: secureStorage)
        return try await builder.build()
    }

    /// Reads a security-scoped URL and enforces the device and local-account input contract.
    static func open(_ url: URL) throws -> HostDemoConfiguration {
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        return try parse(Data(contentsOf: url))
    }

    /// Applies the same validation to configuration obtained through either host input.
    static func parse(_ data: Data, requireImUserId: Bool = true) throws -> HostDemoConfiguration {
        guard var fields = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw HostDemoConfigurationError.invalidConfiguration
        }
        let profileData: Data
        if let baseUrl = fields.removeValue(forKey: "base_url"), !(baseUrl is NSNull) {
            fields["origin"] = baseUrl
            profileData = try JSONSerialization.data(withJSONObject: fields)
        } else {
            profileData = data
        }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let config = try decoder.decode(Self.self, from: profileData)
        guard !config.origin.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              config.signerSeed.count == 32, config.noiseKey.count == 32 else {
            throw HostDemoConfigurationError.invalidConfiguration
        }
        if config.nativeAccount != true && (config.hostUserToken == nil || (requireImUserId && config.imUserId == nil)) {
            throw HostDemoConfigurationError.invalidConfiguration
        }
        if let value = config.imUserId {
            guard let id = Int64(value), id > 0, String(id) == value else {
                throw HostDemoConfigurationError.invalidConfiguration
            }
        }
        return config
    }
}

#if MP_HOST_IM_UI_TEST
/// Admits only an ephemeral loopback fixture. JSON credentials stay in memory.
enum HostImFixtureConfig {
    /// Stages the fixture's public trust certificate and parses the same host configuration as Files.
    static func fetch(_ endpoint: String, requireImUserId: Bool = true) async throws -> HostDemoConfiguration {
        guard let base = URL(string: endpoint), base.scheme == "http", base.host == "127.0.0.1" else {
            throw HostDemoConfigurationError.invalidConfiguration
        }
        let source = URLSession(configuration: .ephemeral)
        defer { source.finishTasksAndInvalidate() }
        let (cert, _) = try await source.data(from: base.appendingPathComponent("certificate"))
        let certURL = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("host-im-fixture-public.pem")
        try cert.write(to: certURL, options: .atomic)
        setenv("SSL_CERT_FILE", certURL.path, 1)
        let (data, _) = try await source.data(from: base.appendingPathComponent("configuration"))
        return try HostDemoConfiguration.parse(data, requireImUserId: requireImUserId)
    }
}
#endif

enum HostDemoConfigurationError: Error {
    case invalidConfiguration
}

/// Signs only challenges supplied by the native SDK using the enrolled demo identity.
final class HostImSigner: PlatformDeviceSigner {
    let identity: Curve25519.Signing.PrivateKey

    /// Restores the signing identity configured for this demo device.
    init(seed: [UInt8]) throws {
        identity = try Curve25519.Signing.PrivateKey(rawRepresentation: Data(seed))
    }

    /// Returns the detached Ed25519 signature for the SDK challenge.
    func signDevice(input: Data) throws -> Data {
        try identity.signature(for: input)
    }
}
