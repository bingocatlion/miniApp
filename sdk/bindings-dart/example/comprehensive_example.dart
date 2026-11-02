import 'dart:io';
import 'dart:typed_data';
import 'package:mp_sdk/mp_sdk.dart';

/// Comprehensive example demonstrating all Owl SDK features
///
/// This example demonstrates:
/// - SDK initialization and configuration
/// - Authentication with login/logout
/// - File upload/download with progress tracking
/// - Real-time messaging with connection management
/// - Error handling and recovery
/// - Proper resource cleanup
void main() async {
  print('Owl SDK Comprehensive Example');
  print('==================================');

  // Create SDK configuration
  final config = SdkConfig(
    apiEndpoint: 'https://api.example.com',
    storagePath: '/tmp/mp_sdk_demo',
    cacheSizeLimit: 100 * 1024 * 1024, // 100MB
    chunkSize: 1024 * 1024, // 1MB
    enableAutoRetry: true,
  );

  print('Configuration: ${config.apiEndpoint}');
  print(
      'Cache Limit: ${(config.cacheSizeLimit / 1024 / 1024).toStringAsFixed(1)}MB');
  print('Chunk Size: ${(config.chunkSize / 1024).toStringAsFixed(0)}KB');
  print('');

  // Create and initialize SDK client
  final client = SdkClient(config);

  try {
    print('🚀 Initializing SDK...');
    await client.initialize();
    print('✅ SDK initialized successfully');
    print('   Version: ${SdkClient.getVersion()}');
    print('   Ready: ${client.isReady}');
    print('');

    // Test Authentication
    await testAuthentication(client);

    // Test File Operations
    await testFileOperations(client);

    // Test Messaging
    await testMessaging(client);

    print('🎉 All tests completed successfully!');
  } catch (e) {
    print('❌ Error: $e');
  } finally {
    print('');
    print('🔄 Shutting down SDK...');
    client.shutdown();
    print('✅ SDK shutdown complete');
  }
}

/// Test authentication functionality
Future<void> testAuthentication(SdkClient client) async {
  print('🔐 Testing Authentication');
  print('-------------------------');

  final auth = client.authManager;

  // Set up auth state listener
  final authSubscription = auth.authStateStream.listen((isAuthenticated) {
    print(
        '   Auth state changed: ${isAuthenticated ? "Logged in" : "Logged out"}');
  });

  try {
    // Test login
    print('   Attempting login...');
    await auth.login('demo_user', 'demo_password');
    print('   ✅ Login successful');
    print('   Token: ${auth.token?.substring(0, 20)}...');
    print('   Authenticated: ${auth.isAuthenticated}');

    // Test token refresh
    if (auth.needsRefresh) {
      print('   Refreshing token...');
      await auth.refreshToken();
      print('   ✅ Token refreshed');
    }

    // Test logout
    print('   Logging out...');
    await auth.logout();
    print('   ✅ Logout successful');
    print('   Authenticated: ${auth.isAuthenticated}');
  } catch (e) {
    print('   ❌ Authentication error: $e');
  } finally {
    await authSubscription.cancel();
  }

  print('');
}

