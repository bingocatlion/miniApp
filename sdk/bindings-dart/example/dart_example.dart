import 'dart:io';
import 'dart:typed_data';
import 'package:mp_sdk/mp_sdk.dart';

/// Pure Dart example demonstrating Owl SDK usage
/// 
/// This example shows how to use the SDK in a non-Flutter Dart application.
/// It demonstrates authentication, file operations, and messaging functionality.
void main() async {
  print('Owl SDK Dart Example');
  print('========================');
  
  // Create SDK configuration
  final config = SdkConfig(
    apiEndpoint: 'https://api.example.com',
    storagePath: '/tmp/mp_sdk',
    cacheSizeLimit: 50 * 1024 * 1024, // 50MB
    chunkSize: 512 * 1024, // 512KB
    enableAutoRetry: true,
  );
  
  print('SDK Configuration:');
  print('  API Endpoint: ${config.apiEndpoint}');
  print('  Storage Path: ${config.storagePath}');
  print('  Cache Size Limit: ${config.cacheSizeLimit} bytes');
  print('  Chunk Size: ${config.chunkSize} bytes');
  print('  Auto Retry: ${config.enableAutoRetry}');
  print('');
  
  // Create SDK client
  print('Creating SDK client...');
  final client = SdkClient(config);
  
  try {
    // Initialize SDK (this would normally connect to native libraries)
    print('Initializing SDK...');
    // Note: This will fail in the current implementation due to missing native libraries
    // but demonstrates the API structure
    
    try {
      await client.initialize();
      print('✓ SDK initialized successfully');
    } catch (e) {
      print('✗ SDK initialization failed (expected without native libraries): $e');
      print('  Continuing with API demonstration...');
    }
    
    // Demonstrate SDK information
    print('');
    print('SDK Information:');
    print('  Version: ${SdkClient.getVersion()}');
    print('  Git SHA: ${SdkClient.getGitSha()}');
    print('  Ready: ${client.isReady}');
    print('');
    
    // Demonstrate configuration and types
    await demonstrateTypes();
    
    // Demonstrate error handling
    await demonstrateErrorHandling();
    
    print('Example completed successfully!');
    
  } finally {
    // Always shutdown the client
    print('Shutting down SDK...');
    client.shutdown();
    print('✓ SDK shutdown complete');
  }
}

/// Demonstrate SDK types and data structures
Future<void> demonstrateTypes() async {
  print('Demonstrating SDK Types:');
  print('------------------------');
  
  // Message example
  final message = Message(
    id: 'msg_123',
    content: 'Hello from Dart SDK!',
    sender: 'dart_example',
    recipient: 'test_user',
    timestamp: DateTime.now(),
  );
  
  print('Message: ${message.content}');
  print('  ID: ${message.id}');
  print('  From: ${message.sender} → To: ${message.recipient}');
  print('  Time: ${message.timestamp}');
  
  // Convert to/from map
  final messageMap = message.toMap();
  final restoredMessage = Message.fromMap(messageMap);
  print('  Serialization test: ${message == restoredMessage ? "✓ PASS" : "✗ FAIL"}');
  
  // Connection state example
  print('');
  print('Connection States:');
  for (final state in ConnectionState.values) {
    print('  ${state.name}: ${state.description} (Active: ${state.isActive})');
  }
  
  // Progress info example
  print('');
  print('Progress Example:');
  final progress = ProgressInfo(current: 750, total: 1000);
  print('  Progress: ${progress.current}/${progress.total} (${progress.progressPercent}%)');
  print('  Complete: ${progress.isComplete}');
  
  // File info example
  final fileInfo = FileInfo(
    id: 'file_456',
    filename: 'example.txt',
    size: 1024,
    mimeType: 'text/plain',
    uploadedAt: DateTime.now(),
  );
  
  print('');
  print('File Info:');
  print('  Name: ${fileInfo.filename}');
  print('  Size: ${fileInfo.size} bytes');
  print('  Type: ${fileInfo.mimeType}');
  print('  Uploaded: ${fileInfo.uploadedAt}');
  
  // Token info example
  final tokenInfo = TokenInfo(
    accessToken: 'example_access_token',
    refreshToken: 'example_refresh_token',
    expiresAt: DateTime.now().add(const Duration(hours: 1)),
    tokenType: 'Bearer',
  );
  
  print('');
  print('Token Info:');
  print('  Type: ${tokenInfo.tokenType}');
  print('  Expires: ${tokenInfo.expiresAt}');
  print('  Expired: ${tokenInfo.isExpired}');
  print('  Needs Refresh: ${tokenInfo.willExpireSoon}');
  
  print('');
}

/// Demonstrate error handling
Future<void> demonstrateErrorHandling() async {
  print('Demonstrating Error Handling:');
  print('-----------------------------');
  
  // Network exception
  final networkError = NetworkException(
    'Connection timeout',
    'Failed to connect to server after 30 seconds',
    'TIMEOUT',
    408,
  );
  
  print('Network Error:');
  print('  Message: ${networkError.message}');
  print('  Code: ${networkError.code}');
  print('  Status: ${networkError.statusCode}');
  print('  Is Timeout: ${networkError.isTimeout}');
  
  // Authentication exception
  final authError = AuthenticationException.invalidCredentials();
  print('');
  print('Auth Error:');
  print('  Message: ${authError.message}');
  print('  Code: ${authError.code}');
  
  // File operation exception
  final fileError = FileOperationException.fileNotFound('missing_file.txt');
  print('');
  print('File Error:');
  print('  Message: ${fileError.message}');
  print('  Code: ${fileError.code}');
  print('  File ID: ${fileError.fileId}');
  
  // Exception creation from code
  final genericError = createExceptionFromCode(
    'CUSTOM_ERROR',
    'Custom error message',
    'Additional details',
  );
  
  print('');
  print('Generic Error:');
  print('  Type: ${genericError.runtimeType}');
  print('  Message: ${genericError.message}');
  print('  Code: ${genericError.code}');
  
  print('');
}

/// Simulate file operations with progress
Future<void> simulateFileOperations() async {
  print('Simulating File Operations:');
  print('---------------------------');
  
  // Simulate file upload with progress
  print('Uploading file...');
  final fileData = Uint8List.fromList(List.filled(1024 * 1024, 42)); // 1MB of data
  
  var progress = 0;
  final total = fileData.length;
  
  while (progress < total) {
    await Future.delayed(const Duration(milliseconds: 100));
    progress = (progress + 64 * 1024).clamp(0, total); // 64KB chunks
    
    final progressInfo = ProgressInfo(current: progress, total: total);
    stdout.write('\r  Progress: ${progressInfo.progressPercent}%');
  }
  
  print('\n✓ Upload complete!');
  
  // Simulate download
  print('Downloading file...');
  progress = 0;
  
  while (progress < total) {
    await Future.delayed(const Duration(milliseconds: 50));
    progress = (progress + 128 * 1024).clamp(0, total); // 128KB chunks
    
    final progressInfo = ProgressInfo(current: progress, total: total);
    stdout.write('\r  Progress: ${progressInfo.progressPercent}%');
  }
  
  print('\n✓ Download complete!');
  print('');
}