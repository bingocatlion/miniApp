/// Flutter plugin implementation for the Owl SDK
library mp_sdk_flutter.flutter_plugin;

import 'dart:async';
import 'dart:io';
import 'package:flutter/services.dart' as flutter_services;
import 'types.dart';
import 'exceptions.dart';
import 'library_loader.dart';

/// Flutter plugin for Owl SDK
class MpSdkFlutterPlugin {
  static const flutter_services.MethodChannel _channel =
      flutter_services.MethodChannel('mp_sdk_flutter');
  static bool _isInitialized = false;

  /// Initialize the plugin
  static Future<void> initialize() async {
    if (_isInitialized) {
      return;
    }

    try {
      // Load the native library
      await LibraryLoader.loadLibrary();

      // Set up method call handler
      _channel.setMethodCallHandler(_handleMethodCall);

      _isInitialized = true;
    } catch (e) {
      throw InitializationException('Failed to initialize Flutter plugin: $e',
          cause: e);
    }
  }

  /// Get platform version
  static Future<String> get platformVersion async {
    try {
      final version = await _channel.invokeMethod<String>('getPlatformVersion');
      return version ?? Platform.operatingSystem;
    } on flutter_services.PlatformException {
      return Platform.operatingSystem;
    }
  }

  /// Check if native library is loaded
  static Future<bool> get isNativeLibraryLoaded async {
    try {
      return LibraryLoader.isLoaded;
    } catch (e) {
      return false;
    }
  }

  /// Get platform information
  static Future<PlatformInfo> getPlatformInfo() async {
    try {
      final result =
          await _channel.invokeMethod<Map<Object?, Object?>>('getPlatformInfo');

      if (result != null) {
        return PlatformInfo.fromMap(Map<String, dynamic>.from(result));
      } else {
        // Fallback to local information
        return PlatformInfo(
          platform: Platform.operatingSystem,
          sdkVersion: '0.1.0',
          platformVersion: Platform.operatingSystemVersion,
          isNativeLibraryLoaded: LibraryLoader.isLoaded,
        );
      }
    } on flutter_services.PlatformException {
      // Fallback to local information
      return PlatformInfo(
        platform: Platform.operatingSystem,
        sdkVersion: '0.1.0',
        platformVersion: Platform.operatingSystemVersion,
        isNativeLibraryLoaded: LibraryLoader.isLoaded,
      );
    }
  }

  /// Get platform capabilities
  static Future<Map<String, bool>> getPlatformCapabilities() async {
    try {
      final result = await _channel
          .invokeMethod<Map<Object?, Object?>>('getPlatformCapabilities');

      if (result != null) {
        return Map<String, bool>.from(result);
      } else {
        return _getDefaultCapabilities();
      }
    } on flutter_services.PlatformException {
      return _getDefaultCapabilities();
    }
  }

  /// Get default storage path
  static Future<String> getDefaultStoragePath() async {
    try {
      final path = await _channel.invokeMethod<String>('getDefaultStoragePath');
      return path ?? _getFallbackStoragePath();
    } on flutter_services.PlatformException {
      return _getFallbackStoragePath();
    }
  }

  /// Configure platform optimizations
  static Future<void> configurePlatformOptimizations() async {
    try {
      await _channel.invokeMethod<void>('configurePlatformOptimizations');
    } on PlatformException catch (e) {
      // Platform optimizations are optional
      print(
          'Warning: Failed to configure platform optimizations: ${e.message}');
    }
  }

  /// Handle method calls from native platforms
  static Future<dynamic> _handleMethodCall(
      flutter_services.MethodCall call) async {
    switch (call.method) {
      case 'getPlatformVersion':
        return Platform.operatingSystemVersion;

      case 'getPlatformInfo':
        return {
          'platform': Platform.operatingSystem,
          'sdkVersion': '0.1.0',
          'platformVersion': Platform.operatingSystemVersion,
          'isNativeLibraryLoaded': LibraryLoader.isLoaded,
        };

      case 'getPlatformCapabilities':
        return _getDefaultCapabilities();

      case 'getDefaultStoragePath':
        return _getFallbackStoragePath();

      case 'isNativeLibraryLoaded':
        return LibraryLoader.isLoaded;

      case 'initializePlatform':
        // Platform-specific initialization
        return null;

      case 'cleanupPlatform':
        // Platform-specific cleanup
        return null;

      case 'configurePlatformOptimizations':
        // Platform-specific optimizations
        return null;

      default:
        throw flutter_services.PlatformException(
          code: 'UNIMPLEMENTED',
          message: 'Method ${call.method} not implemented',
        );
    }
  }

  /// Get default capabilities
  static Map<String, bool> _getDefaultCapabilities() {
    return {
      'fileOperations': true,
      'messaging': true,
      'authentication': true,
      'backgroundProcessing': Platform.isAndroid || Platform.isIOS,
      'notifications': Platform.isAndroid || Platform.isIOS,
      'biometricAuth': Platform.isAndroid || Platform.isIOS,
      'networkMonitoring': true,
      'storageEncryption': true,
    };
  }

  /// Get fallback storage path
  static String _getFallbackStoragePath() {
    if (Platform.isAndroid) {
      return '/data/data/com.example.app/files/mp_sdk';
    } else if (Platform.isIOS) {
      return 'Documents/mp_sdk';
    } else if (Platform.isMacOS) {
      final home = Platform.environment['HOME'] ?? '';
      return '$home/Library/Application Support/MpSdk';
    } else if (Platform.isWindows) {
      final appData = Platform.environment['APPDATA'] ?? '';
      return '$appData\\MpSdk';
    } else if (Platform.isLinux) {
      final home = Platform.environment['HOME'] ?? '';
      return '$home/.local/share/mp_sdk';
    } else {
      return './mp_sdk_storage';
    }
  }

  /// Check if the plugin is initialized
  static bool get isInitialized => _isInitialized;

  /// Reset the plugin state (for testing)
  static void reset() {
    _isInitialized = false;
  }
}

/// Plugin registration for Flutter
class MpSdkFlutterPluginRegistration {
  /// Register the plugin with Flutter
  static void registerWith() {
    // This method is called automatically by Flutter
    // when the plugin is loaded
  }
}
