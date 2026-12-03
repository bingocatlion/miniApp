# Owl SDK Flutter Plugin

A comprehensive Flutter plugin providing authentication, file management, and messaging capabilities through the Owl SDK.

> Status Notice (2026-04-08): Flutter plugin is currently **Alpha / Mock-first** and is **not production-ready**.  
> `auth_manager.dart` / `file_manager.dart` / `messaging_client.dart` still contain prototype implementations and do not provide complete Rust FFI capability parity yet.

The native plugin still uses the upstream integrated client. For local development, use an isolated checkout and regenerate the Android bindings with `MP_SDK_LEGACY_CLIENT=true sdk/scripts/build-android.sh`. For the Apple pod, use the matching Swift bindings and framework from a build with the `legacy-client` Cargo feature.

## Features

- **Cross-platform**: Works on Android, iOS, macOS, Windows, and Linux
- **Authentication**: Secure user authentication and token management
- **File Management**: Upload, download, and manage files with progress tracking
- **Messaging**: Real-time messaging with connection state management
- **Platform Channels**: Proper Flutter plugin integration with platform-specific optimizations
- **FFI-based**: Direct integration with native Rust SDK for optimal performance

## Installation

Add this to your package's `pubspec.yaml` file:

```yaml
dependencies:
  mp_sdk_flutter: ^0.1.0
```

Then run:

```bash
flutter pub get
```

## Platform Setup

### Android

The plugin automatically handles Android setup. The native libraries are bundled with the plugin.

**Minimum Requirements:**
- Android API Level 21+ (Android 5.0+)
- Kotlin support enabled

### iOS

The plugin automatically handles iOS setup. The native libraries are bundled with the plugin.

**Minimum Requirements:**
- iOS 12.0+
- Swift 5.0+

### Desktop (macOS, Windows, Linux)

For desktop platforms, ensure the native libraries are available in your app bundle. The plugin will automatically locate and load them.

**Minimum Requirements:**
- macOS 10.15+
- Windows 10+
- Ubuntu 18.04+ (Linux)

## Usage

### Basic Setup

```dart
import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';

// Create SDK configuration
final config = SdkConfig(
  apiEndpoint: 'https://your-api-endpoint.com',
  appId: 10001, // Tenant app_id for protocol runtime isolation
  storagePath: '/path/to/mp_sdk', // a directory: updates_storage.db etc. live inside
  preferredStorageBackend: StorageBackendType.sqlite,
  cacheSizeLimit: 100 * 1024 * 1024, // 100MB cache
  chunkSize: 1024 * 1024, // 1MB chunks for file operations
  enableAutoRetry: true,
);

// Initialize SDK client
final client = SdkClient(config);
await client.initialize();
```

### Authentication

```dart
final authManager = client.authManager;

// Login
try {
  await authManager.login('username', 'password');
  print('Login successful');
} catch (e) {
  print('Login failed: $e');
}

// Check authentication status
if (authManager.isAuthenticated) {
  final token = authManager.token;
  print('Current token: $token');
}

// Get user information
final userInfo = await authManager.getUserInfo();
print('User info: $userInfo');

// Logout
await authManager.logout();
```

### File Management

```dart
final fileManager = client.fileManager;

// Upload a file with progress tracking
try {
  final fileData = await File('path/to/file.txt').readAsBytes();
  final fileId = await fileManager.uploadFile(
    fileData, 
    'file.txt',
    onProgress: (current, total) {
      final percent = (current / total * 100).toStringAsFixed(1);
      print('Upload progress: $percent%');
    },
  );
  print('File uploaded with ID: $fileId');
} catch (e) {
  print('Upload failed: $e');
}

// Download a file with progress tracking
try {
  final fileData = await fileManager.downloadFile(
    'file-id',
    onProgress: (current, total) {
      final percent = (current / total * 100).toStringAsFixed(1);
      print('Download progress: $percent%');
    },
  );
  await File('downloaded-file.txt').writeAsBytes(fileData);
  print('File downloaded successfully');
} catch (e) {
  print('Download failed: $e');
}

// Upload large files with chunking
final largeFileId = await fileManager.uploadLargeFile(
  largeFileData,
  'large_file.zip',
  onProgress: (current, total) {
    print('Large file upload: ${(current / total * 100).toStringAsFixed(1)}%');
  },
);

// Get cache statistics
final cacheStats = fileManager.getCacheStats();
print('Cache stats: $cacheStats');

// Clear cache
fileManager.clearCache();
```

### Messaging

