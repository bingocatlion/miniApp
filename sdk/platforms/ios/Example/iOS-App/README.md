# Owl SDK iOS SwiftUI App Example

This is a complete SwiftUI iOS app demonstrating how to integrate and use the Owl SDK in a real iOS application.

## Features

### 🎯 Complete SDK Integration
- SDK initialization and configuration
- Real-time status monitoring
- Proper lifecycle management

### 🔐 Authentication UI
- Login form with username/password
- Authentication status display
- Token management (refresh/logout)
- Real-time auth state updates

### 📁 File Operations UI
- File upload with progress tracking
- File download functionality
- Cache management controls
- Visual progress indicators

### 🎞 Native Media Demo
- Bundled `demos_video.mov` fixture
- Native video compression and MP4 transcode buttons backed by `MpNativeVideoCompressor`
- Progress, completion, and cancel status surfaced in SwiftUI
- Output written to the app temporary directory as MP4

### 💬 Messaging Interface
- Connection status monitoring
- Real-time message sending
- Message history display
- Connection state management

### 🎨 Modern SwiftUI Design
- Clean, native iOS interface
- Responsive layout
- Real-time updates with @Published properties
- Proper state management with ObservableObject

## Architecture

### MVVM Pattern
- **ContentView**: Main UI with sections for each SDK feature
- **SDKViewModel**: Business logic and SDK interaction
- **Listener Implementations**: Handle SDK callbacks and updates

### Key Components

1. **StatusSection**: Shows SDK initialization status and version info
2. **AuthenticationSection**: Handles user login/logout with form validation
3. **FileOperationsSection**: File upload/download with progress tracking
4. **MessagingSection**: Real-time messaging with connection management
5. **NativeMediaSection**: Optional native H.264/MP4 compression and MP4 transcode demo for iOS system media stack integration

## Building and Running

### Prerequisites
- Xcode 14.0 or later
- iOS 14.0+ deployment target
- Swift 5.9 or later

### Build Steps

1. Navigate to the iOS app directory:
   ```bash
   cd sdk-workspace/platforms/ios/Example/iOS-App
   ```

2. For a SwiftPM package smoke build, open `Package.swift` in Xcode.

3. Select an iOS simulator or device and run the `MpSdkiOSApp` scheme.

4. For a real installable simulator app, generate and build the XcodeGen project:
   ```bash
   xcodegen generate
   TMPDIR=/Volumes/CodeMain/tmp/mp-xcode-tmp \
     xcodebuild -project MpSdkiOSApp.xcodeproj \
       -scheme MpSdkiOSApp \
       -sdk iphonesimulator \
       -derivedDataPath /Volumes/CodeMain/tmp/mp-xcode-deriveddata-iosapp \
       -destination 'generic/platform=iOS Simulator' \
       build
   xcrun simctl install booted /Volumes/CodeMain/tmp/mp-xcode-deriveddata-iosapp/Build/Products/Debug-iphonesimulator/MpSdkiOSApp.app
   xcrun simctl launch booted co.mp.sdk.example.iosapp
   ```

> Note: the SDK XCFramework includes iOS slices only, so `swift build` on macOS will fail until a macOS slice is added.

### Native Video Compression Demo

The SwiftUI example includes a `Native Media` section. Tap `Run Native Video Compression` to compress the bundled `demos_video.mov` fixture through `MpNativeVideoCompressor`; tap `Run Native MP4 Transcode` to run the MP4 transcode preset; tap `Cancel` to request cancellation of the active native task.

The same section also exposes `Run SDK FFmpeg Compression` and `Run SDK FFmpeg Transcode`. Those buttons import the bundled video through `FileManager.importLocalMediaFile(...)` and execute SDK core linked FFmpeg media tasks through `FileManager.enqueueMediaTaskJson(...)`, so App integrators can test the cross-platform SDK path and the optional iOS native glue path side by side.

### Animation Emoji and WebM Custom Emoji Smoke

The app includes TGS and WebM custom emoji player sections. TGS renders through the native animation glue player. WebM custom emoji imports the bundled `.webm` into SDK file cache with `FileManager.importLocalMediaFile(...)`, then decodes frame data through the linked FFmpeg/libvpx VP9 path rather than `AVPlayer`.

Simulator smoke closure:

```bash
xcrun simctl install booted /Volumes/CodeMain/tmp/mp-xcode-deriveddata-iosapp/Build/Products/Debug-iphonesimulator/MpSdkiOSApp.app
xcrun simctl launch booted co.mp.sdk.example.iosapp --run-native-video-example-smoke --run-example-media-smoke
```

