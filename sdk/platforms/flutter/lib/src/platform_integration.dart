/// Platform integration utilities for the Owl SDK Flutter plugin
library mp_sdk_flutter.platform_integration;

import 'dart:io';
import 'package:flutter/services.dart' as flutter_services;
import 'library_loader.dart';
import 'types.dart';
import 'exceptions.dart';

/// Handles platform-specific integration and communication
class PlatformIntegration {
  static const flutter_services.MethodChannel _channel =
      flutter_services.MethodChannel('mp_sdk_flutter');
  static final Map<int, List<int>> _fallbackExplicitPeerCandidates =
      <int, List<int>>{};

  /// Get platform information
  static Future<PlatformInfo> getPlatformInfo() async {
    try {
      final result =
          await _channel.invokeMethod<Map<Object?, Object?>>('getPlatformInfo');
      if (result == null) {
        throw const PlatformException(
            'Failed to get platform info: null result');
      }

      return PlatformInfo.fromMap(Map<String, dynamic>.from(result));
    } on flutter_services.PlatformException catch (e) {
      throw PlatformException('Failed to get platform info: ${e.message}',
          cause: e);
    } on flutter_services.MissingPluginException {
      return _fallbackPlatformInfo();
    } catch (e) {
      return _fallbackPlatformInfo();
    }
  }

  /// Get the platform version
  static Future<String> getPlatformVersion() async {
    try {
      final version = await _channel.invokeMethod<String>('getPlatformVersion');
      return version ?? 'Unknown';
    } on flutter_services.PlatformException catch (e) {
      throw PlatformException('Failed to get platform version: ${e.message}',
          cause: e);
    } catch (e) {
      throw PlatformException('Unexpected error getting platform version: $e',
          cause: e);
    }
  }

  /// Check if the native library is loaded
  static Future<bool> isNativeLibraryLoaded() async {
    try {
      final isLoaded =
          await _channel.invokeMethod<bool>('isNativeLibraryLoaded');
      return isLoaded ?? false;
    } on flutter_services.PlatformException catch (e) {
      throw PlatformException('Failed to check library status: ${e.message}',
          cause: e);
    } on flutter_services.MissingPluginException {
      return false;
    } catch (e) {
      return false;
    }
  }

  /// Initialize platform-specific resources
  static Future<void> initializePlatform({
    Map<String, Object?>? configuration,
  }) async {
    try {
      await _channel.invokeMethod<void>('initializePlatform', configuration);
    } on flutter_services.PlatformException catch (e) {
      throw PlatformException('Failed to initialize platform: ${e.message}',
          cause: e);
    } on flutter_services.MissingPluginException {
      return;
    } catch (_) {
      return;
    }
  }

  /// Initialize the native platform runtime glue before P2P LAN discovery.
  ///
  /// Android forwards to `MpAndroidRuntime.initialize(applicationContext)`.
  /// iOS/macOS forward to their Swift runtime facade when the native module is
  /// linked. Linux/Windows currently report a desktop no-op diagnostic.
  static Future<Map<String, String>> initializePlatformRuntime() async {
    try {
      final result = await _channel
          .invokeMethod<Map<Object?, Object?>>('initializePlatformRuntime');
      if (result == null) {
        return _fallbackPlatformRuntimeDiagnostics();
      }
      return _stringMap(result);
    } on flutter_services.MissingPluginException {
      return _fallbackPlatformRuntimeDiagnostics();
    } on flutter_services.PlatformException catch (e) {
      if (_canFallbackForPlatformError(e)) {
        return _fallbackPlatformRuntimeDiagnostics(error: e.message);
      }
      throw PlatformException(
          'Failed to initialize platform runtime: ${e.message}',
          cause: e);
    } catch (e) {
      return _fallbackPlatformRuntimeDiagnostics(error: e.toString());
    }
  }

