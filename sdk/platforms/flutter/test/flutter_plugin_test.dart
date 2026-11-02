import 'dart:ffi';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mp_sdk/mp_sdk.dart' as sdk;
import 'package:mp_sdk_flutter/mp_sdk_flutter.dart'
    hide PlatformException;

/// Entry point: installs the platform-channel mock, then registers every test group in
/// the original declaration order (each group lives in its own function below).
void main() {
  // Initialize Flutter test binding — required for channel mocking.
  TestWidgetsFlutterBinding.ensureInitialized();

  final platformInitConfigurations = _installPlatformChannelMock();

  // -------------------------------------------------------------------------
  // Helper: detect whether a native library is available at test time.
  // macOS FFI test runner does not bundle the .dylib, so we skip the
  // integration-heavy groups and only run unit/behavior groups.
  // -------------------------------------------------------------------------
  final hasNativeLibrary = LibraryLoader.isNativeLibraryAvailable();

  _registerNativeLibraryLoaderTests(hasNativeLibrary);
  _registerSdkConfigTests();
  _registerSdkClientNoInitTests(platformInitConfigurations);
  _registerPlatformRuntimeGlueTests();
  _registerE2eeExplicitPeerTests();
  _registerExceptionTests();
  _registerTypesTests();
  _registerFileManagerUnitTests();
  _registerRawRuntimeRetentionTest(hasNativeLibrary);
  _registerMessagingClientMockTests();
  _registerMetricsSnapshotTests();
  _registerSdkClientInitShutdownIntegrationTests(hasNativeLibrary);
  _registerAuthManagerIntegrationTests(hasNativeLibrary);
  _registerFileManagerIntegrationTests(hasNativeLibrary);
  _registerMessagingClientIntegrationTests(hasNativeLibrary);
}

/// Installs the `mp_sdk_flutter` MethodChannel mock so platform calls do not throw
/// MissingPluginException; returns the recorded `initializePlatform` configurations.
List<Map<Object?, Object?>> _installPlatformChannelMock() {
  // -------------------------------------------------------------------------
  // Mock MethodChannel so platform calls don't throw MissingPluginException.
  // -------------------------------------------------------------------------
  final explicitPeerCandidates = <int, List<int>>{};
  final platformInitConfigurations = <Map<Object?, Object?>>[];
  TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .setMockMethodCallHandler(
    const MethodChannel('mp_sdk_flutter'),
    (call) async {
      switch (call.method) {
        case 'getPlatformInfo':
          return {
            'platform': 'test',
            'sdkVersion': '0.1.0',
            'platformVersion': 'test-version',
            'isNativeLibraryLoaded': false,
          };
        case 'getPlatformVersion':
          return 'test-version';
        case 'isNativeLibraryLoaded':
          return false;
        case 'initializePlatformRuntime':
          return {
            'platform': 'test',
            'initialized': true,
            'alreadyInitialized': false,
            'nativeContextAvailable': true,
            'error': '',
          };
        case 'getPlatformCapabilities':
          return {
            'fileOperations': true,
            'messaging': true,
            'authentication': true,
            'backgroundProcessing': false,
            'notifications': false,
            'biometricAuth': false,
          };
        case 'getDefaultStoragePath':
          return '/tmp/test_mp_sdk';
        case 'initializePlatform':
          platformInitConfigurations
              .add(Map<Object?, Object?>.from(call.arguments as Map));
          return null;
        case 'cleanupPlatform':
        case 'configurePlatformOptimizations':
          return null;
        case 'e2eeSetChatPeerMapping':
          final args = Map<Object?, Object?>.from(call.arguments as Map);
          final chatId = (args['chatId'] as int?) ?? 0;
          final peerUserId = (args['peerUserId'] as int?) ?? 0;
          if (chatId <= 0 || peerUserId <= 0) {
            throw PlatformException(
              code: 'INVALID_INPUT',
              message: 'chatId and peerUserId must be positive',
            );
          }
          explicitPeerCandidates[chatId] = <int>[peerUserId];
          return null;
        case 'e2eeSetChatPeerCandidates':
          final args = Map<Object?, Object?>.from(call.arguments as Map);
          final chatId = (args['chatId'] as int?) ?? 0;
          final peerUserIds = ((args['peerUserIds'] as List?) ?? const [])
              .cast<int>()
              .where((id) => id > 0)
              .toSet()
              .toList();
          if (chatId <= 0 || peerUserIds.isEmpty) {
            throw PlatformException(
              code: 'INVALID_INPUT',
              message: 'chatId must be positive and peerUserIds non-empty',
            );
          }
          explicitPeerCandidates[chatId] = peerUserIds;
          return null;
        case 'e2eeRuntimeCapabilities':
          return {
            'peer_mapping_explicit_api_exported': 'true',
            'peer_mapping_explicit_candidate_chat_count':
                explicitPeerCandidates.length.toString(),
            'local_private_runtime_exported': 'false',
            'local_private_runtime_implemented': 'false',
            'local_private_runtime_initialized': 'false',
          };
        default:
          return null;
      }
    },
  );
  return platformInitConfigurations;
}

