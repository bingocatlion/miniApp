/// Main SDK client for the Owl SDK Flutter plugin
library mp_sdk_flutter.sdk_client;

import 'dart:async';
import 'config.dart';
import 'auth_manager.dart';
import 'file_manager.dart';
import 'messaging_client.dart';
import 'library_loader.dart';
import 'platform_integration.dart';
import 'exceptions.dart';

/// Main SDK client that provides access to all SDK functionality
class SdkClient {
  final SdkConfig _config;
  AuthManager? _authManager;
  FileManager? _fileManager;
  MessagingClient? _messagingClient;
  bool _isInitialized = false;
  bool _isShutdown = false;

  /// Create a new SDK client with the given configuration
  SdkClient(this._config);

  /// Get the SDK configuration
  SdkConfig get config => _config;

  /// Check if the SDK is initialized and ready to use
  bool get isReady => _isInitialized && !_isShutdown;

  /// Get the authentication manager
  AuthManager get authManager {
    _checkInitialized();
    return _authManager!;
  }

  /// Get the file manager
  FileManager get fileManager {
    _checkInitialized();
    return _fileManager!;
  }

  /// Drain diagnostic events emitted by the file-transfer runtime.
  List<FileRuntimeDiagnostic> drainFileRuntimeDiagnostics() {
    _checkInitialized();
    return _fileManager!.drainFileRuntimeDiagnostics();
  }

  /// Get the messaging client
  MessagingClient get messagingClient {
    _checkInitialized();
    return _messagingClient!;
  }

  /// Initialize the SDK
  ///
  /// This must be called before using any SDK functionality.
  /// It loads the native library, initializes platform-specific resources,
  /// and creates the manager instances.
  Future<void> initialize() async {
    if (_isInitialized) {
      return; // Already initialized
    }

    if (_isShutdown) {
      throw const InitializationException(
          'Cannot initialize SDK after shutdown');
    }

    try {
      // Load the native library
      await LibraryLoader.loadLibrary();

      // Initialize platform-specific resources
      await PlatformIntegration.initializePlatform(
        configuration: _buildPlatformInitConfig(),
      );

      // Configure platform optimizations
      await PlatformIntegration.configurePlatformOptimizations();

      // Create manager instances
      _authManager = AuthManager(_config.apiEndpoint);
      _messagingClient = MessagingClient(
        _config.apiEndpoint,
        _authManager!,
        appId: _config.appId,
        preferredStorageBackend: _config.preferredStorageBackend,
        storagePath: _config.storagePath,
      );
      _fileManager = FileManager(_messagingClient!.fileClient);

      _isInitialized = true;
    } catch (e) {
      throw InitializationException('Failed to initialize SDK: $e', cause: e);
    }
  }

  /// Shutdown the SDK and cleanup resources
  ///
  /// After calling this method, the SDK cannot be used again.
  /// Create a new SdkClient instance if you need to use the SDK again.
  Future<void> shutdown() async {
    if (_isShutdown) {
      return; // Already shutdown
    }

    try {
      // Disconnect messaging if connected
      if (_messagingClient != null) {
        _messagingClient!.disconnect();
      }

      // Logout if authenticated
      if (_authManager != null && _authManager!.isAuthenticated) {
        try {
          await _authManager!.logout();
        } catch (e) {
          // Ignore logout errors during shutdown
          print('Warning: Failed to logout during shutdown: $e');
        }
      }

      // Clear file manager cache
      if (_fileManager != null) {
        _fileManager!.clearCache();
      }

      // Cleanup platform resources
      await PlatformIntegration.cleanupPlatform();

      _isShutdown = true;
      _isInitialized = false;
    } catch (e) {
      throw InitializationException('Failed to shutdown SDK: $e', cause: e);
    }
  }

  /// Get SDK version information
  static String getVersion() {
    return '0.1.0'; // This should match the version in pubspec.yaml
  }

  /// Set explicit private-chat E2EE peer mapping (`chatId -> peerUserId`).
  Future<void> e2eeSetChatPeerMapping({
    required int chatId,
    required int peerUserId,
  }) async {
    _checkInitialized();
    await PlatformIntegration.e2eeSetChatPeerMapping(chatId, peerUserId);
  }

  /// Set explicit private-chat E2EE peer candidates (`chatId -> peerUserIds[]`).
  Future<void> e2eeSetChatPeerCandidates({
    required int chatId,
    required List<int> peerUserIds,
  }) async {
    _checkInitialized();
    await PlatformIntegration.e2eeSetChatPeerCandidates(chatId, peerUserIds);
  }

  /// Get E2EE runtime capability snapshot from platform layer.
  Future<Map<String, String>> e2eeRuntimeCapabilities() async {
    _checkInitialized();
    return PlatformIntegration.e2eeRuntimeCapabilities();
  }

  /// Initialize native runtime glue before starting P2P LAN discovery.
  static Future<Map<String, String>> initializePlatformRuntime() {
    return PlatformIntegration.initializePlatformRuntime();
  }

  /// Get platform information
  static Future<Map<String, dynamic>> getPlatformInfo() async {
    try {
      final platformInfo = await PlatformIntegration.getPlatformInfo();
      final capabilities = await PlatformIntegration.getPlatformCapabilities();
      final libraryInfo = LibraryLoader.getPlatformInfo();

      return {
        'sdkVersion': getVersion(),
        'platform': platformInfo.platform,
        'platformVersion': platformInfo.platformVersion,
        'isNativeLibraryLoaded': platformInfo.isNativeLibraryLoaded,
        'capabilities': capabilities,
        'libraryInfo': libraryInfo,
      };
    } catch (e) {
      throw PlatformException('Failed to get platform info: $e', cause: e);
    }
  }

  /// Check if the SDK is initialized
  void _checkInitialized() {
    if (!_isInitialized) {
      throw const InitializationException(
          'SDK not initialized. Call initialize() first.');
    }
    if (_isShutdown) {
      throw const InitializationException(
          'SDK has been shutdown. Create a new instance.');
    }
  }

  Map<String, Object?> _buildPlatformInitConfig() {
    return <String, Object?>{
      'appId': _config.appId,
      'apiEndpoint': _config.apiEndpoint,
      'storagePath': _config.storagePath,
      'preferredStorageBackend': _config.preferredStorageBackend.name,
      'cacheSizeLimit': _config.cacheSizeLimit,
      'chunkSize': _config.chunkSize,
      'enableAutoRetry': _config.enableAutoRetry,
      'fileTransferConnections': _config.fileTransferConnections.toMap(),
      'deviceName': _config.deviceName,
      'systemVersion': _config.systemVersion,
      'appVersion': _config.appVersion,
    };
  }

  @override
  String toString() {
    return 'SdkClient(config: $_config, isReady: $isReady)';
  }
}

/// Factory class for creating SDK clients
class SdkClientFactory {
  /// Create a new SDK client with the given configuration
  static SdkClient create(SdkConfig config) {
    return SdkClient(config);
  }

  /// Create a new SDK client with default configuration
  static SdkClient createDefault(String apiEndpoint) {
    final config = SdkConfig(apiEndpoint: apiEndpoint);
    return SdkClient(config);
  }

  /// Create and initialize a new SDK client
  static Future<SdkClient> createAndInitialize(SdkConfig config) async {
    final client = SdkClient(config);
    await client.initialize();
    return client;
  }
}
