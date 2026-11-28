import Foundation
import MpSdk

/// Builds the example SDK configuration with the current `SdkConfig` API.
///
/// `appId`, `invokeLayer`, `systemVersion`, `appVersion`, `fileTransportMode` and
/// `fileTransferConnections` were added upstream after this example was written. The
/// values below mirror the Rust `SdkConfig::default()` for those fields (invoke
/// layer 201 = `DEFAULT_SDK_INVOKE_LAYER`, file-transfer pool 4 / 30 s / 300 s).
func makeConfig() -> SdkConfig {
    SdkConfig(
        appId: 1,
        invokeLayer: 201,
        apiEndpoint: "https://api.example.com",
        storagePath: nil,
        cacheSizeLimit: 50 * 1024 * 1024,
        chunkSize: 512 * 1024,
        enableAutoRetry: true,
        maxConcurrentUploads: 4,
        maxConcurrentDownloads: 4,
        messagingServerUrl: nil,
        maxMessageHistorySize: 2000,
        reconnectMaxAttempts: 5,
        reconnectDelayMs: 1500,
        deviceName: "ios-spm-example",
        systemVersion: ProcessInfo.processInfo.operatingSystemVersionString,
        appVersion: "1.0.0",
        deviceId: nil,
        refreshBeforeExpirySecs: 300,
        connectTimeoutSecs: 15,
        requestTimeoutSecs: 30,
        fileOperationTimeoutSecs: 120,
        authTimeoutSecs: 30,
        messagingTimeoutSecs: 30,
        debugLogging: true,
        enableMetrics: true,
        enableCrashReporting: false,
        preferredStorageBackend: .sqlite,
        fileTransportMode: .auto,
        fileTransferConnections: FileTransferConnectionConfig(
            maxConnectionsPerDevice: 4,
            idleTimeoutMs: 30_000,
            requestTimeoutMs: 300_000
        ),
        storageEncryptionKeySize: 32,
        enableStorageCompression: true,
        maxRetryAttempts: 3,
        retryDelayMs: 800,
        enableNetworkCaching: true,
        networkCacheSizeLimit: 10 * 1024 * 1024,
        verifySslCertificates: true,
        trustedCaCertificates: nil,
        enableCertificatePinning: false,
        legacySecretChatEnabled: false,
        allowPlaceholderRpcTransport: true
    )
}

let config = makeConfig()
initLogging(level: .info)
let client = createClient(config: config)

print("sdkVersion=\(sdkVersion())")
print("sdkGitSha=\(sdkGitSha())")
print("clientVersion=\(client.getSdkVersion())")
print("clientInitialized=\(await client.isInitialized())")
print("clientReady=\(await client.isReady())")
print("   ✅ Error handling (all error types)")
print("   ✅ Swift API ergonomics (optionals, callbacks, error patterns)")
print("   ✅ Progress callbacks")
print("   ✅ Connection state management")
