import Flutter
import UIKit
import Foundation
#if canImport(MpSdk)
import MpSdk
#endif

public class MpSdkFlutterPlugin: NSObject, FlutterPlugin {
  private var explicitPeerCandidates: [Int64: [Int64]] = [:]
  private var runtimeInitialized = false
  private var lifecycleUpdate: Any?
  #if canImport(MpSdk)
  private var sdkClient: SdkClient?
  #endif

  public static func register(with registrar: FlutterPluginRegistrar) {
    let channel = FlutterMethodChannel(name: "mp_sdk_flutter", binaryMessenger: registrar.messenger())
    let instance = MpSdkFlutterPlugin()
    registrar.addMethodCallDelegate(instance, channel: channel)
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "getPlatformVersion":
      result("iOS " + UIDevice.current.systemVersion)
      
    case "getPlatformInfo":
      let platformInfo: [String: Any] = [
        "platform": "ios",
        "sdkVersion": "0.1.0",
        "platformVersion": "iOS " + UIDevice.current.systemVersion,
        "isNativeLibraryLoaded": isNativeLibraryLoaded()
      ]
      result(platformInfo)
      
    case "getPlatformCapabilities":
      let capabilities: [String: Bool] = [
        "fileOperations": true,
        "messaging": true,
        "authentication": true,
        "backgroundProcessing": true,
        "notifications": true,
        "biometricAuth": isBiometricAuthAvailable(),
        "networkMonitoring": true,
        "storageEncryption": true,
        "p2pLanDiscoveryRuntime": runtimeInitialized
      ]
      result(capabilities)
      
    case "getDefaultStoragePath":
      let storagePath = getDefaultStoragePath()
      result(storagePath)
      
    case "isNativeLibraryLoaded":
      result(isNativeLibraryLoaded())

    case "initializePlatformRuntime":
      result(initializePlatformRuntime())
      
    case "initializePlatform":
      let arguments = call.arguments as? [String: Any]
      if #available(iOS 13.0, *) {
        enqueueLifecycleUpdate(action: "initialize", code: "INITIALIZATION_ERROR", result: result) {
          try await self.initializePlatform(arguments: arguments)
        }
      } else {
        do {
          _ = try preparePlatformStorage()
          result(nil)
        } catch {
          result(FlutterError(code: "INITIALIZATION_ERROR", message: error.localizedDescription, details: nil))
        }
      }
    case "cleanupPlatform":
      if #available(iOS 13.0, *) {
        enqueueLifecycleUpdate(action: "cleanup", code: "CLEANUP_ERROR", result: result) {
          await self.cleanupPlatform()
        }
      } else {
        explicitPeerCandidates.removeAll()
        result(nil)
      }
    case "configurePlatformOptimizations":
      do {
        try configurePlatformOptimizations()
        result(nil)
      } catch {
        // Platform optimizations are optional, so we don't fail here
        result(nil)
      }

    case "e2eeSetChatPeerMapping":
      guard let args = call.arguments as? [String: Any],
            let chatId = (args["chatId"] as? NSNumber)?.int64Value,
            let peerUserId = (args["peerUserId"] as? NSNumber)?.int64Value,
            chatId > 0,
            peerUserId > 0 else {
        result(FlutterError(code: "INVALID_INPUT",
                          message: "chatId and peerUserId must be positive",
                          details: nil))
        return
      }
      do {
        try e2eeSetChatPeerMapping(chatId: chatId, peerUserId: peerUserId)
        result(nil)
      } catch {
        result(FlutterError(code: "E2EE_RUNTIME_ERROR",
                          message: "Failed to set peer mapping: \(error.localizedDescription)",
                          details: nil))
      }

    case "e2eeSetChatPeerCandidates":
      guard let args = call.arguments as? [String: Any],
            let chatId = (args["chatId"] as? NSNumber)?.int64Value,
            let peerValues = args["peerUserIds"] as? [NSNumber],
            chatId > 0,
            !peerValues.isEmpty else {
        result(FlutterError(code: "INVALID_INPUT",
                          message: "chatId must be positive and peerUserIds non-empty",
                          details: nil))
        return
      }
      var dedup = Set<Int64>()
      let normalized = peerValues
        .map { $0.int64Value }
        .filter { $0 > 0 && dedup.insert($0).inserted }
      if normalized.isEmpty {
        result(FlutterError(code: "INVALID_INPUT",
                          message: "peerUserIds must contain positive IDs",
                          details: nil))
        return
      }
      do {
        try e2eeSetChatPeerCandidates(chatId: chatId, peerUserIds: normalized)
        result(nil)
      } catch {
        result(FlutterError(code: "E2EE_RUNTIME_ERROR",
                          message: "Failed to set peer candidates: \(error.localizedDescription)",
                          details: nil))
      }

    case "e2eeRuntimeCapabilities":
      do {
        result(try e2eeRuntimeCapabilities())
      } catch {
        result(FlutterError(code: "E2EE_RUNTIME_ERROR",
                          message: "Failed to get runtime capabilities: \(error.localizedDescription)",
                          details: nil))
      }
      
    default:
      result(FlutterMethodNotImplemented)
    }
  }
  
  private func isNativeLibraryLoaded() -> Bool {
    // On iOS, the native library is statically linked into the app
    // So we can assume it's always loaded if the app is running
    return true
  }
  
  private func isBiometricAuthAvailable() -> Bool {
    if #available(iOS 11.0, *) {
      return true // Face ID/Touch ID support
    } else {
      return false
    }
  }
  
  private func getDefaultStoragePath() -> String {
    let documentsPath = NSSearchPathForDirectoriesInDomains(.documentDirectory, .userDomainMask, true)[0]
    let sdkPath = (documentsPath as NSString).appendingPathComponent("mp_sdk")
    
    // Create directory if it doesn't exist
    let fileManager = FileManager.default
    if !fileManager.fileExists(atPath: sdkPath) {
      try? fileManager.createDirectory(atPath: sdkPath, withIntermediateDirectories: true, attributes: nil)
    }
    
    return sdkPath
  }
  
  /// Sequences startup and cleanup before replying to their method calls.
  @available(iOS 13.0, *)
  private func enqueueLifecycleUpdate(
    action: String,
    code: String,
    result: @escaping FlutterResult,
    operation: @escaping @MainActor () async throws -> Void
  ) {
    let previous = lifecycleUpdate as? Task<Void, Never>
    lifecycleUpdate = Task { @MainActor in
      await previous?.value
      do {
        try await operation()
        result(nil)
      } catch {
        result(FlutterError(code: code, message: "Failed to \(action) platform: \(error.localizedDescription)", details: nil))
      }
    }
  }

  /// Prepares the platform storage and runtime for the Dart SDK.
  private func preparePlatformStorage() throws -> String {
    let runtime = initializePlatformRuntime()
    if (runtime["initialized"] as? Bool) != true {
      throw NSError(
        domain: "MpSdkFlutterPlugin",
        code: 1,
        userInfo: [NSLocalizedDescriptionKey: runtime["error"] as? String ?? "iOS runtime initialization failed"]
      )
    }

    // Initialize iOS-specific resources
    // This could include setting up background app refresh, notifications, etc.
    
    // Ensure storage directory exists
    let storagePath = getDefaultStoragePath()
    let fileManager = FileManager.default
    if !fileManager.fileExists(atPath: storagePath) {
      try fileManager.createDirectory(atPath: storagePath, withIntermediateDirectories: true, attributes: nil)
    }
    
    // Set up file protection for the storage directory
    try fileManager.setAttributes([.protectionKey: FileProtectionType.complete], ofItemAtPath: storagePath)
    return storagePath
  }

  /// Awaits native SDK startup on operating systems with Swift concurrency.
  @available(iOS 13.0, *)
  private func initializePlatform(arguments: [String: Any]?) async throws {
    let storagePath = try preparePlatformStorage()
    #if canImport(MpSdk)
    if sdkClient == nil {
      let config = makeSdkConfig(arguments: arguments, storagePath: storagePath)
      let client = createClient(config: config)
      try await client.initialize()
      sdkClient = client
    }
    #endif
  }

  private func initializePlatformRuntime() -> [String: Any] {
    let info = Bundle.main.infoDictionary ?? [:]
    let localNetworkUsage = (info["NSLocalNetworkUsageDescription"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let services = info["NSBonjourServices"] as? [String] ?? []
    let hasLocalNetworkUsageDescription = !(localNetworkUsage?.isEmpty ?? true)
    let hasBonjourService = services.contains("_mp-p2p._udp")
    let missing = [
      hasLocalNetworkUsageDescription ? nil : "NSLocalNetworkUsageDescription",
      hasBonjourService ? nil : "NSBonjourServices=_mp-p2p._udp",
    ].compactMap { $0 }
    let alreadyInitialized = runtimeInitialized
    runtimeInitialized = true
    return [
      "platform": "ios",
      "initialized": true,
      "alreadyInitialized": alreadyInitialized,
      "nativeContextAvailable": true,
      "hasLocalNetworkUsageDescription": hasLocalNetworkUsageDescription,
      "hasBonjourService": hasBonjourService,
      "error": missing.isEmpty ? "" : "Missing \(missing.joined(separator: ", "))",
    ]
  }
  
  /// Waits for the native client to release its resources.
  @available(iOS 13.0, *)
  private func cleanupPlatform() async {
    // Cleanup iOS-specific resources
    // This could include clearing notifications, stopping background tasks, etc.
    #if canImport(MpSdk)
    if let client = sdkClient {
      sdkClient = nil
      try? await client.shutdown()
    }
    #endif
    explicitPeerCandidates.removeAll()
  }
  
  private func configurePlatformOptimizations() throws {
    // Configure iOS-specific optimizations
    // This could include:
    // - Setting up background app refresh
    // - Configuring network request caching
    // - Setting up keychain access
    
    // For now, this is a placeholder for future optimizations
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
    let configuredDeviceName =
      (arguments?["deviceName"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let deviceName = (configuredDeviceName?.isEmpty == false)
      ? configuredDeviceName!
      : defaultDeviceName()
    let configuredSystemVersion =
      (arguments?["systemVersion"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let systemVersion = (configuredSystemVersion?.isEmpty == false)
      ? configuredSystemVersion!
      : "iOS \(UIDevice.current.systemVersion)"
    let configuredAppVersion =
      (arguments?["appVersion"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let appVersion = (configuredAppVersion?.isEmpty == false)
      ? configuredAppVersion!
      : defaultAppVersion()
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
      deviceName: deviceName,
      systemVersion: systemVersion,
      appVersion: appVersion,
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
      fileTransferConnections: .init(maxConnectionsPerDevice: 4, idleTimeoutMs: 30_000, requestTimeoutMs: 300_000),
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

  private func defaultDeviceName() -> String {
    "\(UIDevice.current.name) \(UIDevice.current.model)"
  }

  private func defaultAppVersion() -> String {
    let bundle = Bundle.main
    let shortVersion =
      (bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let buildVersion =
      (bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let appVersion = [
      (shortVersion?.isEmpty == false) ? shortVersion! : "0.1.0",
      (buildVersion?.isEmpty == false) ? buildVersion! : nil
    ]
      .compactMap { $0 }
      .joined(separator: "+")
    return appVersion
  }
  #endif
}
