import Cocoa
import FlutterMacOS
#if canImport(MpSdk)
import MpSdk
#endif

public class MpSdkFlutterPlugin: NSObject, FlutterPlugin {
  private var explicitPeerCandidates: [Int64: [Int64]] = [:]
  private var runtimeInitialized = false
  #if canImport(MpSdk)
  private var sdkClient: SdkClient?
  #endif

  public static func register(with registrar: FlutterPluginRegistrar) {
    let channel = FlutterMethodChannel(name: "mp_sdk_flutter", binaryMessenger: registrar.messenger)
    let instance = MpSdkFlutterPlugin()
    registrar.addMethodCallDelegate(instance, channel: channel)
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "getPlatformVersion":
      result("macOS " + ProcessInfo.processInfo.operatingSystemVersionString)
    case "getPlatformInfo":
      result([
        "platform": "macos",
        "sdkVersion": "0.1.0",
        "platformVersion": ProcessInfo.processInfo.operatingSystemVersionString,
        "isNativeLibraryLoaded": true,
      ])
    case "getPlatformCapabilities":
      result([
        "fileOperations": true,
        "messaging": true,
        "authentication": true,
        "backgroundProcessing": true,
        "notifications": true,
        "biometricAuth": false,
        "networkMonitoring": true,
        "storageEncryption": true,
        "p2pLanDiscoveryRuntime": runtimeInitialized,
      ])
    case "getDefaultStoragePath":
      result(getDefaultStoragePath())
    case "isNativeLibraryLoaded":
      result(true)
    case "initializePlatformRuntime":
      result(initializePlatformRuntime())
    case "initializePlatform":
      do {
        try initializePlatform(arguments: call.arguments as? [String: Any])
        result(nil)
      } catch {
        result(
          FlutterError(
            code: "INITIALIZATION_ERROR",
            message: "Failed to initialize platform: \(error.localizedDescription)",
            details: nil
          )
        )
      }
    case "cleanupPlatform":
      do {
        try cleanupPlatform()
        result(nil)
      } catch {
        result(
          FlutterError(
            code: "CLEANUP_ERROR",
            message: "Failed to cleanup platform: \(error.localizedDescription)",
            details: nil
          )
        )
      }
    case "configurePlatformOptimizations":
      result(nil)
    case "e2eeSetChatPeerMapping":
      guard let args = call.arguments as? [String: Any],
            let chatId = (args["chatId"] as? NSNumber)?.int64Value,
            let peerUserId = (args["peerUserId"] as? NSNumber)?.int64Value,
            chatId > 0,
            peerUserId > 0 else {
        result(
          FlutterError(
            code: "INVALID_INPUT",
            message: "chatId and peerUserId must be positive",
            details: nil
          )
        )
        return
      }
      do {
        try e2eeSetChatPeerMapping(chatId: chatId, peerUserId: peerUserId)
        result(nil)
      } catch {
        result(
          FlutterError(
            code: "E2EE_RUNTIME_ERROR",
            message: "Failed to set peer mapping: \(error.localizedDescription)",
            details: nil
          )
        )
      }
    case "e2eeSetChatPeerCandidates":
      guard let args = call.arguments as? [String: Any],
            let chatId = (args["chatId"] as? NSNumber)?.int64Value,
            let peerValues = args["peerUserIds"] as? [NSNumber],
            chatId > 0,
            !peerValues.isEmpty else {
        result(
          FlutterError(
            code: "INVALID_INPUT",
            message: "chatId must be positive and peerUserIds non-empty",
            details: nil
          )
        )
        return
      }
      var dedup = Set<Int64>()
      let normalized = peerValues
        .map { $0.int64Value }
        .filter { $0 > 0 && dedup.insert($0).inserted }
      if normalized.isEmpty {
        result(
          FlutterError(
            code: "INVALID_INPUT",
            message: "peerUserIds must contain positive IDs",
            details: nil
          )
        )
        return
      }
      do {
        try e2eeSetChatPeerCandidates(chatId: chatId, peerUserIds: normalized)
        result(nil)
      } catch {
        result(
          FlutterError(
            code: "E2EE_RUNTIME_ERROR",
            message: "Failed to set peer candidates: \(error.localizedDescription)",
            details: nil
          )
        )
      }
    case "e2eeRuntimeCapabilities":
      do {
        result(try e2eeRuntimeCapabilities())
      } catch {
        result(
          FlutterError(
            code: "E2EE_RUNTIME_ERROR",
            message: "Failed to get runtime capabilities: \(error.localizedDescription)",
            details: nil
          )
        )
      }
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func getDefaultStoragePath() -> String {
    let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
    let base = appSupport?.path ?? NSTemporaryDirectory()
    let sdkPath = (base as NSString).appendingPathComponent("mp_sdk")
    if !FileManager.default.fileExists(atPath: sdkPath) {
      try? FileManager.default.createDirectory(
        atPath: sdkPath,
        withIntermediateDirectories: true,
        attributes: nil
      )
    }
    return sdkPath
  }

  private func initializePlatform(arguments: [String: Any]?) throws {
    _ = initializePlatformRuntime()

    let storagePath = getDefaultStoragePath()
    if !FileManager.default.fileExists(atPath: storagePath) {
      try FileManager.default.createDirectory(
        atPath: storagePath,
        withIntermediateDirectories: true,
        attributes: nil
      )
    }

    #if canImport(MpSdk)
    if sdkClient == nil {
      let config = makeSdkConfig(arguments: arguments, storagePath: storagePath)
      let client = createClient(config: config)
      try client.initialize()
      sdkClient = client
    }
    #endif
  }

  private func initializePlatformRuntime() -> [String: Any] {
    let alreadyInitialized = runtimeInitialized
    runtimeInitialized = true
    return [
      "platform": "macos",
      "initialized": true,
      "alreadyInitialized": alreadyInitialized,
      "nativeContextAvailable": false,
      "requiresEntitlement": true,
      "requiredEntitlement": "com.apple.security.network.client",
      "error": "",
    ]
  }

  private func cleanupPlatform() throws {
    #if canImport(MpSdk)
    if let client = sdkClient {
      try? client.shutdown()
      sdkClient = nil
    }
    #endif
    explicitPeerCandidates.removeAll()
  }

  private func e2eeSetChatPeerMapping(chatId: Int64, peerUserId: Int64) throws {
    #if canImport(MpSdk)
    if let client = sdkClient {
      try client.e2eeSetChatPeerMapping(chatId: chatId, peerUserId: peerUserId)
      explicitPeerCandidates[chatId] = [peerUserId]
      return
    }
    #endif
    explicitPeerCandidates[chatId] = [peerUserId]
  }

  private func e2eeSetChatPeerCandidates(chatId: Int64, peerUserIds: [Int64]) throws {
    #if canImport(MpSdk)
    if let client = sdkClient {
      try client.e2eeSetChatPeerCandidates(chatId: chatId, peerUserIds: peerUserIds)
      explicitPeerCandidates[chatId] = peerUserIds
      return
    }
    #endif
    explicitPeerCandidates[chatId] = peerUserIds
  }

  private func e2eeRuntimeCapabilities() throws -> [String: String] {
    #if canImport(MpSdk)
    if let client = sdkClient {
      var capabilities = try client.e2eeRuntimeCapabilities()
      capabilities["peer_mapping_explicit_api_exported"] = "true"
      if capabilities["peer_mapping_explicit_candidate_chat_count"] == nil {
        capabilities["peer_mapping_explicit_candidate_chat_count"] = "\(explicitPeerCandidates.count)"
      }
      return capabilities
    }
    #endif
    return [
      "peer_mapping_explicit_api_exported": "true",
      "peer_mapping_explicit_candidate_chat_count": "\(explicitPeerCandidates.count)",
      "local_private_runtime_exported": "false",
      "local_private_runtime_implemented": "false",
      "local_private_runtime_initialized": "false",
      "platform_runtime_initialized": "\(runtimeInitialized)",
    ]
  }

  #if canImport(MpSdk)
  private func makeSdkConfig(arguments: [String: Any]?, storagePath: String) -> SdkConfig {
    let apiEndpoint =
      (arguments?["apiEndpoint"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
      ?? "https://api.example.com"
    let configuredStoragePath =
      (arguments?["storagePath"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let cacheSizeLimit = UInt64((arguments?["cacheSizeLimit"] as? NSNumber)?.uint64Value ?? 100 * 1024 * 1024)
    let chunkSize = UInt32((arguments?["chunkSize"] as? NSNumber)?.uint32Value ?? 1024 * 1024)
    let enableAutoRetry = (arguments?["enableAutoRetry"] as? Bool) ?? true
    return SdkConfig(
      appId: 0,
      invokeLayer: 158,
      apiEndpoint: apiEndpoint.isEmpty ? "https://api.example.com" : apiEndpoint,
      storagePath: (configuredStoragePath?.isEmpty == false) ? configuredStoragePath : storagePath,
      cacheSizeLimit: cacheSizeLimit,
      chunkSize: chunkSize,
      enableAutoRetry: enableAutoRetry,
      maxConcurrentUploads: 2,
      maxConcurrentDownloads: 2,
      messagingServerUrl: nil,
      maxMessageHistorySize: 1000,
      reconnectMaxAttempts: 5,
      reconnectDelayMs: 1000,
      deviceName: "Flutter macOS",
      systemVersion: ProcessInfo.processInfo.operatingSystemVersionString,
      appVersion: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.1.0",
      deviceId: nil,
      refreshBeforeExpirySecs: 300,
      connectTimeoutSecs: 30,
      requestTimeoutSecs: 30,
      fileOperationTimeoutSecs: 60,
      authTimeoutSecs: 30,
      messagingTimeoutSecs: 30,
      debugLogging: true,
      enableMetrics: false,
      enableCrashReporting: false,
      preferredStorageBackend: .sqlite,
      fileTransportMode: .auto,
      storageEncryptionKeySize: 256,
      enableStorageCompression: false,
      maxRetryAttempts: 3,
      retryDelayMs: 1000,
      enableNetworkCaching: true,
      networkCacheSizeLimit: 10 * 1024 * 1024,
      verifySslCertificates: true,
      trustedCaCertificates: nil,
      enableCertificatePinning: false,
      legacySecretChatEnabled: false,
      allowPlaceholderRpcTransport: true
    )
  }
  #endif
}
