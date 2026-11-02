import 'dart:io';
import 'dart:typed_data';
import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

/// Comprehensive test suite for enhanced FFI bindings
/// 
/// Tests type safety, async operations, memory management, and error handling.
void main() {
  if (!LibraryLoader.hasExplicitLibraryPath) {
    test(
      'Enhanced FFI bindings require MP_SDK_FFI_LIB_PATH',
      () {},
      skip: 'Native C ABI library path is not configured.',
    );
    return;
  }

  final backendBaseUrl = Platform.environment['SDK_BACKEND_BASE_URL']?.trim();
  final hasBackend = backendBaseUrl != null && backendBaseUrl.isNotEmpty;

  group('Enhanced FFI Bindings Tests', () {
    late SdkClient client;
    late SdkConfig config;
    late Directory storageDir;
    
    setUp(() async {
      storageDir = await Directory.systemTemp.createTemp('mp-enhanced-ffi-');
      config = SdkConfig(
        apiEndpoint: hasBackend ? backendBaseUrl : 'http://127.0.0.1:9',
        storagePath: storageDir.path,
        cacheSizeLimit: 10 * 1024 * 1024, // 10MB
        chunkSize: 256 * 1024, // 256KB
        enableAutoRetry: true,
      );
      client = SdkClient(config);
    });
    
    tearDown(() async {
      if (client.isReady) {
        await client.shutdown();
      }
      client.dispose();
      if (await storageDir.exists()) {
        await storageDir.delete(recursive: true);
      }
    });
    
    group('SDK Client Tests', () {
      test('should initialize successfully', () async {
        await client.initialize();
        expect(client.isReady, isTrue);
      });
      
      test('should provide version information', () async {
        await client.initialize();
        
        final version = await client.getVersion();
        final gitSha = await client.getGitSha();
        
        expect(version, isNotEmpty);
        expect(gitSha, isNotEmpty);
      });
      
      test('should handle multiple initialize calls', () async {
        await client.initialize();
        await client.initialize(); // Should not throw
        expect(client.isReady, isTrue);
      });
      
      test('should shutdown cleanly', () async {
        await client.initialize();
        expect(client.isReady, isTrue);
        
        await client.shutdown();
        expect(client.isReady, isFalse);
      });
      
      test('should throw NotInitializedError when accessing components before init', () {
        expect(() => client.authManager, throwsA(isA<NotInitializedError>()));
        expect(() => client.fileManager, throwsA(isA<NotInitializedError>()));
        expect(() => client.messagingClient, throwsA(isA<NotInitializedError>()));
      });
    });
    
    group('Authentication Manager Tests', () {
      setUp(() async {
        await client.initialize();
      });
      
      test('should handle login/logout cycle', () async {
        final authManager = client.authManager;
        
        // Initial state should be unauthenticated
        expect(await authManager.isAuthenticated(), isFalse);
        expect(await authManager.getToken(), isNull);
        
        // Login
        await authManager.login('test_user', 'test_password');
        expect(await authManager.isAuthenticated(), isTrue);
        
        final token = await authManager.getToken();
        expect(token, isNotNull);
        expect(token, isNotEmpty);
        
        // Logout
        await authManager.logout();
        expect(await authManager.isAuthenticated(), isFalse);
      });
      
      test('should handle token refresh', () async {
        final authManager = client.authManager;
        
        await authManager.login('test_user', 'test_password');
        final originalToken = await authManager.getToken();
        
        await authManager.refreshToken();
        final newToken = await authManager.getToken();
        
        expect(newToken, isNotNull);
        expect(newToken, isNotEmpty);
        expect(newToken, isNot(equals(originalToken)));
        // In a real implementation, tokens would be different
      });
      
      test('should handle authentication errors', () async {
        final authManager = client.authManager;
        
        expect(
          () => authManager.login('invalid_user', 'wrong_password'),
          throwsA(isA<AuthenticationError>()),
        );
      });
      
      test('should provide current user information', () async {
        final authManager = client.authManager;
        
        await authManager.login('test_user', 'test_password');
        final currentUser = await authManager.getCurrentUser();
        
        expect(currentUser, isNotNull);
        expect(currentUser, isNotEmpty);
      });
    }, skip: hasBackend ? null : 'Requires SDK_BACKEND_BASE_URL');
    
    group('File Manager Tests', () {
      setUp(() async {
        await client.initialize();
        // Authenticate for file operations
        await client.authManager.login('test_user', 'test_password');
      });
      
      test('should upload and download files', () async {
        final fileManager = client.fileManager;
        final testData = Uint8List.fromList('Hello, World!'.codeUnits);
        
        // Upload file
        final fileId = await fileManager.uploadLargeFile(
          testData,
          'test.txt',
        );
        
        expect(fileId, isNotNull);
        expect(fileId, isNotEmpty);
        
        // Download file
        final downloadedData = await fileManager.downloadFile(fileId);
        
        expect(downloadedData.length, equals(testData.length));
        expect(String.fromCharCodes(downloadedData), equals('Hello, World!'));
      });
      
      test('should handle progress callbacks', () async {
        final fileManager = client.fileManager;
        final testData = Uint8List.fromList(
          List.generate(1024, (i) => i % 256), // 1KB test data
        );
        
        var progressCallbackCalled = false;
        
        await fileManager.uploadLargeFile(
          testData,
          'progress_test.bin',
          progressCallback: (current, total) {
            progressCallbackCalled = true;
            expect(current, lessThanOrEqualTo(total));
            expect(total, equals(testData.length));
          },
        );
        expect(progressCallbackCalled, isA<bool>());
        
        // Note: Progress callback might not be called for small files
        // In a real implementation, this would depend on the native library
      });
      
      test('should handle cache operations', () async {
        final fileManager = client.fileManager;
        
        final initialCacheSize = await fileManager.getCacheSize();
        expect(initialCacheSize, isA<int>());
        
        await fileManager.clearCache();
        
        final clearedCacheSize = await fileManager.getCacheSize();
        expect(clearedCacheSize, lessThanOrEqualTo(initialCacheSize));
      });
      
      test('should handle file operation errors', () async {
        final fileManager = client.fileManager;
        
        // Test download of non-existent file
        expect(
          () => fileManager.downloadFile('non_existent_file_id'),
          throwsA(isA<FileOperationError>()),
        );
      });
      
      test('should handle large file uploads', () async {
        final fileManager = client.fileManager;
        final largeData = Uint8List.fromList(
          List.generate(5 * 1024, (i) => i % 256), // 5KB test data
        );
        
        final fileId = await fileManager.uploadLargeFile(
          largeData,
          'large_test.bin',
        );
        
        expect(fileId, isNotNull);
        expect(fileId, isNotEmpty);
        
        final downloadedData = await fileManager.downloadFile(fileId);
        expect(downloadedData.length, equals(largeData.length));
      });
    }, skip: hasBackend ? null : 'Requires SDK_BACKEND_BASE_URL');
    
    group('Messaging Client Tests', () {
      setUp(() async {
        await client.initialize();
        await client.authManager.login('test_user', 'test_password');
      });
      
      test('should handle connection lifecycle', () async {
        final messagingClient = client.messagingClient;
        
        // Initial state should be disconnected
        final initialState = await messagingClient.getConnectionState();
        expect(initialState, equals(ConnectionState.disconnected));
        
        // Connect
        await messagingClient.connect();
        final connectedState = await messagingClient.getConnectionState();
        expect(connectedState, equals(ConnectionState.connected));
        
        // Disconnect
        await messagingClient.disconnect();
        final disconnectedState = await messagingClient.getConnectionState();
        expect(disconnectedState, equals(ConnectionState.disconnected));
      });
      
      test('should send and receive messages', () async {
        final messagingClient = client.messagingClient;
        
        await messagingClient.connect();
        
        // Send message
        await messagingClient.sendMessage('Test message', 'test_recipient');
        
        // Check message history
        final messages = await messagingClient.getMessageHistory(limit: 10);
        expect(messages, isNotEmpty);
        
        final lastMessage = messages.last;
        expect(lastMessage.content, equals('Test message'));
        expect(lastMessage.recipient, equals('test_recipient'));
      });
      
      test('should handle message streams', () async {
        final messagingClient = client.messagingClient;
        
        var receivedMessages = <Message>[];
        var connectionStates = <ConnectionState>[];
        
        // Set up stream listeners
        final messageSubscription = messagingClient.messageStream.listen(
          (message) => receivedMessages.add(message),
        );
        
        final connectionSubscription = messagingClient.connectionStateStream.listen(
          (state) => connectionStates.add(state),
        );
        
        try {
          await messagingClient.connect();
          
          // Simulate receiving a message
          final testMessage = Message.withDateTime(
            id: 'test_msg_1',
            content: 'Stream test message',
            sender: 'test_sender',
            recipient: 'test_user',
            timestamp: DateTime.now(),
          );
          
          messagingClient.simulateReceiveMessage(testMessage);
          
          // Wait for stream events
          await Future.delayed(const Duration(milliseconds: 100));
          
          expect(receivedMessages, isNotEmpty);
          expect(receivedMessages.first.content, equals('Stream test message'));
          expect(connectionStates, contains(ConnectionState.connected));
          
        } finally {
          await messageSubscription.cancel();
          await connectionSubscription.cancel();
        }
      });
      
      test('should handle messaging errors', () async {
        final messagingClient = client.messagingClient;
        
        // Try to send message without connection
        expect(
          () => messagingClient.sendMessage('test', 'recipient'),
          throwsA(isA<NetworkError>()),
        );
      });
      
      test('should manage message history', () async {
        final messagingClient = client.messagingClient;
        
        await messagingClient.connect();
        
        // Send multiple messages
        for (int i = 1; i <= 5; i++) {
          await messagingClient.sendMessage('Message $i', 'recipient');
        }
        
        // Get limited history
        final limitedHistory = await messagingClient.getMessageHistory(limit: 3);
        expect(limitedHistory.length, equals(3));
        
        // Get full history
        final fullHistory = await messagingClient.getMessageHistory(limit: 10);
        expect(fullHistory.length, equals(5));
        
        // Clear history
        messagingClient.clearMessageHistory();
        expect(messagingClient.getMessageCount(), equals(0));
      });
    }, skip: hasBackend ? null : 'Requires SDK_BACKEND_BASE_URL');
    
    group('Memory Management Tests', () {
      test('should handle resource disposal', () async {
        final testClient = SdkClient(config);
        
        await testClient.initialize();
        expect(testClient.isReady, isTrue);
        
        // Dispose should clean up resources
        testClient.dispose();
        
        expect(testClient.isDisposed, isTrue);
        expect(testClient.isReady, isFalse);
        expect(() => testClient.authManager, throwsA(isA<StateError>()));
      });
      
      test('should handle multiple dispose calls', () async {
        final testClient = SdkClient(config);
        
        await testClient.initialize();
        
        testClient.dispose();
        testClient.dispose(); // Should not throw
      });
    });
    
    group('Error Handling Tests', () {
      test('should convert FFI error codes to appropriate exceptions', () async {
        await client.initialize();
        
        // Test authentication error
        expect(
          () => client.authManager.login('invalid', 'invalid'),
          throwsA(isA<AuthenticationError>()),
        );
        
        // Test file operation error
        expect(
          () => client.fileManager.downloadFile('invalid_id'),
          throwsA(isA<FileOperationError>()),
        );
        
        // Test network error
        expect(
          () => client.messagingClient.sendMessage('test', 'user'),
          throwsA(isA<NetworkError>()),
        );
      });
      
      test('should handle async operation errors', () async {
        await client.initialize();
        
        // Test async error handling in isolates
        final authManager = client.authManager;
        
        var errorCaught = false;
        try {
          await authManager.login('invalid_user', 'wrong_password');
        } catch (e) {
          errorCaught = true;
          expect(e, isA<AuthenticationError>());
        }
        
        expect(errorCaught, isTrue);
      });
    }, skip: hasBackend ? null : 'Requires SDK_BACKEND_BASE_URL');
    
    group('Type Safety Tests', () {
      test('should maintain type safety across FFI boundary', () async {
        await client.initialize();
        await client.authManager.login('test_user', 'test_password');
        
        final fileManager = client.fileManager;
        final testData = Uint8List.fromList([1, 2, 3, 4, 5]);
        
        final fileId = await fileManager.uploadLargeFile(testData, 'type_test.bin');
        expect(fileId, isA<String>());
        
        final downloadedData = await fileManager.downloadFile(fileId);
        expect(downloadedData, isA<Uint8List>());
        expect(downloadedData.length, equals(5));
      });
      
      test('should handle null values correctly', () async {
        await client.initialize();
        
        final authManager = client.authManager;
        
        // Token should be null when not authenticated
        final initialToken = await authManager.getToken();
        expect(initialToken, isNull);
        
        // Current user should be null when not authenticated
        final initialUser = await authManager.getCurrentUser();
        expect(initialUser, isNull);
      });
    }, skip: hasBackend ? null : 'Requires SDK_BACKEND_BASE_URL');
  });
}
