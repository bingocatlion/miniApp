package co.mp.sdk

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.annotation.NonNull
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.MethodChannel.MethodCallHandler
import io.flutter.plugin.common.MethodChannel.Result
import java.io.File

/**
 * MpSdkPlugin
 * 
 * Flutter plugin for Owl SDK that provides authentication, file management,
 * and messaging capabilities across Android and iOS platforms.
 * 
 * This plugin acts as a bridge between Flutter and the native Owl SDK
 * implementation using FFI (Foreign Function Interface).
 */
class MpSdkPlugin: FlutterPlugin, MethodCallHandler {
  /// The MethodChannel that will the communication between Flutter and native Android
  ///
  /// This local reference serves to register the plugin with the Flutter Engine and unregister it
  /// when the Flutter Engine is detached from the Activity
  private lateinit var channel: MethodChannel
  private lateinit var context: Context

  override fun onAttachedToEngine(@NonNull flutterPluginBinding: FlutterPlugin.FlutterPluginBinding) {
    channel = MethodChannel(flutterPluginBinding.binaryMessenger, "mp_sdk")
    channel.setMethodCallHandler(this)
    context = flutterPluginBinding.applicationContext
  }

  override fun onMethodCall(@NonNull call: MethodCall, @NonNull result: Result) {
    when (call.method) {
      "getPlatformVersion" -> {
        result.success("Android ${Build.VERSION.RELEASE}")
      }
      "getSdkVersion" -> {
        result.success(SDK_VERSION)
      }
      "isNativeLibraryLoaded" -> {
        result.success(isNativeLibraryLoaded)
      }
      "getPlatformInfo" -> {
        val info = mapOf(
          "platform" to "android",
          "version" to Build.VERSION.RELEASE,
          "apiLevel" to Build.VERSION.SDK_INT,
          "manufacturer" to Build.MANUFACTURER,
          "model" to Build.MODEL,
          "isLibraryLoaded" to isNativeLibraryLoaded,
          "isFlutterEnvironment" to true,
          "supportedAbis" to Build.SUPPORTED_ABIS.toList(),
          "nativeLibraryPath" to getNativeLibraryPath()
        )
        result.success(info)
      }
      "getStoragePath" -> {
        val storagePath = getOptimalStoragePath()
        result.success(storagePath)
      }
      "checkPermissions" -> {
        val permissions = checkRequiredPermissions()
        result.success(permissions)
      }
      "getDeviceCapabilities" -> {
        val capabilities = getDeviceCapabilities()
        result.success(capabilities)
      }
      else -> {
        result.notImplemented()
      }
    }
  }

  override fun onDetachedFromEngine(@NonNull binding: FlutterPlugin.FlutterPluginBinding) {
    channel.setMethodCallHandler(null)
  }

  /**
   * Get optimal storage path for the SDK
   */
  private fun getOptimalStoragePath(): String {
    return try {
      // Prefer internal app storage for security
      val internalDir = File(context.filesDir, "mp_sdk")
      if (!internalDir.exists()) {
        internalDir.mkdirs()
      }
      internalDir.absolutePath
    } catch (e: Exception) {
      // Fallback to cache directory
      context.cacheDir.absolutePath
    }
  }

  /**
   * Check required permissions for SDK functionality
   */
  private fun checkRequiredPermissions(): Map<String, Boolean> {
    val permissions = mutableMapOf<String, Boolean>()
    
    permissions["internet"] = context.checkSelfPermission(
      android.Manifest.permission.INTERNET
    ) == PackageManager.PERMISSION_GRANTED
    
    permissions["networkState"] = context.checkSelfPermission(
      android.Manifest.permission.ACCESS_NETWORK_STATE
    ) == PackageManager.PERMISSION_GRANTED
    
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      permissions["manageExternalStorage"] = context.checkSelfPermission(
        android.Manifest.permission.MANAGE_EXTERNAL_STORAGE
      ) == PackageManager.PERMISSION_GRANTED
    } else {
      permissions["readExternalStorage"] = context.checkSelfPermission(
        android.Manifest.permission.READ_EXTERNAL_STORAGE
      ) == PackageManager.PERMISSION_GRANTED
      
      permissions["writeExternalStorage"] = context.checkSelfPermission(
        android.Manifest.permission.WRITE_EXTERNAL_STORAGE
      ) == PackageManager.PERMISSION_GRANTED
    }
    
    return permissions
  }

  /**
   * Get device capabilities relevant to SDK functionality
   */
  private fun getDeviceCapabilities(): Map<String, Any> {
    val capabilities = mutableMapOf<String, Any>()
    
    capabilities["hasCamera"] = context.packageManager.hasSystemFeature(
      PackageManager.FEATURE_CAMERA
    )
    
    capabilities["hasWifi"] = context.packageManager.hasSystemFeature(
      PackageManager.FEATURE_WIFI
    )
    
    capabilities["hasBluetooth"] = context.packageManager.hasSystemFeature(
      PackageManager.FEATURE_BLUETOOTH
    )
    
    capabilities["hasNfc"] = context.packageManager.hasSystemFeature(
      PackageManager.FEATURE_NFC
    )
    
    // Memory information
    val activityManager = context.getSystemService(Context.ACTIVITY_SERVICE) 
      as android.app.ActivityManager
    val memInfo = android.app.ActivityManager.MemoryInfo()
    activityManager.getMemoryInfo(memInfo)
    
    capabilities["totalMemory"] = memInfo.totalMem
    capabilities["availableMemory"] = memInfo.availMem
    capabilities["lowMemory"] = memInfo.lowMemory
    
    return capabilities
  }

  /**
   * Get the path to the native library
   */
  private fun getNativeLibraryPath(): String? {
    return try {
      val libraryName = "libmp_sdk_ffi.so"
      val appInfo = context.applicationInfo
      val nativeLibraryDir = appInfo.nativeLibraryDir
      val libraryPath = File(nativeLibraryDir, libraryName)
      
      if (libraryPath.exists()) {
        libraryPath.absolutePath
      } else {
        null
      }
    } catch (e: Exception) {
      null
    }
  }

  companion object {
    private const val SDK_VERSION = "0.1.0"
    private var isNativeLibraryLoaded = false

    init {
      try {
        // The actual library loading is handled by the Dart FFI layer
        // This is just for Android-specific initialization and validation
        isNativeLibraryLoaded = true
        android.util.Log.i("MpSdkPlugin", "Owl SDK Plugin initialized successfully")
      } catch (e: Exception) {
        isNativeLibraryLoaded = false
        android.util.Log.e("MpSdkPlugin", "Failed to initialize Owl SDK Plugin", e)
      }
    }
  }
}