/// Test file operations with progress tracking
Future<void> testFileOperations(SdkClient client) async {
  print('📁 Testing File Operations');
  print('---------------------------');

  final fileManager = client.fileManager;

  try {
    // Create test file data
    final testData = Uint8List.fromList(
        List.generate(2 * 1024 * 1024, (i) => i % 256) // 2MB test file
        );

    print('   Created test file: ${testData.length} bytes');

    // Test file upload with progress
    print('   Uploading file...');
    String? uploadedFileId;

    uploadedFileId = await fileManager.uploadFile(
      testData,
      'test_file.bin',
      onProgress: (progress) {
        stdout.write('\r   Upload progress: ${progress.progressPercent}%');
      },
    );

    print('\n   ✅ Upload complete: $uploadedFileId');

    // Test file info
    final fileInfo = await fileManager.getFileInfo(uploadedFileId);
    print('   File info: ${fileInfo.filename} (${fileInfo.size} bytes)');

    // Test file download with progress
    print('   Downloading file...');
    final downloadedData = await fileManager.downloadFile(
      uploadedFileId,
      onProgress: (progress) {
        stdout.write('\r   Download progress: ${progress.progressPercent}%');
      },
    );

    print('\n   ✅ Download complete: ${downloadedData.length} bytes');

    // Verify data integrity
    final dataMatches = _compareUint8Lists(testData, downloadedData);
    print('   Data integrity: ${dataMatches ? "✅ PASS" : "❌ FAIL"}');

    // Test large file upload
    print('   Testing large file upload...');
    final largeData = Uint8List.fromList(
        List.generate(5 * 1024 * 1024, (i) => i % 256) // 5MB file
        );

    final largeFileId = await fileManager.uploadLargeFile(
      largeData,
      'large_test_file.bin',
      progressCallback: (current, total) {
        final percent =
            total == 0 ? '0.0' : (current / total * 100).toStringAsFixed(1);
        stdout.write('\r   Large upload progress: $percent%');
      },
    );

    print('\n   ✅ Large file upload complete: $largeFileId');

    // Test cache operations
    print('   Cache size: ${fileManager.getCacheSize()} bytes');
    fileManager.clearCache();
    print('   ✅ Cache cleared');
  } catch (e) {
    print('   ❌ File operation error: $e');
  }

  print('');
}

/// Test messaging functionality
Future<void> testMessaging(SdkClient client) async {
  print('💬 Testing Messaging');
  print('--------------------');

  final messaging = client.messagingClient;

  // Set up message listener
  final messageSubscription = messaging.messageStream.listen((message) {
    print('   📨 Received: "${message.content}" from ${message.sender}');
  });

  // Set up connection state listener
  final connectionSubscription =
      messaging.connectionStateStream.listen((state) {
    print('   🔗 Connection: ${state.description}');
  });

  try {
    // Test connection
    print('   Connecting to messaging service...');
    await messaging.connect();
    print('   ✅ Connected successfully');
    print('   Connection state: ${messaging.connectionState.description}');

    // Wait a moment for connection to stabilize
    await Future.delayed(const Duration(milliseconds: 500));

    // Test sending messages
    print('   Sending test messages...');
    await messaging.sendMessage('Hello from Dart SDK!', 'test_recipient');
    await messaging.sendMessage('This is a test message', 'test_recipient');
    await messaging.sendMessage('SDK demo is working great!', 'test_recipient');

    print('   ✅ Messages sent successfully');

    // Test scoped private message history
    print('   Fetching private message history...');
    final history = await messaging.getUserMessageHistory(
      userId: 'test_recipient',
      limit: 5,
    );
    print('   📜 Private message history (${history.length} messages):');
    for (final msg in history) {
      print('      ${msg.timestamp.toIso8601String()}: ${msg.content}');
    }

    // Wait for any incoming messages
    print('   Waiting for incoming messages...');
    await Future.delayed(const Duration(seconds: 2));

    // Test disconnection
    print('   Disconnecting...');
    messaging.disconnect();
    print('   ✅ Disconnected successfully');
  } catch (e) {
    print('   ❌ Messaging error: $e');
  } finally {
    await messageSubscription.cancel();
    await connectionSubscription.cancel();
  }

  print('');
}

/// Compare two Uint8List for equality
bool _compareUint8Lists(Uint8List a, Uint8List b) {
  if (a.length != b.length) return false;

  for (int i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return false;
  }

  return true;
}

/// Demonstrate error handling scenarios
Future<void> demonstrateErrorHandling() async {
  print('⚠️  Testing Error Handling');
  print('--------------------------');

  final config = SdkConfig(apiEndpoint: 'https://invalid.example.com');
  final client = SdkClient(config);

  try {
    await client.initialize();

    // Test invalid login
    try {
      await client.authManager.login('invalid', 'invalid');
    } catch (e) {
      print('   ✅ Caught expected auth error: ${e.runtimeType}');
    }

    // Test file not found
    try {
      await client.fileManager.downloadFile('nonexistent_file');
    } catch (e) {
      print('   ✅ Caught expected file error: ${e.runtimeType}');
    }

    // Test messaging while disconnected
    try {
      await client.messagingClient.sendMessage('test', 'recipient');
    } catch (e) {
      print('   ✅ Caught expected messaging error: ${e.runtimeType}');
    }
  } finally {
    client.shutdown();
  }

  print('');
}
