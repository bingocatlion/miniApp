/// Owl SDK Flutter Plugin
///
/// This Flutter plugin provides access to Owl SDK functionality including
/// authentication, file management, and messaging capabilities across
/// multiple platforms (Android, iOS, macOS, Windows, Linux).
///
/// ## Features
///
/// - **Authentication**: Secure user authentication and token management
/// - **File Management**: Upload, download, and manage files with progress tracking
/// - **Messaging**: Real-time messaging with connection state management
/// - **Cross-platform**: Works on mobile (Android, iOS) and desktop (macOS, Windows, Linux)
/// - **Platform Channels**: Proper Flutter plugin integration with platform-specific optimizations
///
/// ## Usage
///
/// ```dart
/// import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';
///
/// // Create SDK configuration
/// final config = SdkConfig(
///   apiEndpoint: 'https://api.example.com',
///   storagePath: '/path/to/storage', // a directory, not a database file
/// );
///
/// // Initialize SDK client
/// final client = SdkClient(config);
/// await client.initialize();
///
/// // Use authentication
/// final auth = client.authManager;
/// await auth.login('username', 'password');
///
/// // Use file management with progress
/// final fileManager = client.fileManager;
/// final fileId = await fileManager.uploadFile(
///   fileData,
///   'filename.txt',
///   onProgress: (current, total) {
///     print('Upload progress: ${(current / total * 100).toStringAsFixed(1)}%');
///   },
/// );
///
/// // Use messaging
/// final messaging = client.messagingClient;
/// messaging.setMessageListener((message) {
///   print('Received: ${message.content}');
/// });
/// await messaging.connect();
/// await messaging.sendMessage('Hello!', 'recipient');
/// ```
library mp_sdk_flutter;

export 'src/flutter_sdk_io.dart'
    if (dart.library.html) 'src/flutter_sdk_web.dart'
    if (dart.library.js_interop) 'src/flutter_sdk_web.dart';