  /// Cleanup platform-specific resources
  static Future<void> cleanupPlatform() async {
    try {
      await _channel.invokeMethod<void>('cleanupPlatform');
    } on flutter_services.PlatformException catch (e) {
      throw PlatformException('Failed to cleanup platform: ${e.message}',
          cause: e);
    } on flutter_services.MissingPluginException {
      return;
    } catch (e) {
      return;
    }
  }

  /// Get the default storage path for the current platform
  static Future<String> getDefaultStoragePath() async {
    try {
      final path = await _channel.invokeMethod<String>('getDefaultStoragePath');
      return path ?? _getFallbackStoragePath();
    } on flutter_services.PlatformException {
      return _getFallbackStoragePath();
    } catch (_) {
      return _getFallbackStoragePath();
    }
  }

  /// Get fallback storage path when platform channel is not available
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

  /// Configure platform-specific optimizations
  static Future<void> configurePlatformOptimizations() async {
    try {
      await _channel.invokeMethod<void>('configurePlatformOptimizations');
    } on flutter_services.PlatformException catch (e) {
      print(
          'Warning: Failed to configure platform optimizations: ${e.message}');
    } on flutter_services.MissingPluginException {
      // Non-fatal in test/unit context
    } catch (e) {
      print('Warning: Unexpected error configuring platform optimizations: $e');
    }
  }

  /// Get platform-specific capabilities
  static Future<Map<String, bool>> getPlatformCapabilities() async {
    try {
      final result = await _channel
          .invokeMethod<Map<Object?, Object?>>('getPlatformCapabilities');
      if (result == null) {
        return _getDefaultCapabilities();
      }

      return Map<String, bool>.from(result);
    } on flutter_services.PlatformException {
      return _getDefaultCapabilities();
    } on flutter_services.MissingPluginException {
      return _getDefaultCapabilities();
    } catch (_) {
      return _getDefaultCapabilities();
    }
  }

  /// Get default capabilities when platform channel is not available
  static Map<String, bool> _getDefaultCapabilities() {
    return {
      'fileOperations': true,
      'messaging': true,
      'authentication': true,
      'backgroundProcessing': Platform.isAndroid || Platform.isIOS,
      'notifications': Platform.isAndroid || Platform.isIOS,
      'biometricAuth': Platform.isAndroid || Platform.isIOS,
    };
  }

  static PlatformInfo _fallbackPlatformInfo() {
    return PlatformInfo(
      platform: Platform.operatingSystem,
      sdkVersion: '0.1.0',
      platformVersion: Platform.operatingSystemVersion,
      isNativeLibraryLoaded: LibraryLoader.isLoaded,
    );
  }

  /// Set one explicit E2EE peer mapping for private chat.
  static Future<void> e2eeSetChatPeerMapping(int chatId, int peerUserId) async {
    _validateChatId(chatId);
    _validatePeerUserId(peerUserId);
    try {
      await _channel
          .invokeMethod<void>('e2eeSetChatPeerMapping', <String, Object>{
        'chatId': chatId,
        'peerUserId': peerUserId,
      });
    } on flutter_services.MissingPluginException {
      _storeFallbackCandidates(chatId, <int>[peerUserId]);
    } on flutter_services.PlatformException catch (e) {
      if (_canFallbackForPlatformError(e)) {
        _storeFallbackCandidates(chatId, <int>[peerUserId]);
        return;
      }
      throw PlatformException('Failed to set E2EE peer mapping: ${e.message}',
          cause: e);
    }
  }

  /// Set explicit E2EE peer candidates for private chat.
  static Future<void> e2eeSetChatPeerCandidates(
      int chatId, List<int> peerUserIds) async {
    _validateChatId(chatId);
    if (peerUserIds.isEmpty) {
      throw const InvalidInputException('peerUserIds cannot be empty');
    }
    final normalized = _normalizePeerUserIds(peerUserIds);
    if (normalized.isEmpty) {
      throw const InvalidInputException(
          'peerUserIds must contain positive IDs');
    }

    try {
      await _channel
          .invokeMethod<void>('e2eeSetChatPeerCandidates', <String, Object>{
        'chatId': chatId,
        'peerUserIds': normalized,
      });
    } on flutter_services.MissingPluginException {
      _storeFallbackCandidates(chatId, normalized);
    } on flutter_services.PlatformException catch (e) {
      if (_canFallbackForPlatformError(e)) {
        _storeFallbackCandidates(chatId, normalized);
        return;
      }
      throw PlatformException(
          'Failed to set E2EE peer candidates: ${e.message}',
          cause: e);
    }
  }

