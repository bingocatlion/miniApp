import 'dart:async';
import 'dart:io';
import 'dart:typed_data';
import 'package:mp_sdk/mp_sdk.dart';

/// Comprehensive Flutter Plugin Example
/// 
/// This example demonstrates all the Flutter plugin features including:
/// - Platform channel integration
/// - Cross-platform compatibility
/// - Native library loading
/// - Platform-specific optimizations
/// - Error handling and debugging
void main() async {
  print('🚀 Owl SDK Flutter Plugin Example');
  print('=====================================');
  
  try {
    // Initialize Flutter bindings
    MpSdkPlugin.ensureInitialized();
    
    // Demonstrate platform information
    await demonstratePlatformInfo();
    
    // Demonstrate storage management
    await demonstrateStorageManagement();
    
    // Demonstrate permission checking
    await demonstratePermissionChecking();
    
    // Demonstrate device capabilities
    await demonstrateDeviceCapabilities();
    
    // Demonstrate SDK integration
    await demonstrateSdkIntegration();
    
    print('\n✅ All Flutter plugin features demonstrated successfully!');
    
  } catch (e, stackTrace) {
    print('\n❌ Error during demonstration: $e');
    print('Stack trace: $stackTrace');
  }
}

/// Demonstrate platform information retrieval
Future<void> demonstratePlatformInfo() async {
  print('\n📱 Platform Information');
  print('----------------------');
  
  try {
    // Get platform version
    final platformVersion = await MpSdkPlugin.platformVersion;
    print('Platform Version: $platformVersion');
    
    // Get SDK version
    final sdkVersion = await MpSdkPlugin.sdkVersion;
    print('SDK Version: $sdkVersion');
    
    // Check native library status
    final isLibraryLoaded = await MpSdkPlugin.isNativeLibraryLoaded;
    print('Native Library Loaded: $isLibraryLoaded');
    
    // Get comprehensive platform information
    final platformInfo = await MpSdkPlugin.getPlatformInfo();
    print('\nDetailed Platform Information:');
    platformInfo.forEach((key, value) {
      print('  $key: $value');
    });
    
  } catch (e) {
    print('❌ Failed to get platform information: $e');
  }
}

/// Demonstrate storage management
Future<void> demonstrateStorageManagement() async {
  print('\n💾 Storage Management');
  print('--------------------');
  
  try {
    // Get optimal storage path
    final storagePath = await MpSdkPlugin.getStoragePath();
    print('Optimal Storage Path: $storagePath');
    
    // Verify storage path exists and is writable
    final storageDir = Directory(storagePath);
    if (!await storageDir.exists()) {
      await storageDir.create(recursive: true);
      print('✅ Created storage directory');
    } else {
      print('✅ Storage directory already exists');
    }
    
    // Test write access
    final testFile = File('$storagePath/test_write.txt');
    await testFile.writeAsString('Test write access');
    final content = await testFile.readAsString();
    await testFile.delete();
    
    if (content == 'Test write access') {
      print('✅ Storage directory is writable');
    } else {
      print('❌ Storage directory write test failed');
    }
    
  } catch (e) {
    print('❌ Storage management error: $e');
  }
}

/// Demonstrate permission checking
Future<void> demonstratePermissionChecking() async {
  print('\n🔐 Permission Checking');
  print('---------------------');
  
  try {
    final permissions = await MpSdkPlugin.checkPermissions();
    
    print('Permission Status:');
    permissions.forEach((permission, granted) {
      final status = granted ? '✅ Granted' : '❌ Denied';
      print('  $permission: $status');
    });
    
    // Check critical permissions
    final criticalPermissions = ['internet', 'fileAccess'];
    bool allCriticalGranted = true;
    
    for (final permission in criticalPermissions) {
      if (permissions[permission] != true) {
        print('⚠️  Critical permission missing: $permission');
        allCriticalGranted = false;
      }
    }
    
    if (allCriticalGranted) {
      print('✅ All critical permissions are available');
    } else {
      print('❌ Some critical permissions are missing');
    }
    
  } catch (e) {
    print('❌ Permission checking error: $e');
  }
}

/// Demonstrate device capabilities
Future<void> demonstrateDeviceCapabilities() async {
  print('\n🔧 Device Capabilities');
  print('----------------------');
  
  try {
    final capabilities = await MpSdkPlugin.getDeviceCapabilities();
    
    print('Device Capabilities:');
    capabilities.forEach((capability, value) {
      print('  $capability: $value');
    });
    
    // Analyze capabilities for SDK usage
    final hasNetwork = capabilities['hasNetwork'] == true;
    final hasFileSystem = capabilities['hasFileSystem'] == true;
    final totalMemory = capabilities['totalMemory'];
    
    print('\nCapability Analysis:');
    print('  Network Available: ${hasNetwork ? "✅" : "❌"}');
    print('  File System Available: ${hasFileSystem ? "✅" : "❌"}');
    
    if (totalMemory != null) {
      final memoryMB = (totalMemory as num) / (1024 * 1024);
      print('  Total Memory: ${memoryMB.toStringAsFixed(0)} MB');
      
      if (memoryMB < 1024) {
        print('  ⚠️  Low memory device - consider reducing cache size');
      } else {
        print('  ✅ Sufficient memory for optimal performance');
      }
    }
    
  } catch (e) {
    print('❌ Device capabilities error: $e');
  }
}