/// Registers the `Native library loader (unit)` test group (moved verbatim out of `main`).
void _registerNativeLibraryLoaderTests(bool hasNativeLibrary) {
  group('Native library loader (unit)', () {
    test('should detect SDK C ABI symbols when native dylib is provided',
        () async {
      if (!hasNativeLibrary) return;
      LibraryLoader.unload();
      await LibraryLoader.loadLibrary();
      expect(LibraryLoader.isLoaded, isTrue);
      expect(LibraryLoader.hasSdkSymbols, isTrue);
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should export file transfer queue C ABI symbols', () async {
      if (!hasNativeLibrary) return;
      LibraryLoader.unload();
      await LibraryLoader.loadLibrary();
      final library = LibraryLoader.library;
      const symbols = [
        'mp_sdk_ffi_file_client_new',
        'mp_sdk_ffi_file_client_free',
        'mp_sdk_ffi_file_manager_new',
        'mp_sdk_ffi_file_manager_free',
        'mp_sdk_ffi_file_manager_enqueue_upload_file_json',
        'mp_sdk_ffi_file_manager_enqueue_download_file_json',
        'mp_sdk_ffi_file_manager_enqueue_download_file_to_path_json',
        'mp_sdk_ffi_file_manager_pause_transfer',
        'mp_sdk_ffi_file_manager_resume_transfer',
        'mp_sdk_ffi_file_manager_cancel_transfer',
        'mp_sdk_ffi_file_manager_retry_transfer',
        'mp_sdk_ffi_file_manager_pause_all_uploads',
        'mp_sdk_ffi_file_manager_resume_all_uploads',
        'mp_sdk_ffi_file_manager_pause_all_downloads',
        'mp_sdk_ffi_file_manager_resume_all_downloads',
        'mp_sdk_ffi_file_manager_get_transfer_task_json',
        'mp_sdk_ffi_file_manager_list_transfer_tasks_json',
        'mp_sdk_ffi_file_manager_set_upload_concurrency',
        'mp_sdk_ffi_file_manager_set_download_concurrency',
        'mp_sdk_ffi_free_bytes',
      ];

      for (final symbol in symbols) {
        expect(
          () => library.lookup<NativeFunction<Void Function()>>(symbol),
          returnsNormally,
          reason: 'missing native symbol: $symbol',
        );
      }
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should export messaging history and protocol runtime C ABI symbols',
        () async {
      if (!hasNativeLibrary) return;
      LibraryLoader.unload();
      await LibraryLoader.loadLibrary();
      final library = LibraryLoader.library;
      const symbols = [
        'mp_sdk_ffi_messaging_client_new_with_storage_config',
        'mp_sdk_ffi_messaging_client_configure_protocol_runtime',
        'mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage',
        'mp_sdk_ffi_messaging_client_get_updates_storage_backend_name',
        'mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json',
        'mp_sdk_ffi_messaging_client_get_message_history_json',
        'mp_sdk_ffi_messaging_client_get_message_history_with_cursor_json',
      ];

      for (final symbol in symbols) {
        expect(
          () => library.lookup<NativeFunction<Void Function()>>(symbol),
          returnsNormally,
          reason: 'missing native symbol: $symbol',
        );
      }
    }, skip: hasNativeLibrary ? null : 'native lib not available');
  });
}

/// Registers the `SdkConfig (unit)` test group (moved verbatim out of `main`).
void _registerSdkConfigTests() {
  // -------------------------------------------------------------------------
  // ── Unit / pure-Dart groups (always run) ──────────────────────────────────
  // -------------------------------------------------------------------------

  group('SdkConfig (unit)', () {
    test('should create config with required parameters', () {
      const config = SdkConfig(apiEndpoint: 'https://api.example.com');
      expect(config.appId, equals(0));
      expect(config.apiEndpoint, equals('https://api.example.com'));
      expect(config.storagePath, isNull);
      expect(config.preferredStorageBackend,
          equals(StorageBackendType.platformDefault));
      expect(config.cacheSizeLimit, equals(100 * 1024 * 1024));
      expect(config.chunkSize, equals(1024 * 1024));
      expect(config.enableAutoRetry, isTrue);
      expect(config.deviceName, isNull);
      expect(config.systemVersion, isNull);
      expect(config.appVersion, isNull);
    });

    test('should create config with custom parameters', () {
      const config = SdkConfig(
        appId: 10001,
        apiEndpoint: 'https://api.example.com',
        storagePath: '/custom/path',
        preferredStorageBackend: StorageBackendType.sqlite,
        cacheSizeLimit: 50 * 1024 * 1024,
        chunkSize: 2 * 1024 * 1024,
        enableAutoRetry: false,
        deviceName: 'Pixel 8 Pro',
        systemVersion: 'Android 15',
        appVersion: '2.3.4+56',
      );
      expect(config.appId, equals(10001));
      expect(config.storagePath, equals('/custom/path'));
      expect(config.preferredStorageBackend, equals(StorageBackendType.sqlite));
      expect(config.cacheSizeLimit, equals(50 * 1024 * 1024));
      expect(config.enableAutoRetry, isFalse);
      expect(config.deviceName, equals('Pixel 8 Pro'));
      expect(config.systemVersion, equals('Android 15'));
      expect(config.appVersion, equals('2.3.4+56'));
    });

    test('should support copyWith', () {
      const original = SdkConfig(apiEndpoint: 'https://api.example.com');
      final updated = original.copyWith(
        appId: 20002,
        storagePath: '/new/path',
        preferredStorageBackend: StorageBackendType.memory,
        cacheSizeLimit: 200 * 1024 * 1024,
        deviceName: 'iPhone 15',
        systemVersion: 'iOS 18',
        appVersion: '3.0.0',
      );
      expect(updated.appId, equals(20002));
      expect(updated.storagePath, equals('/new/path'));
      expect(
          updated.preferredStorageBackend, equals(StorageBackendType.memory));
      expect(updated.cacheSizeLimit, equals(200 * 1024 * 1024));
      expect(updated.chunkSize, equals(1024 * 1024)); // unchanged
      expect(updated.deviceName, equals('iPhone 15'));
      expect(updated.systemVersion, equals('iOS 18'));
      expect(updated.appVersion, equals('3.0.0'));
    });

    test('should support equality comparison', () {
      const config1 = SdkConfig(apiEndpoint: 'https://api.example.com');
      const config2 = SdkConfig(apiEndpoint: 'https://api.example.com');
      const config3 = SdkConfig(
        apiEndpoint: 'https://api.example.com',
        appId: 42,
        deviceName: 'Different Device',
        systemVersion: 'Different OS',
      );
      expect(config1, equals(config2));
      expect(config1, isNot(equals(config3)));
    });
  });
}

/// Registers the `SdkClient — no-init unit tests` test group (moved verbatim out of `main`).
void _registerSdkClientNoInitTests(
    List<Map<Object?, Object?>> platformInitConfigurations) {
  group('SdkClient — no-init unit tests', () {
    test('should create client with config', () {
      final client =
          SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      expect(client.config.apiEndpoint, equals('https://api.test.com'));
      expect(client.isReady, isFalse);
    });

    test('should throw when accessing managers before init', () {
      final client =
          SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      expect(() => client.authManager, throwsA(isA<InitializationException>()));
      expect(() => client.fileManager, throwsA(isA<InitializationException>()));
      expect(() => client.messagingClient,
          throwsA(isA<InitializationException>()));
    });

    test('should get version without init', () {
      expect(SdkClient.getVersion(), isNotEmpty);
    });

    test('should throw when e2ee mapping APIs used before init', () {
      final client =
          SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      expect(
        client.e2eeSetChatPeerMapping(chatId: 8801, peerUserId: 7001),
        throwsA(isA<InitializationException>()),
      );
      expect(
        client.e2eeSetChatPeerCandidates(
            chatId: 8801, peerUserIds: <int>[7001, 7002]),
        throwsA(isA<InitializationException>()),
      );
      expect(
        client.e2eeRuntimeCapabilities(),
        throwsA(isA<InitializationException>()),
      );
    });

    test('should pass deviceName to platform initialization', () async {
      final client = SdkClient(const SdkConfig(
        apiEndpoint: 'https://api.test.com',
        appId: 30003,
        storagePath: '/tmp/flutter_sdk_storage',
        preferredStorageBackend: StorageBackendType.sqlite,
        deviceName: 'Pixel 8 Pro',
        systemVersion: 'Android 15',
        appVersion: '2.3.4+56',
      ));
      platformInitConfigurations.clear();

      await client.initialize();

      expect(platformInitConfigurations, isNotEmpty);
      expect(platformInitConfigurations.last['appId'], equals(30003));
      expect(platformInitConfigurations.last['storagePath'],
          equals('/tmp/flutter_sdk_storage'));
      expect(platformInitConfigurations.last['preferredStorageBackend'],
          equals('sqlite'));
      expect(
          platformInitConfigurations.last['deviceName'], equals('Pixel 8 Pro'));
      expect(platformInitConfigurations.last['systemVersion'],
          equals('Android 15'));
      expect(platformInitConfigurations.last['appVersion'], equals('2.3.4+56'));
      await client.shutdown();
    });

    test('should pass config defaults to messaging client', () async {
      final client = SdkClient(const SdkConfig(
        apiEndpoint: 'https://api.test.com',
        appId: 40004,
        storagePath: '/tmp/flutter_sdk_messaging',
        preferredStorageBackend: StorageBackendType.sqlite,
      ));

      await client.initialize();

      expect(client.messagingClient.appId, equals(40004));
      expect(client.messagingClient.storagePath,
          equals('/tmp/flutter_sdk_messaging'));
      expect(client.messagingClient.preferredStorageBackend,
          equals(StorageBackendType.sqlite));
      await client.shutdown();
    });
  });
}

/// Registers the `Platform runtime glue (unit)` test group (moved verbatim out of `main`).
void _registerPlatformRuntimeGlueTests() {
  group('Platform runtime glue (unit)', () {
    test('should expose platform runtime diagnostics through method channel',
        () async {
      final diagnostics = await SdkClient.initializePlatformRuntime();
      expect(diagnostics['platform'], equals('test'));
      expect(diagnostics['initialized'], equals('true'));
      expect(diagnostics['nativeContextAvailable'], equals('true'));
    });
  });
}

/// Registers the `SdkClient E2EE explicit peer APIs (unit)` test group (moved verbatim out of `main`).
void _registerE2eeExplicitPeerTests() {
  group('SdkClient E2EE explicit peer APIs (unit)', () {
    late SdkClient client;

    setUpAll(() async {
      client = SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      await client.initialize();
    });

    tearDownAll(() async {
      if (client.isReady) {
        await client.shutdown();
      }
    });

    test(
        'should set explicit mapping and candidates then expose capability count',
        () async {
      await client.e2eeSetChatPeerMapping(chatId: 8801, peerUserId: 7001);
      await client.e2eeSetChatPeerCandidates(
          chatId: 8802, peerUserIds: <int>[7001, 7002, 7001]);
      final caps = await client.e2eeRuntimeCapabilities();

      expect(caps['peer_mapping_explicit_api_exported'], equals('true'));
      expect(caps['peer_mapping_explicit_candidate_chat_count'], equals('2'));
    });

    test('should reject invalid peer candidate inputs', () async {
      expect(
        client.e2eeSetChatPeerMapping(chatId: 0, peerUserId: 7001),
        throwsA(isA<InvalidInputException>()),
      );
      expect(
        client.e2eeSetChatPeerCandidates(chatId: 8801, peerUserIds: <int>[]),
        throwsA(isA<InvalidInputException>()),
      );
    });
  });
}

/// Registers the `Exception (unit)` test group (moved verbatim out of `main`).
void _registerExceptionTests() {
  group('Exception (unit)', () {
    test('should create exceptions with message', () {
      const exc = NetworkException('Network error');
      expect(exc.message, equals('Network error'));
      expect(exc.code, isNull);
      expect(exc.cause, isNull);
    });

    test('should create exceptions with code and cause', () {
      final cause = Exception('Original');
      final exc = AuthenticationException(
        'Auth failed',
        code: 'AUTH_001',
        cause: cause,
      );
      expect(exc.code, equals('AUTH_001'));
      expect(exc.cause, equals(cause));
    });

    test('should create exception from error factory', () {
      final exc = ExceptionFactory.fromError(
        'NetworkError',
        'Connection failed',
        code: 'NET_001',
      );
      expect(exc, isA<NetworkException>());
      expect((exc as NetworkException).code, equals('NET_001'));
    });

    test('should create unknown exception for unrecognized type', () {
      final exc = ExceptionFactory.fromError('FooError', 'Some error');
      expect(exc, isA<UnknownException>());
    });
  });
}

/// Registers the `Types (unit)` test group (moved verbatim out of `main`).
void _registerTypesTests() {
  group('Types (unit)', () {
    test('should create Message from map', () {
      final map = {
        'id': 'msg_123',
        'content': 'Hello',
        'sender': 'user1',
        'recipient': 'user2',
        'timestamp': 1234567890,
      };
      final msg = Message.fromMap(map);
      expect(msg.id, equals('msg_123'));
      expect(msg.content, equals('Hello'));
    });

    test('should convert Message to map', () {
      const msg = Message(
        id: 'msg_123',
        content: 'Hello',
        sender: 'user1',
        recipient: 'user2',
        timestamp: 1234567890,
      );
      final map = msg.toMap();
      expect(map['id'], equals('msg_123'));
      expect(map['content'], equals('Hello'));
    });

    test('should parse ConnectionState from string', () {
      expect(ConnectionState.fromString('connected'),
          equals(ConnectionState.connected));
      expect(ConnectionState.fromString('disconnected'),
          equals(ConnectionState.disconnected));
      expect(ConnectionState.fromString('connecting'),
          equals(ConnectionState.connecting));
      expect(ConnectionState.fromString('reconnecting'),
          equals(ConnectionState.reconnecting));
    });

    test('should throw ArgumentError for invalid ConnectionState string', () {
      expect(
        () => ConnectionState.fromString('invalid'),
        throwsA(isA<ArgumentError>()),
      );
    });

    test('should convert ConnectionState to string', () {
      expect(ConnectionState.connected.toString(), equals('connected'));
      expect(ConnectionState.disconnected.toString(), equals('disconnected'));
    });
  });
}

/// Registers the `FileManager — unit validation (no native lib needed)` test group (moved verbatim out of `main`).
void _registerFileManagerUnitTests() {
  group('FileManager — unit validation (no native lib needed)', () {
    late SdkClient client;

    setUpAll(() async {
      client = SdkClient(const SdkConfig(
        apiEndpoint: 'https://api.test.com',
        storagePath: '/tmp/test_storage',
      ));
      // Use internal mock auth — no real SDK init needed.
      await client.initialize();
      await client.authManager.login('test', 'password');
    });

    tearDownAll(() async {
      if (client.isReady) await client.shutdown();
    });

    test('should fail upload with empty file data', () async {
      final fm = client.fileManager;
      expect(
        () => fm.uploadFile(Uint8List(0), 'test.txt'),
        throwsA(isA<InvalidInputException>()),
      );
    });

    test('should fail upload with empty filename', () async {
      final fm = client.fileManager;
      expect(
        () => fm.uploadFile(Uint8List.fromList('hi'.codeUnits), ''),
        throwsA(isA<InvalidInputException>()),
      );
    });

    test('should fail download with empty file ID', () async {
      final fm = client.fileManager;
      expect(
        () => fm.downloadFile(''),
        throwsA(isA<InvalidInputException>()),
      );
    });

    test('should clear cache', () async {
      final fm = client.fileManager;
      fm.clearCache();
      expect(fm.getCacheSize(), equals(0));
    });

    test('should get cache stats', () async {
      final fm = client.fileManager;
      final stats = fm.getCacheStats();
      expect(stats, isA<Map<String, dynamic>>());
      expect(stats['size'], isA<int>());
      expect(stats['maxSize'], isA<int>());
      expect(stats['fileCount'], isA<int>());
    });

    test('should require native auth before queue transfer starts', () async {
      final fm = client.fileManager;
      expect(
        () =>
            fm.enqueueUploadFile(Uint8List.fromList('hi'.codeUnits), 'hi.txt'),
        throwsA(isA<AuthenticationException>()),
      );
    });
  });
}

/// Registers the top-level test `should retain raw runtime after configuring Flutter messaging` (moved verbatim out of `main`).
void _registerRawRuntimeRetentionTest(bool hasNativeLibrary) {
  test('should retain raw runtime after configuring Flutter messaging', () async {
    if (!hasNativeLibrary) return;

    final storageDir = await Directory.systemTemp.createTemp(
      'mp-flutter-runtime-',
    );
    final client = SdkClient(SdkConfig(
      appId: 9,
      apiEndpoint: 'ws://127.0.0.1:1',
      preferredStorageBackend: StorageBackendType.sqlite,
      storagePath: storageDir.path,
    ));
    await client.initialize();

    try {
      final messagingClient = client.messagingClient;
      await messagingClient.configureProtocolRuntime(
        userId: '1001',
        accessToken: 'AUTH_JSON:{"type":"auth"}',
      );

      await expectLater(
        messagingClient.initConnectionRaw(
          Uint8List.fromList(const [
            0x08,
            0xa9,
            0x46,
            0x12,
            0x01,
            0x78,
            0x52,
            0x01,
            0x01,
          ]),
        ),
        throwsA(isA<sdk.NetworkError>()),
      );
    } finally {
      await client.shutdown();
      await storageDir.delete(recursive: true);
    }
  }, skip: hasNativeLibrary ? null : 'native lib not available');
}

/// Registers the `MessagingClient — mock (unit, no native lib needed)` test group (moved verbatim out of `main`).
void _registerMessagingClientMockTests() {
  group('MessagingClient — mock (unit, no native lib needed)', () {
    late SdkClient client;

    setUpAll(() async {
      client = SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      await client.initialize();
      await client.authManager.login('test', 'password');
    });

    tearDownAll(() async {
      if (client.isReady) await client.shutdown();
    });

    test('should have disconnected initial state', () {
      expect(client.messagingClient.connectionState,
          equals(ConnectionState.disconnected));
    });

    test('should fail to send message when not connected', () async {
      final mc = client.messagingClient;
      expect(
        () => mc.sendMessage('Hello', 'recipient'),
        throwsA(isA<NetworkException>()),
      );
    });

    test('should fail to send empty message', () async {
      final mc = client.messagingClient;
      await mc.connect();
      expect(
        () => mc.sendMessage('', 'recipient'),
        throwsA(isA<InvalidInputException>()),
      );
      mc.disconnect();
    });

    test('should fail to send message to empty recipient', () async {
      final mc = client.messagingClient;
      await mc.connect();
      expect(
        () => mc.sendMessage('Hello', ''),
        throwsA(isA<InvalidInputException>()),
      );
      mc.disconnect();
    });

    test('should set and clear message listener', () {
      final mc = client.messagingClient;
      mc.setMessageListener((msg) {});
      mc.setMessageListener(null);
      mc.setMessageListener((msg) {});
      // No exception means success.
    });

    test('should set and clear connection state listener', () {
      final mc = client.messagingClient;
      mc.setConnectionStateListener((state) {});
      mc.setConnectionStateListener(null);
    });

    test('should expose scoped user history API', () async {
      final mc = client.messagingClient;
      await mc.connect();
      await mc.sendMessage('Scoped history', 'recipient-a');
      await mc.sendMessage('Other history', 'recipient-b');

      final scoped =
          await mc.getUserMessageHistory(userId: 'recipient-a', limit: 10);
      expect(
          scoped.map((message) => message.content), contains('Scoped history'));
      expect(scoped.map((message) => message.content),
          isNot(contains('Other history')));
      expect(
        () => mc.getUserMessageHistory(userId: '   '),
        throwsA(isA<InvalidInputException>()),
      );
      mc.disconnect();
    });

    test('should expose SDK metrics diagnostic snapshots', () {
      final mc = client.messagingClient;

      expect(mc.getHoleMetricsSnapshot(), const HoleMetricsSnapshot.zero());
      expect(mc.getE2eeMetricsSnapshot(), const E2eeMetricsSnapshot.zero());
      expect(mc.getUpdatesStorageBackendName(), 'mock');
    });

    test('should fail closed when configuring runtime without native auth', () {
      final mc = client.messagingClient;

      expect(
        () => mc.configureProtocolRuntime(
          userId: 'receiver-1',
          accessToken: 'AUTH_JSON:{}',
          appId: 10001,
          preferredStorageBackend: StorageBackendType.sqlite,
          storagePath: '/tmp/flutter_sdk_runtime',
        ),
        throwsA(isA<AuthenticationException>()),
      );
    });
  });
}

/// Registers the `SDK metrics snapshot types` test group (moved verbatim out of `main`).
void _registerMetricsSnapshotTests() {
  group('SDK metrics snapshot types', () {
    test('should parse hole metrics from snake_case and camelCase maps', () {
      expect(
        HoleMetricsSnapshot.fromMap({
          'hole_open_total': 1,
          'hole_hit_total': 2,
          'hole_close_total': 3,
          'history_fetch_total': 4,
        }),
        const HoleMetricsSnapshot(
          holeOpenTotal: 1,
          holeHitTotal: 2,
          holeCloseTotal: 3,
          historyFetchTotal: 4,
        ),
      );

      expect(
        HoleMetricsSnapshot.fromMap({
          'holeOpenTotal': 5,
          'holeHitTotal': 6,
          'holeCloseTotal': 7,
          'historyFetchTotal': 8,
        }).toMap(),
        {
          'hole_open_total': 5,
          'hole_hit_total': 6,
          'hole_close_total': 7,
          'history_fetch_total': 8,
        },
      );
    });

    test('should parse E2EE metrics from snake_case and camelCase maps', () {
      expect(
        E2eeMetricsSnapshot.fromMap({
          'e2ee_sync_batch_total': 1,
          'e2ee_sync_rollback_total': 2,
          'decrypt_failure_total': 3,
        }),
        const E2eeMetricsSnapshot(
          e2eeSyncBatchTotal: 1,
          e2eeSyncRollbackTotal: 2,
          decryptFailureTotal: 3,
        ),
      );

      expect(
        E2eeMetricsSnapshot.fromMap({
          'e2eeSyncBatchTotal': 4,
          'e2eeSyncRollbackTotal': 5,
          'decryptFailureTotal': 6,
        }).toMap(),
        {
          'e2ee_sync_batch_total': 4,
          'e2ee_sync_rollback_total': 5,
          'decrypt_failure_total': 6,
        },
      );
    });

    test('should convert native Dart SDK metrics into Flutter metrics', () {
      final hole = HoleMetricsSnapshot.fromDart(
        const sdk.HoleMetricsSnapshot(
          holeOpenTotal: 1,
          holeHitTotal: 2,
          holeCloseTotal: 3,
          historyFetchTotal: 4,
        ),
      );
      final e2ee = E2eeMetricsSnapshot.fromDart(
        const sdk.E2eeMetricsSnapshot(
          e2eeSyncBatchTotal: 5,
          e2eeSyncRollbackTotal: 6,
          decryptFailureTotal: 7,
        ),
      );

      expect(hole.holeCloseTotal, 3);
      expect(e2ee.decryptFailureTotal, 7);
    });

    test('should convert native Dart SDK messages into Flutter messages', () {
      final timestamp = DateTime.fromMillisecondsSinceEpoch(123456);
      final message = Message.fromDart(
        sdk.Message(
          id: 'm1',
          content: 'hello',
          sender: 'u1',
          recipient: 'u2',
          timestamp: timestamp,
        ),
      );

      expect(message.id, 'm1');
      expect(message.timestamp, 123456);
    });

    test('should convert native Dart SDK dialog pages into Flutter models', () {
      final page = SdkDialogPage.fromDart(
        sdk.SdkDialogPage.fromJson({
          'folder_id': 0,
          'limit': 20,
          'offset': 0,
          'next_offset': null,
          'dialogs': [
            {
              'dialog_id': {
                'app_id': 2026,
                'peer_type': 'chat',
                'peer_id': 9909,
                'key': '2026:chat:9909',
              },
              'app_id': 2026,
              'peer_type': 2,
              'peer_type_name': 'chat',
              'peer_id': 9909,
              'folder_id': 0,
              'top_message': 456,
              'updated_at': 1770000000,
              'unread_count': 3,
              'unread_mentions': 1,
              'unread_reactions': 2,
              'is_pinned': false,
              'is_unread_mark': true,
              'has_draft': false,
              'pinned_order': 0,
              'read_inbox_max': 400,
              'read_outbox_max': 0,
              'pts': 88,
              'ttl_period': 60,
              'notify_mute_until': null,
            }
          ],
        }),
      );

      expect(page.dialogs, hasLength(1));
      expect(page.nextOffset, isNull);
      expect(
          page.dialogs.single.dialogId,
          const SdkDialogId(
            appId: 2026,
            peerType: 'chat',
            peerId: 9909,
            key: '2026:chat:9909',
          ));
      expect(page.dialogs.single.peerTypeName, 'chat');
      expect(page.dialogs.single.unreadCount, 3);
      expect(page.dialogs.single.isUnreadMark, isTrue);
      expect(page.toMap()['dialogs'], hasLength(1));
    });

    test('should decode dialog update events from native Dart SDK payloads',
        () {
      const event = SdkUpdateEvent(
        kind: SdkUpdateEvent.kindDialogUpdated,
        payloadJson:
            '{"kind":"dialog_updated","dialog":{"app_id":2026,"peer_type":1,"peer_id":8808,"top_message":345,"read_inbox_max":300,"read_outbox_max":0,"unread_count":4,"unread_mentions":0,"unread_reactions":1,"pts":91,"folder_id":0,"ttl_period":null,"has_draft":false,"pinned_order":0,"is_pinned":false,"is_unread_mark":true,"notify_mute_until":null,"updated_at":1770000010}}',
      );

      final dialog = event.decodeDialogUpdatedEvent();

      expect(dialog, isNotNull);
      expect(dialog!.appId, 2026);
      expect(dialog.peerType, 1);
      expect(dialog.peerId, 8808);
      expect(dialog.topMessage, 345);
      expect(dialog.readInboxMax, 300);
      expect(dialog.unreadCount, 4);
      expect(dialog.unreadReactions, 1);
      expect(dialog.pts, 91);
      expect(dialog.ttlPeriod, isNull);
      expect(dialog.isUnreadMark, isTrue);
      expect(dialog.notifyMuteUntil, isNull);
      expect(dialog.updatedAt, 1770000010);
      expect(event.isRecoveryEvent, isFalse);
      expect(event.decodeRecoveryEvent(), isNull);
    });
  });
}

/// Registers the `SdkClient — init/shutdown (integration)` test group (moved verbatim out of `main`).
void _registerSdkClientInitShutdownIntegrationTests(bool hasNativeLibrary) {
  // -------------------------------------------------------------------------
  // ── Integration groups (skip when native lib unavailable) ─────────────────
  // -------------------------------------------------------------------------

  group('SdkClient — init/shutdown (integration)', () {
    test('skip: native lib not available on this test host', () {
      // This test documents WHY integration groups below are skipped.
      expect(hasNativeLibrary, isFalse,
          reason: 'Native .dylib not found in test runner search path; '
              'integration tests require flutter test host with bundled lib. '
              'iOS/Android/macOS device & simulator builds carry the native '
              'library automatically — this skip only applies to CI/unit runs.');
    });
  },
      skip: hasNativeLibrary
          ? 'native lib present, this skip is informational only'
          : null);
}

/// Registers the `AuthManager — integration (requires native lib)` test group (moved verbatim out of `main`).
void _registerAuthManagerIntegrationTests(bool hasNativeLibrary) {
  group('AuthManager — integration (requires native lib)', () {
    late SdkClient client;

    setUpAll(() async {
      if (!hasNativeLibrary) return;
      client = SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      await client.initialize();
      await client.authManager.login('test', 'password');
    });

    tearDownAll(() async {
      if (hasNativeLibrary && client.isReady) await client.shutdown();
    });

    test('should login and be authenticated', () async {
      if (!hasNativeLibrary) return;
      expect(client.authManager.isAuthenticated, isTrue);
      expect(client.authManager.token, isNotNull);
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should fail login with invalid credentials', () async {
      if (!hasNativeLibrary) return;
      expect(
        () => client.authManager.login('invalid', 'creds'),
        throwsA(isA<AuthenticationException>()),
      );
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should logout', () async {
      if (!hasNativeLibrary) return;
      await client.authManager.logout();
      expect(client.authManager.isAuthenticated, isFalse);
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should refresh token', () async {
      if (!hasNativeLibrary) return;
      if (!client.authManager.isAuthenticated) {
        await client.authManager.login('test', 'password');
      }
      await client.authManager.refreshToken();
      expect(client.authManager.token, isNotNull);
    }, skip: hasNativeLibrary ? null : 'native lib not available');
  });
}

/// Registers the `FileManager — integration (requires native lib)` test group (moved verbatim out of `main`).
void _registerFileManagerIntegrationTests(bool hasNativeLibrary) {
  group('FileManager — integration (requires native lib)', () {
    late SdkClient client;

    setUpAll(() async {
      if (!hasNativeLibrary) return;
      client = SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      await client.initialize();
      await client.authManager.login('test', 'password');
    });

    tearDownAll(() async {
      if (hasNativeLibrary && client.isReady) await client.shutdown();
    });

    test('should upload file', () async {
      if (!hasNativeLibrary) return;
      final fm = client.fileManager;
      final id = await fm.uploadFile(
        Uint8List.fromList('Hello'.codeUnits),
        'test.txt',
      );
      expect(id, isNotEmpty);
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should upload with progress callback', () async {
      if (!hasNativeLibrary) return;
      final fm = client.fileManager;
      final progress = <double>[];
      await fm.uploadFile(
        Uint8List.fromList(List.generate(1024, (i) => i % 256)),
        'large.txt',
        onProgress: (cur, tot) => progress.add(cur / tot),
      );
      expect(progress, isNotEmpty);
      expect(progress.last, equals(1.0));
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should download file', () async {
      if (!hasNativeLibrary) return;
      final fm = client.fileManager;
      final data = await fm.downloadFile('test-file-id');
      expect(data, isNotNull);
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should download with progress callback', () async {
      if (!hasNativeLibrary) return;
      final fm = client.fileManager;
      final progress = <double>[];
      await fm.downloadFile(
        'test-file-id',
        onProgress: (cur, tot) => progress.add(cur / tot),
      );
      expect(progress, isNotEmpty);
      expect(progress.last, equals(1.0));
    }, skip: hasNativeLibrary ? null : 'native lib not available');
  });
}

/// Registers the `MessagingClient — integration (requires native lib)` test group (moved verbatim out of `main`).
void _registerMessagingClientIntegrationTests(bool hasNativeLibrary) {
  group('MessagingClient — integration (requires native lib)', () {
    late SdkClient client;

    setUpAll(() async {
      if (!hasNativeLibrary) return;
      client = SdkClient(const SdkConfig(apiEndpoint: 'https://api.test.com'));
      await client.initialize();
      await client.authManager.login('test', 'password');
    });

    tearDownAll(() async {
      if (hasNativeLibrary && client.isReady) {
        client.messagingClient.disconnect();
        await client.shutdown();
      }
    });

    test('should connect', () async {
      if (!hasNativeLibrary) return;
      await client.messagingClient.connect();
      expect(client.messagingClient.connectionState,
          equals(ConnectionState.connected));
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should disconnect', () async {
      if (!hasNativeLibrary) return;
      await client.messagingClient.connect();
      client.messagingClient.disconnect();
      expect(client.messagingClient.connectionState,
          equals(ConnectionState.disconnected));
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should send message when connected', () async {
      if (!hasNativeLibrary) return;
      await client.messagingClient.connect();
      await client.messagingClient.sendMessage('Hello', 'recipient');
    }, skip: hasNativeLibrary ? null : 'native lib not available');

    test('should get scoped user message history', () async {
      if (!hasNativeLibrary) return;
      await client.messagingClient.connect();
      final msgs = await client.messagingClient.getUserMessageHistory(
        userId: 'recipient',
      );
      expect(msgs, isA<List<Message>>());
    }, skip: hasNativeLibrary ? null : 'native lib not available');
  });
}
