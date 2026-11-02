import 'dart:async';
import 'dart:io';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'library_loader.dart';

/// Flutter plugin implementation for Owl SDK
/// 
/// This class provides Flutter-specific functionality and integration
/// with the platform channels for additional native features.
class MpSdkPlugin {
  static const MethodChannel _channel = MethodChannel('mp_sdk');
  
  /// Check if running in Flutter environment
  static bool get isFlutterEnvironment => true;
  
  /// Get the platform version
  /// 
  /// Returns the operating system version string.
  static Future<String?> get platformVersion async {
    try {
      final String? version = await _channel.invokeMethod('getPlatformVersion');
      return version;
    } catch (e) {
      // Fallback to system information
      return '${Platform.operatingSystem} ${Platform.operatingSystemVersion}';
    }
  }
  
  /// Get SDK version
  /// 
  /// Returns the version of the Owl SDK.
  static Future<String> get sdkVersion async {
    try {
      final String? version = await _channel.invokeMethod('getSdkVersion');
      return version ?? LibraryLoader.getSdkVersion() ?? '0.1.0';
    } catch (e) {
      return LibraryLoader.getSdkVersion() ?? '0.1.0';
    }
  }
  
  /// Check if native library is loaded
  /// 
  /// Returns true if the native SDK library is successfully loaded.
  static Future<bool> get isNativeLibraryLoaded async {
    try {
      final bool? isLoaded = await _channel.invokeMethod('isNativeLibraryLoaded');
      return isLoaded ?? LibraryLoader.isLibraryLoaded();
    } catch (e) {
      return LibraryLoader.isLibraryLoaded();
    }
  }
  
  /// Get platform information
  /// 
  /// Returns a map containing platform-specific information.
  static Future<Map<String, dynamic>> getPlatformInfo() async {
    try {
      final Map<String, dynamic>? info = 
          await _channel.invokeMapMethod('getPlatformInfo');
      
      return info ?? {
        'platform': Platform.operatingSystem,
        'version': Platform.operatingSystemVersion,
        'isLibraryLoaded': LibraryLoader.isLibraryLoaded(),
        'isFlutterEnvironment': true,
      };
    } catch (e) {
      return {
        'platform': Platform.operatingSystem,
        'version': Platform.operatingSystemVersion,
        'isLibraryLoaded': LibraryLoader.isLibraryLoaded(),
        'isFlutterEnvironment': true,
        'error': e.toString(),
      };
    }
  }
  
  /// Get optimal storage path for SDK data
  /// 
  /// Returns a platform-appropriate directory path for storing SDK data.
  static Future<String> getStoragePath() async {
    try {
      final String? path = await _channel.invokeMethod('getStoragePath');
      return path ?? _getFallbackStoragePath();
    } catch (e) {
      return _getFallbackStoragePath();
    }
  }
  
  /// Check required permissions
  /// 
  /// Returns a map of permission names to their granted status.
  static Future<Map<String, bool>> checkPermissions() async {
    try {
      final Map<String, dynamic>? permissions = 
          await _channel.invokeMapMethod('checkPermissions');
      
      return permissions?.cast<String, bool>() ?? _getDefaultPermissions();
    } catch (e) {
      return _getDefaultPermissions();
    }
  }
  
  /// Get device capabilities
  /// 
  /// Returns a map of device capabilities and system information.
  static Future<Map<String, dynamic>> getDeviceCapabilities() async {
    try {
      final Map<String, dynamic>? capabilities = 
          await _channel.invokeMapMethod('getDeviceCapabilities');
      
      return capabilities ?? _getDefaultCapabilities();
    } catch (e) {
      return _getDefaultCapabilities();
    }
  }
  
  /// Initialize Flutter bindings
  /// 
  /// This should be called before using the SDK in a Flutter app.
  static void ensureInitialized() {
    try {
      WidgetsFlutterBinding.ensureInitialized();
    } catch (e) {
      // Fallback for non-widget environments
      WidgetsBinding.instance;
    }
  }
  
  /// Register method call handler
  /// 
  /// This allows the native side to call Dart methods.
  static void setMethodCallHandler(
    Future<dynamic> Function(MethodCall call)? handler,
  ) {
    _channel.setMethodCallHandler(handler);
  }
  
  /// Get fallback storage path when platform channel is not available
  static String _getFallbackStoragePath() {
    if (Platform.isAndroid) {
      return '/data/data/com.example.app/files/mp_sdk';
    } else if (Platform.isIOS) {
      return '/var/mobile/Containers/Data/Application/mp_sdk';
    } else if (Platform.isMacOS) {
      return '${Platform.environment['HOME']}/Library/Application Support/MpSdk';
    } else if (Platform.isWindows) {
      return '${Platform.environment['LOCALAPPDATA']}\\MpSdk';
    } else if (Platform.isLinux) {
      return '${Platform.environment['HOME']}/.local/share/mp_sdk';
    } else {
      return './mp_sdk';
    }
  }
  
  /// Get default permissions when platform channel is not available
  static Map<String, bool> _getDefaultPermissions() {
    return {
      'internet': true,
      'networkState': true,
      'fileAccess': true,
      'camera': false,
      'microphone': false,
    };
  }
  
  /// Get default capabilities when platform channel is not available
  static Map<String, dynamic> _getDefaultCapabilities() {
    return {
      'hasFileSystem': true,
      'hasNetwork': true,
      'hasDisplay': !Platform.environment.containsKey('CI'),
      'platform': Platform.operatingSystem,
      'isFlutterEnvironment': true,
    };
  }
}