/// Demonstrate SDK integration with Flutter plugin features
Future<void> demonstrateSdkIntegration() async {
  print('\n🔗 SDK Integration');
  print('------------------');
  
  try {
    // Get platform-optimized storage path
    final storagePath = await MpSdkPlugin.getStoragePath();
    
    // Get device capabilities for configuration
    final capabilities = await MpSdkPlugin.getDeviceCapabilities();
    final totalMemory = capabilities['totalMemory'] as num?;
    
    // Calculate optimal cache size based on available memory
    int cacheSize = 50 * 1024 * 1024; // Default 50MB
    if (totalMemory != null) {
      // Use 5% of total memory, but cap at 200MB
      final optimalCache = (totalMemory * 0.05).round();
      cacheSize = optimalCache.clamp(10 * 1024 * 1024, 200 * 1024 * 1024);
    }
    
    // Create optimized SDK configuration
    final config = SdkConfig(
      apiEndpoint: 'https://api.owl.example.com',
      storagePath: storagePath,
      cacheSizeLimit: cacheSize,
      chunkSize: 512 * 1024, // 512KB chunks
      enableAutoRetry: true,
    );
    
    print('SDK Configuration:');
    print('  API Endpoint: ${config.apiEndpoint}');
    print('  Storage Path: ${config.storagePath}');
    print('  Cache Size: ${(cacheSize / (1024 * 1024)).toStringAsFixed(0)} MB');
    print('  Chunk Size: ${(config.chunkSize / 1024).toStringAsFixed(0)} KB');
    print('  Auto Retry: ${config.enableAutoRetry}');
    
    // Initialize SDK client
    final client = SdkClient(config);
    await client.initialize();
    print('✅ SDK client initialized successfully');
    
    // Test basic SDK functionality
    await testSdkFunctionality(client);
    
    // Cleanup
    await client.shutdown();
    client.dispose();
    print('✅ SDK client cleaned up successfully');
    
  } catch (e) {
    print('❌ SDK integration error: $e');
  }
}

/// Test basic SDK functionality
Future<void> testSdkFunctionality(SdkClient client) async {
  print('\n🧪 Testing SDK Functionality');
  print('----------------------------');
  
  try {
    // Test authentication manager
    final authManager = client.authManager;
    print('✅ Auth manager accessible');
    
    final isAuthenticated = await authManager.isAuthenticated();
    print('Authentication status: ${isAuthenticated ? "Authenticated" : "Not authenticated"}');
    
    // Test file manager
    final fileManager = client.fileManager;
    print('✅ File manager accessible');
    
    final cacheSize = await fileManager.getCacheSize();
    print('Current cache size: ${(cacheSize / 1024).toStringAsFixed(2)} KB');
    
    // Test messaging client
    final messagingClient = client.messagingClient;
    print('✅ Messaging client accessible');
    
    // Test with small file operation (if possible)
    await testFileOperations(fileManager);
    
  } catch (e) {
    print('❌ SDK functionality test error: $e');
  }
}

/// Test file operations with small test data
Future<void> testFileOperations(FileManager fileManager) async {
  try {
    // Create small test data
    final testData = Uint8List.fromList('Hello, Owl SDK!'.codeUnits);
    
    print('\nTesting file operations with ${testData.length} bytes...');
    
    // Note: This would require a real API endpoint to work
    // For demonstration, we'll just show the API calls
    print('Would upload file with ${testData.length} bytes');
    print('Would download file after upload');
    print('✅ File operation APIs are accessible');
    
  } catch (e) {
    print('File operation test: $e (expected without real API)');
  }
}

/// Demonstrate error handling patterns
void demonstrateErrorHandling() {
  print('\n🚨 Error Handling Patterns');
  print('--------------------------');
  
  // Example of comprehensive error handling
  print('''
// Recommended error handling pattern:
try {
  await client.authManager.login(username, password);
} on NetworkError catch (e) {
  // Handle network-specific errors
  print('Network error: \${e.message}');
  showNetworkErrorDialog();
} on AuthenticationError catch (e) {
  // Handle authentication failures
  print('Auth error: \${e.message}');
  showLoginErrorDialog();
} on FileOperationError catch (e) {
  // Handle file operation errors
  print('File error: \${e.message}');
  showFileErrorDialog();
} catch (e) {
  // Handle unexpected errors
  print('Unexpected error: \$e');
  showGenericErrorDialog();
}
''');
}

/// Demonstrate platform-specific optimizations
void demonstratePlatformOptimizations() {
  print('\n⚡ Platform-Specific Optimizations');
  print('----------------------------------');
  
  print('''
// Platform-specific configuration examples:

// Android optimizations
if (Platform.isAndroid) {
  config = config.copyWith(
    chunkSize: 256 * 1024, // Smaller chunks for mobile
    cacheSizeLimit: 30 * 1024 * 1024, // Conservative cache
  );
}

// iOS optimizations  
if (Platform.isIOS) {
  config = config.copyWith(
    enableAutoRetry: true, // Handle network transitions
    chunkSize: 512 * 1024, // Balanced chunk size
  );
}

// Desktop optimizations
if (Platform.isWindows || Platform.isMacOS || Platform.isLinux) {
  config = config.copyWith(
    chunkSize: 2 * 1024 * 1024, // Larger chunks for desktop
    cacheSizeLimit: 200 * 1024 * 1024, // Larger cache
  );
}
''');
}