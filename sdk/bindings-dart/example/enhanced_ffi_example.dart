import 'dart:typed_data';
import 'package:mp_sdk/mp_sdk.dart';

/// Enhanced FFI example demonstrating the comprehensive Owl SDK
/// with proper FFI integration, type safety, async support, and memory management.
Future<void> main() async {
  print('🚀 Owl SDK Enhanced FFI Example');
  print('===================================');

  // Create SDK configuration
  final config = SdkConfig(
    apiEndpoint: 'https://api.owl.example.com',
    storagePath: './sdk_storage',
    cacheSizeLimit: 50 * 1024 * 1024, // 50MB
    chunkSize: 512 * 1024, // 512KB
    enableAutoRetry: true,
  );

  // Create and initialize SDK client
  final client = SdkClient(config);

  try {
    print('\n📱 Initializing SDK...');
    await client.initialize();

    if (client.isReady) {
      print('✅ SDK initialized successfully');

      // Get version information
      final version = await client.getVersion();
      final gitSha = await client.getGitSha();
      print('📦 SDK Version: $version');
      print('🔧 Git SHA: $gitSha');
    } else {
      print('❌ SDK initialization failed');
      return;
    }

    // Demonstrate authentication
    await demonstrateAuthentication(client);

    // Demonstrate file operations
    await demonstrateFileOperations(client);

    // Demonstrate messaging
    await demonstrateMessaging(client);

    // Demonstrate error handling
    await demonstrateErrorHandling(client);

    // Demonstrate async operations with streams
    await demonstrateStreamOperations(client);
  } catch (e) {
    print('❌ Error: $e');
  } finally {
    // Proper resource cleanup
    print('\n🧹 Cleaning up resources...');
    await client.shutdown();
    client.dispose();
    print('✅ Cleanup complete');
  }
}

/// Demonstrate authentication functionality
Future<void> demonstrateAuthentication(SdkClient client) async {
  print('\n🔐 Authentication Demo');
  print('======================');

  final authManager = client.authManager;

  try {
    // Check initial authentication state
    final isInitiallyAuthenticated = await authManager.isAuthenticated();
    print('Initial authentication state: $isInitiallyAuthenticated');

    // Attempt login
    print('🔑 Attempting login...');
    await authManager.login('demo_user', 'demo_password');
    print('✅ Login successful');

    // Check authentication state after login
    final isAuthenticated = await authManager.isAuthenticated();
    print('Authentication state after login: $isAuthenticated');

    // Get authentication token
    final token = await authManager.getToken();
    if (token != null) {
      print('🎫 Token received: ${token.substring(0, 20)}...');
    }

    // Get current user
    final currentUser = await authManager.getCurrentUser();
    print('👤 Current user: $currentUser');

    // Refresh token
    print('🔄 Refreshing token...');
    await authManager.refreshToken();
    print('✅ Token refreshed');
  } catch (e) {
    print('❌ Authentication error: $e');
  }
}

/// Demonstrate file operations
Future<void> demonstrateFileOperations(SdkClient client) async {
  print('\n📁 File Operations Demo');
  print('=======================');

  final fileManager = client.fileManager;

  try {
    // Create sample file data
    final sampleData = Uint8List.fromList(
        'Hello, Owl SDK! This is a sample file for testing.'.codeUnits);

    // Upload file with progress tracking
    print('📤 Uploading file...');
    String? fileId;

    try {
      fileId = await fileManager.uploadLargeFile(
        sampleData,
        'sample.txt',
        progressCallback: (current, total) {
          final percent = (current / total * 100).toStringAsFixed(1);
          print('  Upload progress: $percent% ($current/$total bytes)');
        },
      );
      print('✅ File uploaded successfully. ID: $fileId');
    } catch (e) {
      print('❌ Upload failed: $e');
      return;
    }

    // Download file with progress tracking
    print('📥 Downloading file...');
    try {
      final downloadedData = await fileManager.downloadFile(
        fileId,
        progressCallback: (current, total) {
          final percent = (current / total * 100).toStringAsFixed(1);
          print('  Download progress: $percent% ($current/$total bytes)');
        },
      );

      final downloadedText = String.fromCharCodes(downloadedData);
      print('✅ File downloaded successfully');
      print('📄 Content: $downloadedText');

      // Verify data integrity
      if (downloadedText == String.fromCharCodes(sampleData)) {
        print('✅ Data integrity verified');
      } else {
        print('❌ Data integrity check failed');
      }
    } catch (e) {
      print('❌ Download failed: $e');
    }

    // Demonstrate cache operations
    print('\n💾 Cache Operations');
    final cacheSize = await fileManager.getCacheSize();
    print('Current cache size: $cacheSize bytes');

    print('🧹 Clearing cache...');
    await fileManager.clearCache();

    final newCacheSize = await fileManager.getCacheSize();
    print('Cache size after clearing: $newCacheSize bytes');
  } catch (e) {
    print('❌ File operations error: $e');
  }
}

