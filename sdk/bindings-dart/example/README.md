# Owl SDK Flutter Example

This is a comprehensive Flutter example application demonstrating all features of the Owl SDK for Dart and Flutter.

## Features Demonstrated

### 🔐 Authentication
- User login with form validation
- Token management and refresh
- Authentication state monitoring
- Secure logout functionality

### 📁 File Operations
- File upload with progress tracking
- File download with progress indicators
- Large file handling with chunking
- Cache management and cleanup
- Error handling and retry logic

### 💬 Real-time Messaging
- WebSocket connection management
- Message sending and receiving
- Connection state monitoring
- Message history and persistence
- Real-time UI updates

### 🎨 User Interface
- Modern Material Design 3 UI
- Tabbed navigation interface
- Progress indicators and animations
- Error dialogs and success notifications
- Responsive design for all screen sizes

### 🔧 Platform Integration
- Cross-platform compatibility (Android, iOS, Desktop)
- Platform-specific optimizations
- Native library integration
- Proper resource management

## Getting Started

### Prerequisites

- Flutter SDK 3.0.0 or higher
- Dart SDK 3.0.0 or higher
- Owl SDK native libraries (automatically handled)

### Installation

1. Clone the repository and navigate to the example directory:
```bash
cd sdk-workspace/bindings-dart/example
```

2. Install dependencies:
```bash
flutter pub get
```

3. Run the application:
```bash
flutter run
```

### Platform-Specific Setup

#### Android
- Minimum SDK version: 21 (Android 5.0)
- Target SDK version: 34
- Supports all architectures: arm64-v8a, armeabi-v7a, x86_64

#### iOS
- Minimum iOS version: 12.0
- Supports both device and simulator
- Universal binary with all architectures

#### Desktop (Windows, macOS, Linux)
- Native library automatically loaded
- Optimized for desktop performance
- Full feature compatibility

## Usage Guide

### 1. SDK Initialization

The app automatically initializes the SDK when launched. You can monitor the initialization process in the **Status** tab:

- View SDK version and status
- Monitor activity logs
- Reinitialize if needed

### 2. Authentication

Navigate to the **Auth** tab to test authentication features:

1. **Login**: Use the pre-filled credentials or enter your own
   - Username: `demo_user` (minimum 3 characters)
   - Password: `demo_password` (minimum 6 characters)

2. **Token Management**: 
   - View current authentication status
   - Refresh tokens when needed
   - Secure logout functionality

### 3. File Operations

Use the **Files** tab to test file upload/download:

1. **Upload**: 
   - Click "Upload Test File (1MB)" to upload a generated test file
   - Monitor upload progress with real-time indicators
   - View file ID after successful upload

2. **Download**:
   - Download previously uploaded files
   - Monitor download progress
   - Verify data integrity

3. **Cache Management**:
   - Clear file cache to free up storage
   - Monitor cache size and usage

### 4. Messaging

Test real-time messaging in the **Messages** tab:

1. **Connection**:
   - Connect to the messaging service
   - Monitor connection state changes
   - Handle reconnection automatically

2. **Send Messages**:
   - Enter recipient and message content
   - Send messages with real-time delivery
   - View message history

3. **Receive Messages**:
   - Use "Simulate" to generate test messages
   - View messages in chat-like interface
   - Load message history from server

## Code Structure

### Main Components

- `main.dart` - Application entry point
- `flutter_example.dart` - Main example widget with all functionality
- `test/flutter_example_test.dart` - Comprehensive test suite

### Key Features

#### State Management
```dart
class _MpSdkFlutterExampleState extends State<MpSdkFlutterExample> 
    with TickerProviderStateMixin {
  // Comprehensive state management for all SDK features
}
```

#### Error Handling
```dart
void _showErrorDialog(String title, String message) {
  // User-friendly error dialogs with detailed information
}
```

#### Progress Tracking
```dart
class ProgressInfo {
  final int current;
  final int total;
  double get progress => total > 0 ? current / total : 0.0;
  // Comprehensive progress information with formatting
}
```

#### Platform Optimization
```dart
SdkConfig _createOptimizedConfig() {
  // Platform-specific configuration optimization
  // Mobile vs Desktop optimizations
}
```

## Testing

### Running Tests

Execute the comprehensive test suite:

```bash
flutter test
```

### Test Coverage

The test suite covers:
- Widget rendering and navigation
- Form validation and input handling
- Tab navigation and state management
- Error handling and user feedback
- Accessibility and semantic labels

### Manual Testing Scenarios

1. **Authentication Flow**:
   - Test login with valid/invalid credentials
   - Verify token refresh functionality
   - Test logout and state cleanup

2. **File Operations**:
   - Upload files of various sizes
   - Test progress indicators
   - Verify download integrity
   - Test cache management

3. **Messaging**:
   - Test connection/disconnection
   - Send and receive messages
   - Test message history
   - Verify real-time updates

4. **Error Scenarios**:
   - Network connectivity issues
   - Invalid authentication
   - File operation failures
   - Connection timeouts

## Performance Considerations

### Memory Management
- Automatic resource cleanup with dispose methods
- Stream subscription management
- Native memory management through finalizers

### Platform Optimizations
- **Mobile**: Smaller cache sizes, optimized chunk sizes
- **Desktop**: Larger caches, better performance settings
- **Network**: Automatic retry logic, connection pooling

### UI Performance
- Efficient list rendering with ListView.builder
- Proper animation controllers
- Optimized state updates

## Troubleshooting

### Common Issues

1. **SDK Initialization Fails**:
   - Check native library availability
   - Verify platform compatibility
   - Review activity logs for details

2. **Authentication Errors**:
   - Verify API endpoint configuration
   - Check network connectivity
   - Validate credentials format

3. **File Operation Failures**:
   - Check storage permissions
   - Verify available disk space
   - Monitor network stability

4. **Messaging Connection Issues**:
   - Verify WebSocket support
   - Check firewall settings
   - Monitor connection state

### Debug Information

Enable detailed logging by checking the Activity Log in the Status tab:
- SDK initialization steps
- Authentication attempts
- File operation progress
- Messaging events
- Error details with stack traces

## API Reference

### SdkClient
```dart
final client = SdkClient(config);
await client.initialize();
final authManager = client.authManager;
final fileManager = client.fileManager;
final messagingClient = client.messagingClient;
```

### Authentication
```dart
await authManager.login(username, password);
final token = await authManager.getToken();
final isAuth = await authManager.isAuthenticated();
await authManager.logout();
```

### File Operations
```dart
final fileId = await fileManager.uploadLargeFile(data, filename);
final downloadedData = await fileManager.downloadFile(fileId);
await fileManager.clearCache();
```

### Messaging
```dart
await messagingClient.connect();
await messagingClient.sendMessage(content, recipient);
final messages = await messagingClient.getUserMessageHistory(
  userId: recipient,
  limit: limit,
);
messagingClient.messageStream.listen((message) => handleMessage(message));
```

## Contributing

When contributing to this example:

1. Follow Flutter/Dart style guidelines
2. Add comprehensive tests for new features
3. Update documentation for API changes
4. Test on multiple platforms
5. Ensure accessibility compliance

## License

This example is part of the Owl SDK project and follows the same licensing terms.

## Support

For issues and questions:
- Check the troubleshooting section above
- Review the activity logs for detailed error information
- Consult the main SDK documentation
- Report issues through the project's issue tracker
