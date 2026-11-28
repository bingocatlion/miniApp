package co.mp.sdk.flutter

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import co.mp.sdk.FileTransferConnectionConfig
import co.mp.sdk.FileTransportMode
import co.mp.sdk.SdkClient
import co.mp.sdk.SdkConfig
import co.mp.sdk.SdkException
import co.mp.sdk.StorageBackendType
import co.mp.sdk.MpAndroidRuntime
import co.mp.sdk.createClient
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

class MpSdkFlutterPlugin : FlutterPlugin, MethodChannel.MethodCallHandler {
  private lateinit var channel: MethodChannel
  private lateinit var context: Context
  private val explicitPeerCandidates: MutableMap<Long, List<Long>> = mutableMapOf()
  private var sdkClient: SdkClient? = null
  private val lifecycleScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
  private val lifecycleMutex = Mutex()
  private var runtimeInitialized = false

  override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
    context = binding.applicationContext
    channel = MethodChannel(binding.binaryMessenger, "mp_sdk_flutter")
    channel.setMethodCallHandler(this)
  }

  override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
    when (call.method) {
      "getPlatformVersion" -> result.success("Android ${Build.VERSION.RELEASE}")
      "getPlatformInfo" -> result.success(getPlatformInfo())
      "getPlatformCapabilities" -> result.success(getPlatformCapabilities())
      "getDefaultStoragePath" -> result.success(getDefaultStoragePath())
      "isNativeLibraryLoaded" -> result.success(isNativeLibraryLoaded())
      "initializePlatformRuntime" -> {
        try {
          result.success(initializePlatformRuntime())
        } catch (e: Exception) {
          result.error("RUNTIME_INITIALIZATION_ERROR", "Failed to initialize Android runtime: ${e.message}", null)
        }
      }
      "initializePlatform" -> lifecycleScope.launch {
        try {
          lifecycleMutex.withLock { initializePlatform(call.arguments as? Map<*, *>) }
          result.success(null)
        } catch (e: Exception) {
          result.error("INITIALIZATION_ERROR", "Failed to initialize platform: ${e.message}", null)
        }
      }
      "cleanupPlatform" -> lifecycleScope.launch {
        try {
          lifecycleMutex.withLock { cleanupPlatform() }
          result.success(null)
        } catch (e: Exception) {
          result.error("CLEANUP_ERROR", "Failed to cleanup platform: ${e.message}", null)
        }
      }
      "configurePlatformOptimizations" -> result.success(null)
      "e2eeSetChatPeerMapping" -> {
        val chatId = (call.argument<Number>("chatId")?.toLong() ?: 0L)
        val peerUserId = (call.argument<Number>("peerUserId")?.toLong() ?: 0L)
        if (chatId <= 0L || peerUserId <= 0L) {
          result.error("INVALID_INPUT", "chatId and peerUserId must be positive", null)
          return
        }
        try {
          e2eeSetChatPeerMapping(chatId, peerUserId)
          result.success(null)
        } catch (e: Exception) {
          result.error("E2EE_RUNTIME_ERROR", "Failed to set peer mapping: ${e.message}", null)
        }
      }
      "e2eeSetChatPeerCandidates" -> {
        val chatId = (call.argument<Number>("chatId")?.toLong() ?: 0L)
        val peers = call.argument<List<Number>>("peerUserIds")
        if (chatId <= 0L || peers.isNullOrEmpty()) {
          result.error("INVALID_INPUT", "chatId must be positive and peerUserIds non-empty", null)
          return
        }
        val normalized = peers.map { it.toLong() }.filter { it > 0L }.distinct()
        if (normalized.isEmpty()) {
          result.error("INVALID_INPUT", "peerUserIds must contain positive IDs", null)
          return
        }
        try {
          e2eeSetChatPeerCandidates(chatId, normalized)
          result.success(null)
        } catch (e: Exception) {
          result.error("E2EE_RUNTIME_ERROR", "Failed to set peer candidates: ${e.message}", null)
        }
      }
      "e2eeRuntimeCapabilities" -> {
        try {
          result.success(e2eeRuntimeCapabilities())
        } catch (e: Exception) {
          result.error("E2EE_RUNTIME_ERROR", "Failed to get runtime capabilities: ${e.message}", null)
        }
      }
      else -> result.notImplemented()
    }
  }

  override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
    channel.setMethodCallHandler(null)
    cleanupPlatformSilently()
  }

  private fun getPlatformInfo(): Map<String, Any> {
    return mapOf(
      "platform" to "android",
      "sdkVersion" to "0.1.0",
      "platformVersion" to ("Android " + Build.VERSION.RELEASE),
      "isNativeLibraryLoaded" to isNativeLibraryLoaded(),
      "manufacturer" to Build.MANUFACTURER,
      "model" to Build.MODEL,
      "apiLevel" to Build.VERSION.SDK_INT
    )
  }

  private fun getPlatformCapabilities(): Map<String, Boolean> {
    return mapOf(
      "fileOperations" to true,
      "messaging" to true,
      "authentication" to true,
      "backgroundProcessing" to true,
      "notifications" to true,
      "biometricAuth" to isBiometricAuthAvailable(),
      "networkMonitoring" to true,
      "storageEncryption" to true,
      "p2pLanDiscoveryRuntime" to runtimeInitialized
    )
  }

  private fun getDefaultStoragePath(): String {
    val dir = File(context.filesDir, "mp_sdk")
    if (!dir.exists()) {
      dir.mkdirs()
    }
    return dir.absolutePath
  }

  /** Prepares storage and starts the native client in call order. */
  private suspend fun initializePlatform(arguments: Map<*, *>?) {
    val runtimeStatus = initializePlatformRuntime()
    if (runtimeStatus["initialized"] != true) {
      throw IllegalStateException(runtimeStatus["error"]?.toString() ?: "Android runtime initialization failed")
    }

    val storagePath = getDefaultStoragePath()
    val storageDir = File(storagePath)
    if (!storageDir.exists()) {
      storageDir.mkdirs()
    }

    if (sdkClient == null) {
      val config = makeSdkConfig(arguments, storagePath)
      val client = createClient(config)
      try {
        client.initialize()
        sdkClient = client
      } catch (error: Throwable) {
        client.destroy()
        throw error
      }
    }
  }

  /** Waits for native shutdown before releasing the client. */
  private suspend fun cleanupPlatform() {
    val client = sdkClient
    sdkClient = null
    if (client != null) {
      try {
        client.shutdown()
      } catch (_: SdkException) {
        // Ignore shutdown errors during cleanup.
      } finally {
        client.destroy()
      }
    }
    explicitPeerCandidates.clear()
  }

  private fun initializePlatformRuntime(): Map<String, Any?> {
    val status = MpAndroidRuntime.initialize(context)
    runtimeInitialized = status.initialized
    return mapOf(
      "platform" to "android",
      "initialized" to status.initialized,
      "alreadyInitialized" to status.alreadyInitialized,
      "nativeContextAvailable" to status.initialized,
      "error" to status.error,
    )
  }

  private fun cleanupPlatformSilently() {
    lifecycleScope.launch {
      try {
        lifecycleMutex.withLock { cleanupPlatform() }
      } catch (_: Exception) {
        // Ignore detach cleanup errors.
      }
    }
  }

  private fun e2eeSetChatPeerMapping(chatId: Long, peerUserId: Long) {
    val client = sdkClient
    if (client != null) {
      client.e2eeSetChatPeerMapping(chatId, peerUserId)
      explicitPeerCandidates[chatId] = listOf(peerUserId)
      return
    }
    explicitPeerCandidates[chatId] = listOf(peerUserId)
  }

  private fun e2eeSetChatPeerCandidates(chatId: Long, peerUserIds: List<Long>) {
    val client = sdkClient
    if (client != null) {
      client.e2eeSetChatPeerCandidates(chatId, peerUserIds)
      explicitPeerCandidates[chatId] = peerUserIds
      return
    }
    explicitPeerCandidates[chatId] = peerUserIds
  }

  private fun e2eeRuntimeCapabilities(): Map<String, String> {
    val client = sdkClient
    if (client != null) {
      val capabilities = client.e2eeRuntimeCapabilities().toMutableMap()
      capabilities["peer_mapping_explicit_api_exported"] = "true"
      capabilities.putIfAbsent(
        "peer_mapping_explicit_candidate_chat_count",
        explicitPeerCandidates.size.toString()
      )
      return capabilities
    }
    return mapOf(
      "peer_mapping_explicit_api_exported" to "true",
      "peer_mapping_explicit_candidate_chat_count" to explicitPeerCandidates.size.toString(),
      "local_private_runtime_exported" to "false",
      "local_private_runtime_implemented" to "false",
      "local_private_runtime_initialized" to runtimeInitialized.toString(),
      "platform_runtime_initialized" to runtimeInitialized.toString()
    )
  }

  private fun makeSdkConfig(arguments: Map<*, *>?, defaultStoragePath: String): SdkConfig {
    val apiEndpoint = (arguments?.get("apiEndpoint") as? String)
      ?.trim()
      ?.takeIf { it.isNotEmpty() }
      ?: "https://api.example.com"
    val storagePath = (arguments?.get("storagePath") as? String)
      ?.trim()
      ?.takeIf { it.isNotEmpty() }
      ?: defaultStoragePath
    val cacheSizeLimit = (arguments?.get("cacheSizeLimit") as? Number)
      ?.toLong()
      ?.takeIf { it > 0L }
      ?: (100L * 1024L * 1024L)
    val chunkSize = (arguments?.get("chunkSize") as? Number)
      ?.toInt()
      ?.takeIf { it > 0 }
      ?: (1024 * 1024)
    val enableAutoRetry = (arguments?.get("enableAutoRetry") as? Boolean) ?: true
    val deviceName = (arguments?.get("deviceName") as? String)
      ?.trim()
      ?.takeIf { it.isNotEmpty() }
      ?: defaultDeviceName()
    val systemVersion = (arguments?.get("systemVersion") as? String)
      ?.trim()
      ?.takeIf { it.isNotEmpty() }
      ?: "Android ${Build.VERSION.RELEASE}"
    val appVersion = (arguments?.get("appVersion") as? String)
      ?.trim()
      ?.takeIf { it.isNotEmpty() }
      ?: defaultAppVersion()

    return SdkConfig(
      appId = 0L,
      invokeLayer = 158,
      apiEndpoint = apiEndpoint,
      storagePath = storagePath,
      cacheSizeLimit = cacheSizeLimit.toULong(),
      chunkSize = chunkSize.toUInt(),
      enableAutoRetry = enableAutoRetry,
      maxConcurrentUploads = 2u,
      maxConcurrentDownloads = 2u,
      messagingServerUrl = null,
      maxMessageHistorySize = 1000u,
      reconnectMaxAttempts = 5u,
      reconnectDelayMs = 1000uL,
      deviceName = deviceName,
      systemVersion = systemVersion,
      appVersion = appVersion,
      deviceId = null,
      refreshBeforeExpirySecs = 300L,
      connectTimeoutSecs = 30uL,
      requestTimeoutSecs = 30uL,
      fileOperationTimeoutSecs = 60uL,
      authTimeoutSecs = 30uL,
      messagingTimeoutSecs = 30uL,
      debugLogging = true,
      enableMetrics = false,
      enableCrashReporting = false,
      preferredStorageBackend = StorageBackendType.SQLITE,
      fileTransportMode = FileTransportMode.AUTO,
      fileTransferConnections = FileTransferConnectionConfig(4u, 30_000uL, 300_000uL),
      storageEncryptionKeySize = 256uL,
      enableStorageCompression = false,
      maxRetryAttempts = 3u,
      retryDelayMs = 1000uL,
      enableNetworkCaching = true,
      networkCacheSizeLimit = 10uL * 1024uL * 1024uL,
      verifySslCertificates = true,
      trustedCaCertificates = null,
      enableCertificatePinning = false,
      legacySecretChatEnabled = false,
      allowPlaceholderRpcTransport = true,
    )
  }

  private fun isNativeLibraryLoaded(): Boolean {
    val libraryPath = File(context.applicationInfo.nativeLibraryDir, "libmp_sdk_ffi.so")
    return libraryPath.exists()
  }

  private fun defaultDeviceName(): String =
    listOf(Build.MANUFACTURER, Build.MODEL)
      .filter { it.isNotBlank() }
      .joinToString(" ")
      .ifBlank { "Flutter Android" }

  private fun defaultAppVersion(): String =
    runCatching {
      val packageInfo = context.packageManager.getPackageInfo(context.packageName, 0)
      val versionName = packageInfo.versionName?.takeIf { it.isNotBlank() } ?: "0.1.0"
      val versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
        packageInfo.longVersionCode.toString()
      } else {
        @Suppress("DEPRECATION")
        packageInfo.versionCode.toString()
      }
      "$versionName+$versionCode"
    }.getOrDefault("0.1.0")

  private fun isBiometricAuthAvailable(): Boolean {
    val pm = context.packageManager
    return pm.hasSystemFeature(PackageManager.FEATURE_FINGERPRINT) ||
      pm.hasSystemFeature("android.hardware.biometrics.face") ||
      pm.hasSystemFeature("android.hardware.biometrics.iris")
  }
}