```dart
final messagingClient = client.messagingClient;

// Configure the native protocol runtime before reading server-backed private
// history. Use the same appId/storage backend as SdkConfig so local holes,
// history recovery, and E2EE/QTS metrics share one updates storage scope.
await messagingClient.configureProtocolRuntime(
  userId: receiverUserId.toString(),
  accessToken: 'AUTH_JSON:$receiverAuthJson',
  serverUrl: 'https://your-api-endpoint.com',
);

// Set up message listener
messagingClient.setMessageListener((message) {
  print('Received message: ${message.content} from ${message.sender}');
  print('Message timestamp: ${message.dateTime}');
});

// Set up connection state listener
messagingClient.setConnectionStateListener((state) {
  print('Connection state changed: $state');
  switch (state) {
    case ConnectionState.connected:
      print('Successfully connected to messaging service');
      break;
    case ConnectionState.disconnected:
      print('Disconnected from messaging service');
      break;
    case ConnectionState.connecting:
      print('Connecting to messaging service...');
      break;
    case ConnectionState.reconnecting:
      print('Reconnecting to messaging service...');
      break;
  }
});

// Connect and send message
await messagingClient.connect();
await messagingClient.sendMessage('Hello, World!', 'recipient-id');

// Get scoped private history. This is the app-facing history entrypoint; it
// matches the native Dart FFI facade and enters the core hole-aware history
// path when a protocol runtime is configured.
final messages = await messagingClient.getUserMessageHistory(
  userId: 'recipient-id',
  limit: 100,
);
for (final message in messages) {
  print('${message.sender}: ${message.content}');
}

// Diagnostics exposed with the same shape as the native Dart SDK. When the
// native FFI library and native auth manager are available, these read the
// production counters; otherwise the alpha wrapper returns zero.
final holeMetrics = messagingClient.getHoleMetricsSnapshot();
final e2eeMetrics = messagingClient.getE2eeMetricsSnapshot();
print('hole close total: ${holeMetrics.holeCloseTotal}');
print('E2EE rollback total: ${e2eeMetrics.e2eeSyncRollbackTotal}');
print('updates storage backend: ${messagingClient.getUpdatesStorageBackendName()}');

// Disconnect when done
messagingClient.disconnect();
```

### E2EE Explicit Peer Mapping

```dart
// For long no-candidate private decrypt scenarios, inject chat->peer mapping.
await client.e2eeSetChatPeerMapping(chatId: 8801, peerUserId: 7001);
await client.e2eeSetChatPeerCandidates(
  chatId: 8801,
  peerUserIds: [7001, 7002],
);

final e2eeCaps = await client.e2eeRuntimeCapabilities();
print('explicit chat count: ${e2eeCaps['peer_mapping_explicit_candidate_chat_count']}');
```

Notes:
- iOS/macOS: `initialize()` 后会在插件层创建原生 `SdkClient`，`e2eeSetChatPeerMapping/Candidates` 会优先直连本地 runtime。
- Android: `initialize()` 后会创建原生 `SdkClient`，`e2eeSetChatPeerMapping/Candidates` 会优先直连本地 runtime（当前实现通过接入本地 `platforms/android` Kotlin bindings 源码）。
- `e2eeRuntimeCapabilities()` 返回值为平台实时能力快照，建议在启动和注入后各采样一次。

### Platform Integration

```dart
// Get platform information
final platformInfo = await MpSdkFlutterPlugin.getPlatformInfo();
print('Platform: ${platformInfo.platform}');
print('SDK Version: ${platformInfo.sdkVersion}');
print('Platform Version: ${platformInfo.platformVersion}');

// Check if native library is loaded
final isLoaded = await MpSdkFlutterPlugin.isNativeLibraryLoaded;
print('Native library loaded: $isLoaded');

// Get platform capabilities
final capabilities = await MpSdkFlutterPlugin.getPlatformCapabilities();
print('Platform capabilities: $capabilities');

// Get the default storage directory
final storagePath = await MpSdkFlutterPlugin.getDefaultStoragePath();
print('Default storage path: $storagePath');
```

### Cleanup

```dart
// Always shutdown the SDK when done
await client.shutdown();
```

## Error Handling

The plugin provides comprehensive error handling with specific exception types:

```dart
try {
  await authManager.login('username', 'password');
} on AuthenticationException catch (e) {
  print('Authentication error: ${e.message}');
  if (e.code != null) {
    print('Error code: ${e.code}');
  }
} on NetworkException catch (e) {
  print('Network error: ${e.message}');
} on FileOperationException catch (e) {
  print('File operation error: ${e.message}');
} on InvalidInputException catch (e) {
  print('Invalid input error: ${e.message}');
} on InitializationException catch (e) {
  print('Initialization error: ${e.message}');
} on PlatformException catch (e) {
  print('Platform error: ${e.message}');
} on SdkException catch (e) {
  print('SDK error: ${e.message}');
} catch (e) {
  print('Unexpected error: $e');
}
```

## Configuration Options

