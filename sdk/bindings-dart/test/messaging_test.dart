import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:mp_sdk/src/auth.dart';
import 'package:mp_sdk/src/error.dart';
import 'package:mp_sdk/src/library_loader.dart';
import 'package:mp_sdk/src/messaging.dart';
import 'package:mp_sdk/src/types.dart' show StorageBackendType;

void main() {
  group('parseBackendApiErrorCode', () {
    test('preserves an explicit backend 501 response code', () {
      expect(
        parseBackendApiErrorCode(
          'Backend API error: API error: 501 - report is not implemented',
        ),
        equals(501),
      );
    });
  });

  group('MessagingClient', () {
    late AuthManager authManager;
    late MessagingClient messagingClient;

    setUp(() {
      authManager = AuthManager('https://api.example.com');
      messagingClient = MessagingClient('https://api.example.com', authManager);
    });

    test('should create messaging client', () {
      expect(messagingClient.apiEndpoint, equals('https://api.example.com'));
      expect(messagingClient.authManager, equals(authManager));
      expect(
        messagingClient.preferredStorageBackend,
        equals(StorageBackendType.platformDefault),
      );
      expect(messagingClient.storagePath, isNull);
    });

    test('should retain persistent updates storage config', () {
      final configuredClient = MessagingClient(
        'https://api.example.com',
        authManager,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: '/tmp/mp-dart-sdk-storage',
      );

      expect(configuredClient.preferredStorageBackend,
          equals(StorageBackendType.sqlite));
      expect(
          configuredClient.storagePath, equals('/tmp/mp-dart-sdk-storage'));
    });

    test('should start with disconnected state', () async {
      final state = await messagingClient.getConnectionState();
      expect(state, equals(ConnectionState.disconnected));
    });

    test('should have empty message history initially', () async {
      final history = await messagingClient.getMessageHistory(limit: 10);
      expect(history, isEmpty);
      expect(messagingClient.getMessageCount(), equals(0));
    });

    test('should expose scoped user history API', () async {
      final history = await messagingClient.getUserMessageHistory(
        userId: ' user-1 ',
        limit: 10,
      );
      expect(history, isEmpty);
      expect(
        () => messagingClient.getUserMessageHistory(userId: '   '),
        throwsA(isA<InvalidInputError>()),
      );
    });

    test('protocol runtime APIs fail closed without native library', () async {
      if (LibraryLoader.hasExplicitLibraryPath) {
        markTestSkipped('native library is configured');
        return;
      }
      await expectLater(
        () => messagingClient.configureProtocolRuntimeWithStorage(
          userId: '1001',
          accessToken: 'token',
          preferredStorageBackend: StorageBackendType.memory,
        ),
        throwsA(isA<ConfigurationError>()),
      );
      await expectLater(
        () => messagingClient.configureProtocolRuntimeWithStorage(
          userId: '   ',
          accessToken: 'token',
        ),
        throwsA(isA<InvalidInputError>()),
      );
      await expectLater(
        () => messagingClient.configureProtocolRuntimeWithStorage(
          userId: '1001',
          accessToken: '   ',
        ),
        throwsA(isA<InvalidInputError>()),
      );
      await expectLater(
        messagingClient.getUpdatesStorageBackendName(),
        throwsA(isA<ConfigurationError>()),
      );
      expect(
        await messagingClient.getHoleMetricsSnapshot(),
        equals(const HoleMetricsSnapshot.zero()),
      );
      expect(
        await messagingClient.getE2eeMetricsSnapshot(),
        equals(const E2eeMetricsSnapshot.zero()),
      );
    });

    test('hole metrics snapshot decodes native json shape', () {
      final snapshot = HoleMetricsSnapshot.fromJson({
        'hole_open_total': 1,
        'hole_hit_total': 2,
        'hole_close_total': 3,
        'history_fetch_total': 4,
      });

      expect(snapshot.holeOpenTotal, 1);
      expect(snapshot.holeHitTotal, 2);
      expect(snapshot.holeCloseTotal, 3);
      expect(snapshot.historyFetchTotal, 4);
      expect(snapshot.toJson(), {
        'hole_open_total': 1,
        'hole_hit_total': 2,
        'hole_close_total': 3,
        'history_fetch_total': 4,
      });
    });

    test('e2ee metrics snapshot decodes native json shape', () {
      final snapshot = E2eeMetricsSnapshot.fromJson({
        'e2ee_sync_batch_total': 5,
        'e2ee_sync_rollback_total': 6,
        'decrypt_failure_total': 7,
      });

      expect(snapshot.e2eeSyncBatchTotal, 5);
      expect(snapshot.e2eeSyncRollbackTotal, 6);
      expect(snapshot.decryptFailureTotal, 7);
      expect(snapshot.toJson(), {
        'e2ee_sync_batch_total': 5,
        'e2ee_sync_rollback_total': 6,
        'decrypt_failure_total': 7,
      });
    });

    test('native storage backend diagnostics are available', () async {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        markTestSkipped('MP_SDK_FFI_LIB_PATH is not set');
        return;
      }

      final backendName = await messagingClient.getUpdatesStorageBackendName();
      expect(backendName, isNotEmpty);
      expect(
        backendName,
        isIn(['memory', 'rusqlite', 'redb', 'indexeddb', 'sqlite_wasm']),
      );
      expect(await messagingClient.getHoleMetricsSnapshot(),
          equals(const HoleMetricsSnapshot.zero()));
      expect(await messagingClient.getE2eeMetricsSnapshot(),
          equals(const E2eeMetricsSnapshot.zero()));
    });

    test('should_preserveNativeDetail_when_rawClientIsNotConfigured', () async {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        markTestSkipped('MP_SDK_FFI_LIB_PATH is not set');
        return;
      }

      const request = <int>[
        0x08,
        0xa9,
        0x46,
        0x12,
        0x01,
        0x78,
        0x52,
        0x01,
        0x01,
      ];
      await expectLater(
        messagingClient.initConnectionRaw(Uint8List.fromList(request)),
        throwsA(
          isA<OperationCancelledError>().having(
            (error) => error.message,
            'message',
            equals('Operation cancelled: SDK not initialized'),
          ),
        ),
      );
    });

    test('should_useConfiguredRuntime_when_rawClientInvokesInitConnection',
        () async {
      if (!LibraryLoader.hasExplicitLibraryPath) {
        markTestSkipped('MP_SDK_FFI_LIB_PATH is not set');
        return;
      }

      await messagingClient.configureProtocolRuntimeWithStorage(
        userId: '1001',
        accessToken: 'AUTH_JSON:{"type":"auth"}',
        serverUrl: 'ws://127.0.0.1:1',
        preferredStorageBackend: StorageBackendType.memory,
        appId: 9,
      );

      const request = <int>[
        0x08, 0xa9, 0x46,
        0x12, 0x01, 0x78,
        0x52, 0x01, 0x01,
      ];
      await expectLater(
        messagingClient.initConnectionRaw(Uint8List.fromList(request)),
        throwsA(isA<NetworkError>()),
      );
    });

    test('protocol runtime validates input before native transport', () async {
      await expectLater(
        () => messagingClient.configureProtocolRuntimeWithStorage(
          userId: '   ',
          accessToken: 'token',
        ),
        throwsA(isA<InvalidInputError>()),
      );
      await expectLater(
        () => messagingClient.configureProtocolRuntimeWithStorage(
          userId: '1001',
          accessToken: '   ',
        ),
        throwsA(isA<InvalidInputError>()),
      );
    });

    test('should simulate receiving messages', () {
      Message? receivedMessage;
      messagingClient.setMessageListener((message) {
        receivedMessage = message;
      });

      final testMessage = Message.withDateTime(
        id: 'test_id',
        content: 'Hello, World!',
        sender: 'alice',
        recipient: 'bob',
        timestamp: DateTime.now(),
      );

      messagingClient.simulateReceiveMessage(testMessage);

      expect(receivedMessage, isNotNull);
      expect(receivedMessage!.content, equals('Hello, World!'));
      expect(messagingClient.getMessageCount(), equals(1));
    });

    test('should notify connection state changes', () async {
      ConnectionState? lastState;
      messagingClient.setConnectionStateListener((state) {
        lastState = state;
      });

      // This would normally trigger connection state changes
      // but since we don't have real FFI implementation, we test the API
      expect(lastState, isNull);
    });

    test('should clear message history', () {
      final testMessage = Message.withDateTime(
        id: 'test_id',
        content: 'Test message',
        sender: 'alice',
        recipient: 'bob',
        timestamp: DateTime.now(),
      );

      messagingClient.simulateReceiveMessage(testMessage);
      expect(messagingClient.getMessageCount(), equals(1));

      messagingClient.clearMessageHistory();
      expect(messagingClient.getMessageCount(), equals(0));
    });

    test('should create message with DateTime', () {
      final now = DateTime.now();
      final message = Message.withDateTime(
        id: 'test_id',
        content: 'Test content',
        sender: 'alice',
        recipient: 'bob',
        timestamp: now,
      );

      expect(message.id, equals('test_id'));
      expect(message.content, equals('Test content'));
      expect(message.sender, equals('alice'));
      expect(message.recipient, equals('bob'));
      expect(message.timestampAsDateTime.millisecondsSinceEpoch,
          equals(now.millisecondsSinceEpoch));
    });

    test('should handle message equality', () {
      final message1 = Message(
        id: 'test_id',
        content: 'Test content',
        sender: 'alice',
        recipient: 'bob',
        timestamp: DateTime.fromMillisecondsSinceEpoch(1234567890),
      );

      final message2 = Message(
        id: 'test_id',
        content: 'Test content',
        sender: 'alice',
        recipient: 'bob',
        timestamp: DateTime.fromMillisecondsSinceEpoch(1234567890),
      );

      final message3 = Message(
        id: 'different_id',
        content: 'Test content',
        sender: 'alice',
        recipient: 'bob',
        timestamp: DateTime.fromMillisecondsSinceEpoch(1234567890),
      );

      expect(message1, equals(message2));
      expect(message1, isNot(equals(message3)));
      expect(message1.hashCode, equals(message2.hashCode));
    });
  });
}
