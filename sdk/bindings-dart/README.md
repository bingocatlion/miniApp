# Owl SDK for Flutter

A comprehensive Flutter plugin providing authentication, file management, and messaging capabilities through the Owl SDK.

## Features

- **Cross-platform**: Works on Android, iOS, macOS, Windows, and Linux
- **Authentication**: Secure user authentication and token management
- **File Management**: Upload, download, and manage files with progress tracking
- **Messaging**: Real-time messaging with connection state management
- **FFI-based**: Direct integration with native Rust SDK for optimal performance

## Installation

Add this to your package's `pubspec.yaml` file:

```yaml
dependencies:
  mp_sdk: ^0.1.0
```

Then run:

```bash
flutter pub get
```

## Platform Setup

### Platform hosts using `MpSdk`

New platform hosts can import `package:mp_sdk/platform_host.dart` for `MpSdk`,
application sessions, and the trusted host ports.

When consuming this checkout directly, stage the shared native SDK before
building the Flutter app. The build command accepts repeated target triples.
Android builds require `cargo-ndk` and the Android NDK. Windows builds use Git
Bash and the Visual Studio C++ tools, including `dumpbin` on `PATH`.

```bash
# Desktop Dart or Flutter on this host
bash sdk/scripts/build-dart.sh --platform-host --current-only

# Android release slices
bash sdk/scripts/build-dart.sh --platform-host \
  --target aarch64-linux-android --target armv7-linux-androideabi \
  --target x86_64-linux-android --target i686-linux-android

# iOS device and simulator slices, on a macOS host with Xcode
rustup component add llvm-tools
bash sdk/scripts/build-dart.sh --platform-host \
  --target aarch64-apple-ios --target aarch64-apple-ios-sim \
  --target x86_64-apple-ios
```

Flutter uses Android `jniLibs`, CocoaPods on Apple platforms, and the plugin's
bundled-library list on Linux and Windows. Desktop Dart also resolves the
matching library from `package:mp_sdk/native/`. Use `MP_SDK_PLATFORM_LIB_PATH`
to test a separately built library, or add `--run-tests` to verify a staged
desktop build with Dart. The existing `SdkClient` interface uses the
compatibility build from `build-dart.sh` without `--platform-host`. Use separate
staging directories for platform-host and compatibility iOS builds. The iOS
plugin links one static ABI per app.

For a minimal example that opens a packaged `MpSdk` and awaits shutdown, see
the [native lifecycle test](test/native_library_env_loader_test.dart).

### Android

The plugin automatically handles Android setup. The native libraries are bundled with the plugin.

### iOS

The plugin automatically handles iOS setup. The native libraries are bundled with the plugin.

### Desktop (macOS, Windows, Linux)

For desktop platforms, ensure the native libraries are available in your app bundle. The plugin will automatically locate and load them.

## Usage

### Basic Setup

```dart
import 'package:mp_sdk/mp_sdk.dart';

// Create SDK configuration
final config = SdkConfig(
  apiEndpoint: 'https://your-api-endpoint.com',
  storagePath: null, // Storage DIRECTORY; null uses the defaults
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

// Logout
await authManager.logout();
```

### File Management

```dart
final fileManager = client.fileManager;

// Upload a file
try {
  final fileData = await File('path/to/file.txt').readAsBytes();
  final fileId = await fileManager.uploadFile(fileData, 'file.txt');
  print('File uploaded with ID: $fileId');
} catch (e) {
  print('Upload failed: $e');
}

// Download a file
try {
  final fileData = await fileManager.downloadFile('file-id');
  await File('downloaded-file.txt').writeAsBytes(fileData);
  print('File downloaded successfully');
} catch (e) {
  print('Download failed: $e');
}

// Clear cache
fileManager.clearCache();
```

### Messaging

