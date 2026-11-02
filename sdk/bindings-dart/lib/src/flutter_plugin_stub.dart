/// Non-Flutter plugin shim.
/// 
/// This provides a minimal implementation of the Flutter plugin
/// functionality for use in pure Dart environments. It is not a mock SDK
/// backend and must not be used to infer native SDK readiness.
class MpSdkPlugin {
  /// Check if running in Flutter environment
  static bool get isFlutterEnvironment => false;
  
  /// Get the platform version (stub implementation)
  static Future<String?> get platformVersion async {
    return 'Non-Flutter Environment';
  }
  
  /// Get SDK version
  static Future<String> get sdkVersion async {
    return '0.1.0';
  }
  
  /// Check if native library is loaded
  static Future<bool> get isNativeLibraryLoaded async {
    return false;
  }
  
  /// Get platform information
  static Future<Map<String, dynamic>> getPlatformInfo() async {
    return {
      'platform': 'dart',
      'isLibraryLoaded': false,
      'isFlutterEnvironment': false,
    };
  }
}