  /// Get runtime E2EE capability snapshot.
  static Future<Map<String, String>> e2eeRuntimeCapabilities() async {
    try {
      final result = await _channel
          .invokeMethod<Map<Object?, Object?>>('e2eeRuntimeCapabilities');
      if (result == null) {
        return _fallbackE2eeRuntimeCapabilities();
      }
      return _stringMap(result);
    } on flutter_services.MissingPluginException {
      return _fallbackE2eeRuntimeCapabilities();
    } on flutter_services.PlatformException catch (e) {
      if (_canFallbackForPlatformError(e)) {
        return _fallbackE2eeRuntimeCapabilities();
      }
      throw PlatformException(
          'Failed to get E2EE runtime capabilities: ${e.message}',
          cause: e);
    }
  }

  static void _validateChatId(int chatId) {
    if (chatId <= 0) {
      throw const InvalidInputException('chatId must be positive');
    }
  }

  static void _validatePeerUserId(int peerUserId) {
    if (peerUserId <= 0) {
      throw const InvalidInputException('peerUserId must be positive');
    }
  }

  static List<int> _normalizePeerUserIds(List<int> peerUserIds) {
    final dedup = <int>{};
    final normalized = <int>[];
    for (final peerUserId in peerUserIds) {
      if (peerUserId <= 0) {
        continue;
      }
      if (dedup.add(peerUserId)) {
        normalized.add(peerUserId);
      }
    }
    return normalized;
  }

  static bool _canFallbackForPlatformError(
      flutter_services.PlatformException error) {
    final lowerCode = error.code.toLowerCase();
    final lower = (error.message ?? '').toLowerCase();
    return lowerCode.contains('unimplemented') ||
        lower.contains('not implemented') ||
        lower.contains('unimplemented');
  }

  static void _storeFallbackCandidates(int chatId, List<int> candidates) {
    _fallbackExplicitPeerCandidates[chatId] = List<int>.from(candidates);
  }

  static Map<String, String> _fallbackE2eeRuntimeCapabilities() {
    return <String, String>{
      'peer_mapping_explicit_api_exported': 'true',
      'peer_mapping_explicit_candidate_chat_count':
          _fallbackExplicitPeerCandidates.length.toString(),
      'local_private_runtime_exported': 'false',
      'local_private_runtime_implemented': 'false',
      'local_private_runtime_initialized': 'false',
    };
  }

  static Map<String, String> _fallbackPlatformRuntimeDiagnostics({
    String? error,
  }) {
    return <String, String>{
      'platform': Platform.operatingSystem,
      'initialized': 'true',
      'alreadyInitialized': 'false',
      'nativeContextAvailable': 'false',
      'error': error ?? '',
    };
  }

  static Map<String, String> _stringMap(Map<Object?, Object?> result) {
    return result.map(
      (Object? key, Object? value) => MapEntry(
        key?.toString() ?? '',
        value?.toString() ?? '',
      ),
    );
  }

  /// Handle platform-specific errors
  static SdkException handlePlatformError(dynamic error) {
    if (error is PlatformException) {
      return PlatformException(
        'Platform error: ${error.message}',
        code: error.code,
        cause: error,
      );
    } else if (error is flutter_services.MissingPluginException) {
      return PlatformException(
        'Plugin not implemented for this platform: ${error.message}',
        code: 'MISSING_PLUGIN',
        cause: error,
      );
    } else {
      return PlatformException(
        'Unexpected platform error: $error',
        cause: error,
      );
    }
  }
}
