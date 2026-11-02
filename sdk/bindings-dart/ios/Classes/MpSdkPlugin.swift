import Flutter
import UIKit
import Foundation

/**
 * MpSdkPlugin
 * 
 * Flutter plugin for Owl SDK that provides authentication, file management,
 * and messaging capabilities across Android and iOS platforms.
 * 
 * This plugin acts as a bridge between Flutter and the native Owl SDK
 * implementation using FFI (Foreign Function Interface).
 */
public class MpSdkPlugin: NSObject, FlutterPlugin {
  private static let sdkVersion = "0.1.0"
  private static var isNativeLibraryLoaded = false
  
  public static func register(with registrar: FlutterPluginRegistrar) {
    let channel = FlutterMethodChannel(name: "mp_sdk", binaryMessenger: registrar.messenger())
    let instance = MpSdkPlugin()
    registrar.addMethodCallDelegate(instance, channel: channel)
    
    // Initialize the plugin
    initializePlugin()
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "getPlatformVersion":
      result("iOS " + UIDevice.current.systemVersion)
      
    case "getSdkVersion":
      result(MpSdkPlugin.sdkVersion)
      
    case "isNativeLibraryLoaded":
      result(MpSdkPlugin.isNativeLibraryLoaded)
      
    case "getPlatformInfo":
      let info = getPlatformInfo()
      result(info)
      
    case "getStoragePath":
      let storagePath = getOptimalStoragePath()
      result(storagePath)
      
    case "checkPermissions":
      let permissions = checkRequiredPermissions()
      result(permissions)
      
    case "getDeviceCapabilities":
      let capabilities = getDeviceCapabilities()
      result(capabilities)
      
    default:
      result(FlutterMethodNotImplemented)
    }
  }
  
  /**
   * Initialize the plugin
   */
  private static func initializePlugin() {
    do {
      // The actual library loading is handled by the Dart FFI layer
      // This is just for iOS-specific initialization and validation
      isNativeLibraryLoaded = true
      NSLog("MpSdkPlugin: Plugin initialized successfully")
    } catch {
      isNativeLibraryLoaded = false
      NSLog("MpSdkPlugin: Failed to initialize plugin: \(error)")
    }
  }
  
  /**
   * Get comprehensive platform information
   */
  private func getPlatformInfo() -> [String: Any] {
    let device = UIDevice.current
    let processInfo = ProcessInfo.processInfo
    
    var info: [String: Any] = [
      "platform": "ios",
      "version": device.systemVersion,
      "model": device.model,
      "name": device.name,
      "systemName": device.systemName,
      "isLibraryLoaded": MpSdkPlugin.isNativeLibraryLoaded,
      "isFlutterEnvironment": true,
      "processorCount": processInfo.processorCount,
      "physicalMemory": processInfo.physicalMemory
    ]
    
    // Add device-specific information
    if let modelIdentifier = getDeviceModelIdentifier() {
      info["modelIdentifier"] = modelIdentifier
    }
    
    // Add iOS-specific capabilities
    info["idiom"] = device.userInterfaceIdiom.rawValue
    
    return info
  }
  
  /**
   * Get optimal storage path for the SDK
   */
  private func getOptimalStoragePath() -> String {
    do {
      // Prefer Documents directory for user data
      let documentsPath = try FileManager.default.url(
        for: .documentDirectory,
        in: .userDomainMask,
        appropriateFor: nil,
        create: true
      )
      
      let sdkPath = documentsPath.appendingPathComponent("mp_sdk")
      
      // Create directory if it doesn't exist
      try FileManager.default.createDirectory(
        at: sdkPath,
        withIntermediateDirectories: true,
        attributes: nil
      )
      
      return sdkPath.path
    } catch {
      // Fallback to temporary directory
      return NSTemporaryDirectory()
    }
  }
  
  /**
   * Check required permissions and capabilities
   */
  private func checkRequiredPermissions() -> [String: Bool] {
    var permissions: [String: Bool] = [:]
    
    // Network reachability (always available on iOS)
    permissions["internet"] = true
    permissions["networkState"] = true
    
    // Camera permission
    let cameraStatus = AVCaptureDevice.authorizationStatus(for: .video)
    permissions["camera"] = cameraStatus == .authorized
    
    // Photo library permission
    let photoStatus = PHPhotoLibrary.authorizationStatus()
    permissions["photoLibrary"] = photoStatus == .authorized
    
    // File access (generally available within app sandbox)
    permissions["fileAccess"] = true
    
    return permissions
  }
  
  /**
   * Get device capabilities relevant to SDK functionality
   */
  private func getDeviceCapabilities() -> [String: Any] {
    var capabilities: [String: Any] = [:]
    
    // Camera capabilities
    capabilities["hasCamera"] = UIImagePickerController.isSourceTypeAvailable(.camera)
    capabilities["hasFrontCamera"] = UIImagePickerController.isCameraDeviceAvailable(.front)
    capabilities["hasRearCamera"] = UIImagePickerController.isCameraDeviceAvailable(.rear)
    
    // Network capabilities
    capabilities["hasWifi"] = true // iOS devices always have WiFi capability
    capabilities["hasCellular"] = hasCellularCapability()
    
    // Hardware capabilities
    capabilities["hasBiometrics"] = hasBiometricCapability()
    capabilities["hasNfc"] = hasNFCCapability()
    
    // Memory information
    let processInfo = ProcessInfo.processInfo
    capabilities["physicalMemory"] = processInfo.physicalMemory
    capabilities["processorCount"] = processInfo.processorCount
    
    // Storage information
    if let storageInfo = getStorageInfo() {
      capabilities["totalStorage"] = storageInfo["total"]
      capabilities["availableStorage"] = storageInfo["available"]
    }
    
    return capabilities
  }
  
  /**
   * Get device model identifier
   */
  private func getDeviceModelIdentifier() -> String? {
    var systemInfo = utsname()
    uname(&systemInfo)
    let machineMirror = Mirror(reflecting: systemInfo.machine)
    let identifier = machineMirror.children.reduce("") { identifier, element in
      guard let value = element.value as? Int8, value != 0 else { return identifier }
      return identifier + String(UnicodeScalar(UInt8(value)))
    }
    return identifier.isEmpty ? nil : identifier
  }
  
  /**
   * Check if device has cellular capability
   */
  private func hasCellularCapability() -> Bool {
    let networkInfo = CTTelephonyNetworkInfo()
    return networkInfo.serviceSubscriberCellularProviders?.isEmpty == false
  }
  
  /**
   * Check if device has biometric capability
   */
  private func hasBiometricCapability() -> Bool {
    let context = LAContext()
    var error: NSError?
    return context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
  }
  
  /**
   * Check if device has NFC capability
   */
  private func hasNFCCapability() -> Bool {
    if #available(iOS 11.0, *) {
      return NFCNDEFReaderSession.readingAvailable
    }
    return false
  }
  
  /**
   * Get storage information
   */
  private func getStorageInfo() -> [String: UInt64]? {
    do {
      let systemAttributes = try FileManager.default.attributesOfFileSystem(forPath: NSHomeDirectory())
      
      let totalSpace = systemAttributes[.systemSize] as? UInt64
      let freeSpace = systemAttributes[.systemFreeSize] as? UInt64
      
      if let total = totalSpace, let free = freeSpace {
        return [
          "total": total,
          "available": free
        ]
      }
    } catch {
      NSLog("MpSdkPlugin: Failed to get storage info: \(error)")
    }
    
    return nil
  }
}

// Required imports for additional functionality
import AVFoundation
import Photos
import CoreTelephony
import LocalAuthentication
import CoreNFC