```dart
final messagingClient = client.messagingClient;

// Set up message listener
messagingClient.setMessageListener((message) {
  print('Received message: ${message.content} from ${message.sender}');
});

// Set up connection state listener
messagingClient.setConnectionStateListener((state) {
  print('Connection state changed: $state');
});

// Connect and send message
await messagingClient.connect();
await messagingClient.sendMessage('Hello, World!', 'recipient-id');

// Disconnect when done
messagingClient.disconnect();
```

### Cleanup

```dart
// Always shutdown the SDK when done
client.shutdown();
```

## Flutter Plugin Integration

The plugin provides additional Flutter-specific functionality:

```dart
// Check platform information
final platformInfo = await MpSdkPlugin.getPlatformInfo();
print('Platform: ${platformInfo['platform']}');
print('SDK Version: ${platformInfo['sdkVersion']}');

// Check if native library is loaded
final isLoaded = await MpSdkPlugin.isNativeLibraryLoaded;
print('Native library loaded: $isLoaded');

// Get platform version
final platformVersion = await MpSdkPlugin.platformVersion;
print('Platform version: $platformVersion');
```

## Error Handling

The SDK provides comprehensive error handling with specific exception types:

```dart
try {
  await authManager.login('username', 'password');
} on AuthenticationException catch (e) {
  print('Authentication error: ${e.message}');
} on NetworkException catch (e) {
  print('Network error: ${e.message}');
} on SdkException catch (e) {
  print('SDK error: ${e.message}');
} catch (e) {
  print('Unexpected error: $e');
}
```

## Configuration Options

### SdkConfig

- `apiEndpoint`: The API endpoint URL (required)
- `storagePath`: Storage **directory** (optional). The SDK creates it and keeps `messaging_storage.db`, `updates_storage.db` and `file_cache/` inside it. A database file path (for example `.../updates.sqlite`) is rejected with "storage_path must be a directory". `null` uses the CWD-relative defaults
- `cacheSizeLimit`: Maximum cache size in bytes (default: 100MB)
- `chunkSize`: Chunk size for file operations in bytes (default: 1MB)
- `enableAutoRetry`: Enable automatic retry for failed operations (default: true)

## Platform Support

| Platform | Status | Notes |
|----------|--------|-------|
| Android  | ✅ Full | API Level 21+ |
| iOS      | ✅ Full | iOS 12.0+ |
| macOS    | ✅ Full | macOS 10.15+ |
| Windows  | ✅ Full | Windows 10+ |
| Linux    | ✅ Full | Ubuntu 18.04+ |

## Performance

The SDK uses FFI (Foreign Function Interface) for direct communication with the native Rust implementation, providing:

- **Low overhead**: Direct native calls without serialization
- **High performance**: Optimized Rust implementation
- **Memory efficiency**: Minimal memory copying between Dart and native code

## Troubleshooting

### Library Loading Issues

If you encounter library loading issues:

1. Ensure your target platform is supported
2. Check that the native libraries are properly bundled
3. Verify app permissions for file system access (if using custom storage paths)

```dart
// Check library loading status
final isLoaded = LibraryLoader.isLibraryLoaded();
if (!isLoaded) {
  print('Native library failed to load');
  final info = await MpSdkPlugin.getPlatformInfo();
  print('Platform info: $info');
}
```

### Common Issues

1. **"Library not found"**: Ensure the plugin is properly installed and the native libraries are bundled
2. **"SDK not initialized"**: Call `client.initialize()` before using SDK functionality
3. **"Authentication failed"**: Check your API endpoint and credentials
4. **"Network error"**: Verify internet connectivity and API endpoint accessibility

## Example

See the [example](example/) directory for a complete Flutter app demonstrating all SDK features.

## License

This project is licensed under the MIT License - see the LICENSE file for details.

## Support

For issues and questions:

- GitHub Issues: [https://github.co/mp/sdk/issues](https://github.co/mp/sdk/issues)
- Documentation: [https://github.co/mp/sdk/tree/main/docs](https://github.co/mp/sdk/tree/main/docs)