### SdkConfig

- `apiEndpoint`: The API endpoint URL (required)
- `storagePath`: Storage **directory** (optional). The SDK creates it and keeps `messaging_storage.db`, `updates_storage.db` and `file_cache/` inside it. A database file path is rejected with "storage_path must be a directory". `null` uses the plugin's default directory
- `cacheSizeLimit`: Maximum cache size in bytes (default: 100MB)
- `chunkSize`: Chunk size for file operations in bytes (default: 1MB)
- `enableAutoRetry`: Enable automatic retry for failed operations (default: true)

### Progress Callbacks

All file operations support progress callbacks:

```dart
typedef ProgressCallback = void Function(int current, int total);

// Example usage
await fileManager.uploadFile(
  fileData,
  'filename.txt',
  onProgress: (current, total) {
    final percent = (current / total * 100).toStringAsFixed(1);
    setState(() {
      uploadProgress = percent;
    });
  },
);
```

## Platform Support

| Platform | Status | Min Version | Notes |
|----------|--------|-------------|-------|
| Android  | ✅ Full | API 21+ | Native libraries bundled |
| iOS      | ✅ Full | iOS 12.0+ | Statically linked |
| macOS    | ✅ Full | macOS 10.15+ | Dynamic library loading |
| Windows  | ✅ Full | Windows 10+ | Dynamic library loading |
| Linux    | ✅ Full | Ubuntu 18.04+ | Dynamic library loading |

## Performance

The plugin uses FFI (Foreign Function Interface) for direct communication with the native Rust implementation, providing:

- **Low overhead**: Direct native calls without serialization
- **High performance**: Optimized Rust implementation
- **Memory efficiency**: Minimal memory copying between Dart and native code
- **Platform optimizations**: Platform-specific optimizations through method channels

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                     Flutter Application                          │
└─────────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────────┐
│                Owl SDK Flutter Plugin                         │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  Dart API Layer (mp_sdk_flutter)                    │  │
│  │  - SdkClient, AuthManager, FileManager, MessagingClient │  │
│  └──────────────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  Platform Channels (Method Channels)                    │  │
│  │  - Android: Kotlin, iOS: Swift                          │  │
│  └──────────────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  FFI Layer (dart:ffi)                                   │  │
│  │  - Direct native library calls                          │  │
│  └──────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────────┐
│                    Native Libraries                              │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  Owl SDK FFI (Rust)                                  │  │
│  │  - UniFFI bindings, Core SDK integration                │  │
│  └──────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────┘
```

## Troubleshooting

### Library Loading Issues

If you encounter library loading issues:

1. Ensure your target platform is supported
2. Check that the native libraries are properly bundled
3. Verify app permissions for file system access (if using custom storage paths)

```dart
// Check library loading status
final isLoaded = await MpSdkFlutterPlugin.isNativeLibraryLoaded;
if (!isLoaded) {
  print('Native library failed to load');
  final info = await MpSdkFlutterPlugin.getPlatformInfo();
  print('Platform info: $info');
}
```

### Common Issues

1. **"Library not found"**: Ensure the plugin is properly installed and the native libraries are bundled
2. **"SDK not initialized"**: Call `client.initialize()` before using SDK functionality
3. **"Authentication failed"**: Check your API endpoint and credentials
4. **"Network error"**: Verify internet connectivity and API endpoint accessibility
5. **"Platform channel error"**: Ensure Flutter and platform-specific code are properly integrated

### Debug Mode

Enable debug logging to troubleshoot issues:

```dart
// The plugin automatically logs important events to the console
// Check the Flutter console for detailed error messages and status updates
```

## Example

See the [example](example/) directory for a complete Flutter app demonstrating all SDK features including:

- SDK initialization and configuration
- User authentication flow
- File upload/download with progress tracking
- Real-time messaging with connection state management
- Platform information and capabilities
- Comprehensive error handling
- UI integration patterns

## Testing

Run the example app to test all functionality:

```bash
cd example
flutter run
```

The example app provides a comprehensive UI for testing all SDK features and serves as a reference implementation.

## License

This project is licensed under the MIT License - see the LICENSE file for details.

## Support

For issues and questions:

- GitHub Issues: [https://github.co/mp/sdk/issues](https://github.co/mp/sdk/issues)
- Documentation: [https://github.co/mp/sdk/tree/main/docs](https://github.co/mp/sdk/tree/main/docs)

## Contributing

Contributions are welcome! Please read the contributing guidelines and submit pull requests to the main repository.

## Changelog

### 0.1.0

- Initial release
- Cross-platform support (Android, iOS, macOS, Windows, Linux)
- Authentication management
- File operations with progress tracking
- Real-time messaging
- Platform channel integration
- Comprehensive error handling
- Example application
