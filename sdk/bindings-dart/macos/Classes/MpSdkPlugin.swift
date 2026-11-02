import Cocoa
import FlutterMacOS
import Foundation
import SystemConfiguration

/**
 * MpSdkPlugin for macOS
 * 
 * Flutter plugin for Owl SDK that provides authentication, file management,
 * and messaging capabilities on macOS platform.
 */
public class MpSdkPlugin: NSObject, FlutterPlugin {
  private static let sdkVersion = "0.1.0"
  private static var isNativeLibraryLoaded = false
  
  public static func register(with registrar: FlutterPluginRegistrar) {
    let channel = FlutterMethodChannel(name: "mp_sdk", binaryMessenger: registrar.messenger)
    let instance = MpSdkPlugin()
    registrar.addMethodCallDelegate(instance, channel: channel)
    
    // Initialize the plugin
    initializePlugin()
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "getPlatformVersion":
      let version = ProcessInfo.processInfo.operatingSystemVersionString
      result("macOS \(version)")
      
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
      // This is just for macOS-specific initialization and validation
      isNativeLibraryLoaded = true
      NSLog("MpSdkPlugin: Plugin initialized successfully on macOS")
    } catch {
      isNativeLibraryLoaded = false
      NSLog("MpSdkPlugin: Failed to initialize plugin: \(error)")
    }
  }
  
  /**
   * Get comprehensive platform information
   */
  private func getPlatformInfo() -> [String: Any] {
    let processInfo = ProcessInfo.processInfo
    let osVersion = processInfo.operatingSystemVersion
    
    var info: [String: Any] = [
      "platform": "macos",
      "version": processInfo.operatingSystemVersionString,
      "majorVersion": osVersion.majorVersion,
      "minorVersion": osVersion.minorVersion,
      "patchVersion": osVersion.patchVersion,
      "hostName": processInfo.hostName,
      "isLibraryLoaded": MpSdkPlugin.isNativeLibraryLoaded,
      "isFlutterEnvironment": true,
      "processorCount": processInfo.processorCount,
      "physicalMemory": processInfo.physicalMemory
    ]
    
    // Add hardware information
    if let hardwareInfo = getHardwareInfo() {
      info.merge(hardwareInfo) { (_, new) in new }
    }
    
    return info
  }
  
  /**
   * Get optimal storage path for the SDK
   */
  private func getOptimalStoragePath() -> String {
    do {
      // Use Application Support directory for app data
      let appSupportPath = try FileManager.default.url(
        for: .applicationSupportDirectory,
        in: .userDomainMask,
        appropriateFor: nil,
        create: true
      )
      
      let sdkPath = appSupportPath.appendingPathComponent("MpSdk")
      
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
    
    // Network access (generally available on macOS)
    permissions["internet"] = true
    permissions["networkState"] = hasNetworkAccess()
    
    // File system access (within app sandbox)
    permissions["fileAccess"] = true
    
    // Camera permission
    permissions["camera"] = checkCameraPermission()
    
    // Microphone permission
    permissions["microphone"] = checkMicrophonePermission()
    
    // Full disk access (for broader file system access)
    permissions["fullDiskAccess"] = checkFullDiskAccess()
    
    return permissions
  }
  
  /**
   * Get device capabilities relevant to SDK functionality
   */
  private func getDeviceCapabilities() -> [String: Any] {
    var capabilities: [String: Any] = [:]
    
    // Hardware capabilities
    capabilities["hasCamera"] = hasCamera()
    capabilities["hasMicrophone"] = hasMicrophone()
    capabilities["hasNetwork"] = hasNetworkAccess()
    
    // System capabilities
    capabilities["supportsNotifications"] = true
    capabilities["supportsBackgroundTasks"] = true
    
    // Memory and storage information
    let processInfo = ProcessInfo.processInfo
    capabilities["physicalMemory"] = processInfo.physicalMemory
    capabilities["processorCount"] = processInfo.processorCount
    
    if let storageInfo = getStorageInfo() {
      capabilities["totalStorage"] = storageInfo["total"]
      capabilities["availableStorage"] = storageInfo["available"]
    }
    
    // Hardware model information
    if let modelInfo = getModelInfo() {
      capabilities["modelIdentifier"] = modelInfo
    }
    
    return capabilities
  }
  
  /**
   * Get hardware information
   */
  private func getHardwareInfo() -> [String: Any]? {
    var info: [String: Any] = [:]
    
    // Get CPU information
    var size = 0
    sysctlbyname("hw.model", nil, &size, nil, 0)
    var model = [CChar](repeating: 0, count: size)
    sysctlbyname("hw.model", &model, &size, nil, 0)
    info["hwModel"] = String(cString: model)
    
    // Get CPU brand
    size = 0
    sysctlbyname("machdep.cpu.brand_string", nil, &size, nil, 0)
    var cpuBrand = [CChar](repeating: 0, count: size)
    sysctlbyname("machdep.cpu.brand_string", &cpuBrand, &size, nil, 0)
    info["cpuBrand"] = String(cString: cpuBrand)
    
    return info
  }
  
  /**
   * Check if network access is available
   */
  private func hasNetworkAccess() -> Bool {
    var zeroAddress = sockaddr_in()
    zeroAddress.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    zeroAddress.sin_family = sa_family_t(AF_INET)
    
    guard let defaultRouteReachability = withUnsafePointer(to: &zeroAddress, {
      $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
        SCNetworkReachabilityCreateWithAddress(nil, $0)
      }
    }) else {
      return false
    }
    
    var flags: SCNetworkReachabilityFlags = []
    if !SCNetworkReachabilityGetFlags(defaultRouteReachability, &flags) {
      return false
    }
    
    return flags.contains(.reachable) && !flags.contains(.connectionRequired)
  }
  
  /**
   * Check camera permission
   */
  private func checkCameraPermission() -> Bool {
    if #available(macOS 10.14, *) {
      let status = AVCaptureDevice.authorizationStatus(for: .video)
      return status == .authorized
    }
    return true // Pre-10.14 doesn't require explicit permission
  }
  
  /**
   * Check microphone permission
   */
  private func checkMicrophonePermission() -> Bool {
    if #available(macOS 10.14, *) {
      let status = AVCaptureDevice.authorizationStatus(for: .audio)
      return status == .authorized
    }
    return true // Pre-10.14 doesn't require explicit permission
  }
  
  /**
   * Check if app has full disk access
   */
  private func checkFullDiskAccess() -> Bool {
    // Try to access a protected directory
    let protectedPath = "/Library/Application Support/com.apple.TCC/"
    return FileManager.default.isReadableFile(atPath: protectedPath)
  }
  
  /**
   * Check if camera is available
   */
  private func hasCamera() -> Bool {
    return !AVCaptureDevice.devices(for: .video).isEmpty
  }
  
  /**
   * Check if microphone is available
   */
  private func hasMicrophone() -> Bool {
    return !AVCaptureDevice.devices(for: .audio).isEmpty
  }
  
  /**
   * Get storage information
   */
  private func getStorageInfo() -> [String: UInt64]? {
    do {
      let homeURL = FileManager.default.homeDirectoryForCurrentUser
      let resourceValues = try homeURL.resourceValues(forKeys: [
        .volumeTotalCapacityKey,
        .volumeAvailableCapacityKey
      ])
      
      if let totalCapacity = resourceValues.volumeTotalCapacity,
         let availableCapacity = resourceValues.volumeAvailableCapacity {
        return [
          "total": UInt64(totalCapacity),
          "available": UInt64(availableCapacity)
        ]
      }
    } catch {
      NSLog("MpSdkPlugin: Failed to get storage info: \(error)")
    }
    
    return nil
  }
  
  /**
   * Get model information
   */
  private func getModelInfo() -> String? {
    var size = 0
    sysctlbyname("hw.model", nil, &size, nil, 0)
    var model = [CChar](repeating: 0, count: size)
    sysctlbyname("hw.model", &model, &size, nil, 0)
    return String(cString: model)
  }
}

// Required imports
import AVFoundation