/// Demonstrate messaging functionality
Future<void> demonstrateMessaging(SdkClient client) async {
  print('\n💬 Messaging Demo');
  print('==================');

  final messagingClient = client.messagingClient;

  try {
    // Set up stream listeners.
    final messageSubscription = messagingClient.messageStream.listen((message) {
      print('📨 Received message: ${message.content} from ${message.sender}');
    });

    final connectionSubscription =
        messagingClient.connectionStateStream.listen((state) {
      print('🔗 Connection state changed: ${state.name}');
    });

    // Connect to messaging service
    print('🔌 Connecting to messaging service...');
    await messagingClient.connect();

    final connectionState = await messagingClient.getConnectionState();
    print('Connection state: ${connectionState.name}');

    // Send a message
    if (connectionState == ConnectionState.connected) {
      print('📤 Sending message...');
      await messagingClient.sendMessage(
          'Hello from Dart SDK!', 'recipient_user');
      print('✅ Message sent');
    }

    // Get scoped private history. This enters the core hole-aware history path
    // when the native protocol runtime has been configured.
    final messages = await messagingClient.getUserMessageHistory(
      userId: 'recipient_user',
      limit: 10,
    );
    print('📚 Private message history (${messages.length} messages):');
    for (final message in messages) {
      print('  - ${message.sender} → ${message.recipient}: ${message.content}');
    }

    // Simulate receiving a message
    print('🎭 Simulating received message...');
    messagingClient.simulateReceiveMessage(
      Message.withDateTime(
        id: 'sim_msg_1',
        content: 'Hello from server!',
        sender: 'server',
        recipient: 'demo_user',
        timestamp: DateTime.now(),
      ),
    );

    // Wait a bit for async operations
    await Future.delayed(const Duration(milliseconds: 100));

    // Disconnect
    print('🔌 Disconnecting...');
    await messagingClient.disconnect();
    await messageSubscription.cancel();
    await connectionSubscription.cancel();
  } catch (e) {
    print('❌ Messaging error: $e');
  }
}

/// Demonstrate error handling
Future<void> demonstrateErrorHandling(SdkClient client) async {
  print('\n⚠️  Error Handling Demo');
  print('========================');

  // Test various error conditions
  try {
    print('Testing invalid authentication...');
    await client.authManager.login('invalid_user', 'wrong_password');
  } on AuthenticationError catch (e) {
    print('✅ Caught AuthenticationError: $e');
  } catch (e) {
    print('❌ Unexpected error: $e');
  }

  try {
    print('Testing file operation without authentication...');
    await client.authManager.logout();

    final sampleData = Uint8List.fromList('test'.codeUnits);
    await client.fileManager.uploadLargeFile(sampleData, 'test.txt');
  } on AuthenticationError catch (e) {
    print('✅ Caught AuthenticationError: $e');
  } catch (e) {
    print('❌ Unexpected error: $e');
  }

  try {
    print('Testing messaging without connection...');
    await client.messagingClient.disconnect();
    await client.messagingClient.sendMessage('test', 'user');
  } on NetworkError catch (e) {
    print('✅ Caught NetworkError: $e');
  } catch (e) {
    print('❌ Unexpected error: $e');
  }
}

/// Demonstrate Stream-based async operations
Future<void> demonstrateStreamOperations(SdkClient client) async {
  print('\n🌊 Stream Operations Demo');
  print('=========================');

  final messagingClient = client.messagingClient;

  try {
    // Re-authenticate for this demo
    await client.authManager.login('demo_user', 'demo_password');

    // Set up stream listeners
    print('📡 Setting up stream listeners...');

    // Listen to message stream
    final messageSubscription = messagingClient.messageStream.listen(
      (message) {
        print(
            '🔔 Stream: New message from ${message.sender}: ${message.content}');
      },
      onError: (error) {
        print('❌ Stream error: $error');
      },
    );

    // Listen to connection state stream
    final connectionSubscription = messagingClient.connectionStateStream.listen(
      (state) {
        print('🔗 Stream: Connection state changed to ${state.name}');
      },
    );

    // Connect and send messages
    await messagingClient.connect();

    // Send multiple messages to demonstrate stream functionality
    for (int i = 1; i <= 3; i++) {
      await messagingClient.sendMessage(
          'Stream message $i', 'stream_recipient');
      await Future.delayed(const Duration(milliseconds: 100));
    }

    // Simulate receiving messages
    for (int i = 1; i <= 2; i++) {
      messagingClient.simulateReceiveMessage(
        Message.withDateTime(
          id: 'stream_msg_$i',
          content: 'Stream response $i',
          sender: 'stream_sender',
          recipient: 'demo_user',
          timestamp: DateTime.now(),
        ),
      );
      await Future.delayed(const Duration(milliseconds: 50));
    }

    // Wait for stream events to process
    await Future.delayed(const Duration(milliseconds: 200));

    // Clean up subscriptions
    await messageSubscription.cancel();
    await connectionSubscription.cancel();

    print('✅ Stream operations completed');
  } catch (e) {
    print('❌ Stream operations error: $e');
  }
}