The app writes `Documents/native-video-smoke-results.jsonl` and `Documents/example-media-smoke-results.jsonl`; a passing media smoke contains completed `tgs` and `webm` records with `renderedFrames > 0`.

## Code Highlights

### SDK Initialization
```swift
func initializeSDK() {
    let config = MpSdk.Config(
        apiEndpoint: "https://api.example.com",
        storagePath: nil,
        cacheSizeLimit: 50 * 1024 * 1024,
        chunkSize: 512 * 1024,
        enableAutoRetry: true
    )
    
    sdk = MpSdk(config: config)
    try sdk?.initialize()
    
    // Initialize components
    authManager = AuthManager(apiEndpoint: config.apiEndpoint)
    fileClient = FileClient(apiEndpoint: config.apiEndpoint, authManager: authManager!)
    fileManager = FileManager(fileClient: fileClient!)
    messagingClient = MessagingClient(apiEndpoint: config.apiEndpoint, authManager: authManager!)
}
```

### Reactive UI Updates
```swift
@Published var isAuthenticated = false
@Published var uploadProgress: Double = 0.0
@Published var isConnected = false
@Published var messages: [Message] = []

// Progress updates from SDK callbacks
private var progressListener = ProgressListenerImpl { [weak self] current, total in
    DispatchQueue.main.async {
        self?.uploadProgress = total > 0 ? Double(current) / Double(total) : 0.0
    }
}
```

### SwiftUI Integration
```swift
struct AuthenticationSection: View {
    @ObservedObject var viewModel: SDKViewModel
    
    var body: some View {
        VStack {
            HStack {
                Circle()
                    .fill(viewModel.isAuthenticated ? Color.green : Color.red)
                    .frame(width: 12, height: 12)
                Text(viewModel.isAuthenticated ? "Authenticated" : "Not Authenticated")
                Spacer()
            }
            
            if !viewModel.isAuthenticated {
                // Login form
                TextField("Username", text: $username)
                SecureField("Password", text: $password)
                Button("Login") { viewModel.login(username: username, password: password) }
            }
        }
    }
}
```

## Integration Guide

To integrate this pattern into your own iOS app:

### 1. Add SDK Dependency
Add the Owl SDK to your app's dependencies in Package.swift or Xcode project.

### 2. Create ViewModel
Create a similar ViewModel class that manages SDK state and exposes @Published properties for your UI.

### 3. Implement Listeners
Create listener implementations that update your ViewModel's published properties on the main queue.

### 4. Build UI
Create SwiftUI views that observe your ViewModel and react to state changes.

### 5. Handle Lifecycle
Ensure proper SDK initialization in your app's startup and shutdown in deinit.

## Best Practices Demonstrated

### ✅ Proper Threading
- All UI updates happen on the main queue
- SDK callbacks are properly dispatched to main queue
- Background operations don't block the UI

### ✅ Memory Management
- Weak references in closures to prevent retain cycles
- Proper cleanup in deinit
- Listener lifecycle management

### ✅ Error Handling
- Comprehensive try-catch blocks
- User-friendly error messages
- Graceful degradation on failures

### ✅ State Management
- Single source of truth with @Published properties
- Reactive UI updates
- Consistent state across the app

### ✅ User Experience
- Real-time progress indicators
- Visual connection status
- Form validation
- Responsive interface

## Customization

### Styling
Modify the UI components in ContentView.swift to match your app's design system.

### Configuration
Update the SDK configuration in `initializeSDK()` to use your actual API endpoints and settings.

### Features
Add or remove sections based on which SDK features your app needs.

### Error Handling
Enhance error handling and user feedback based on your app's requirements.

## Testing

The app includes comprehensive testing of:
- SDK initialization and configuration
- Authentication flows
- File operations with progress tracking
- Real-time messaging
- Error handling scenarios
- UI state management

## Production Considerations

When adapting this for production:

1. **Replace mock endpoints** with your actual API URLs
2. **Add proper error handling** and user feedback
3. **Implement secure credential storage** (Keychain)
4. **Add network reachability** checking
5. **Include proper logging** and analytics
6. **Add unit and UI tests**
7. **Handle background/foreground** app states
8. **Implement proper navigation** flow

This example provides a solid foundation for integrating the Owl SDK into any iOS application with modern SwiftUI patterns and best practices.
