# Owl SDK iOS Example App

This example demonstrates how to use the Owl SDK in an iOS application using Swift.

## Features Demonstrated

### 🔐 Authentication
- User login with username/password
- Token management and refresh
- User logout
- Authentication state checking

### 📁 File Operations
- Large file upload with progress tracking
- File download with progress tracking
- Cache management (size checking and clearing)
- Resumable upload operations

### 💬 Messaging
- Real-time messaging connection
- Sending messages
- Receiving messages with listeners
- Message history retrieval
- Connection state monitoring

### ⚠️ Error Handling
- Comprehensive error type coverage
- Swift-friendly error patterns
- Proper error propagation and handling

### 🎯 Swift API Ergonomics
- Optional handling patterns
- Callback/listener patterns
- Swift-native error handling
- Type-safe API usage

## Running the Example

### Prerequisites
- Xcode 14.0 or later
- iOS 12.0+ deployment target
- Swift 5.9 or later

### Build and Run

1. Navigate to the example directory:
   ```bash
   cd sdk-workspace/platforms/ios/Example
   ```

2. Open the Xcode project:
   - `MpSdkExample/MpSdkExample.xcodeproj`

3. Select an iOS simulator or device and run the `MpSdkExample` scheme.

> Note: the SDK XCFramework includes iOS slices only, so `swift build`/`swift run` on macOS will fail until a macOS slice is added.

### Expected Output

The example app will output detailed logs showing:

```
🚀 Owl SDK iOS Example App
==============================

📱 Initializing SDK...
✅ SDK initialized successfully
   Version: 0.1.0
   Git SHA: dev
   Ready: true

🔐 Testing Authentication...
   Initial auth state: false
   Initial token: nil
   Attempting login...
   ✅ Login successful
   Auth state: true
   Token: mock_token_12345
   ...

📁 Testing File Operations...
   Test data size: 49 bytes
   Testing file upload...
   📊 Upload progress: 49/49 bytes (100.0%)
   ✅ File upload successful, ID: upload_12345
   ...

💬 Testing Messaging...
   Attempting to connect...
   🔗 Connection state changed: Connecting
   🔗 Connection state changed: Connected
   ✅ Connection initiated
   ...

⚠️  Testing Error Handling...
   Error: Network error: Connection timeout
   Error: Authentication error: Invalid credentials
   ...

🎯 Testing Swift API Ergonomics...
   Testing optional handling...
   ✅ No token (as expected)
   ...

🧹 Cleaning up...
✅ SDK shutdown complete

🎉 Example app completed successfully!
```

## Code Structure

### Main Components

- **`main.swift`**: Main entry point demonstrating all SDK features
- **Progress Listeners**: Example implementations of progress tracking
- **Message Listeners**: Example implementations of message and connection state handling
- **Error Handling**: Comprehensive error testing and handling patterns

### Key Patterns Demonstrated

1. **SDK Initialization**:
   ```swift
   let config = MpSdk.Config(
       apiEndpoint: "https://api.example.com",
       storagePath: nil,
       cacheSizeLimit: 50 * 1024 * 1024,
       chunkSize: 512 * 1024,
       enableAutoRetry: true
   )
   let sdk = MpSdk(config: config)
   try sdk.initialize()
   ```

2. **Authentication**:
   ```swift
   let authManager = sdk.authManager
   try authManager.login(username: "user", password: "pass")
   let isAuthenticated = authManager.isAuthenticated
   let token = authManager.token
   ```

3. **File Operations with Progress**:
   ```swift
   class ProgressListener: ProgressListener {
       func onProgress(current: UInt64, total: UInt64) {
           // Handle progress updates
       }
   }
   
   let listener = ProgressListener()
   let uploadId = try fileManager.uploadLargeFile(
       fileData: data,
       filename: "file.txt",
       progressListener: listener
   )
   ```

4. **Messaging with Listeners**:
   ```swift
   class MessageListener: MessageListener {
       func onMessage(_ message: Message) {
           // Handle incoming messages
       }
   }
   
   messagingClient.setMessageListener(MessageListener())
   try messagingClient.connect()
   try messagingClient.sendMessage(content: "Hello", recipient: "user")
   ```

5. **Error Handling**:
   ```swift
   do {
       try someSDKOperation()
   } catch let error as MpSdk.SDKError {
       // Handle SDK-specific errors
       print("SDK Error: \(error.localizedDescription)")
   } catch {
       // Handle other errors
       print("General Error: \(error)")
   }
   ```

## Integration Guide

To integrate the Owl SDK into your own iOS app:

1. **Add the SDK dependency** to your `Package.swift`:
   ```swift
   dependencies: [
       .package(path: "path/to/MpSdk"),
   ],
   targets: [
       .target(
           name: "YourApp",
           dependencies: ["MpSdk"]
       ),
   ]
   ```

2. **Import the SDK** in your Swift files:
   ```swift
   import MpSdk
   ```

3. **Initialize the SDK** early in your app lifecycle:
   ```swift
   let config = MpSdk.Config(/* your config */)
   let sdk = MpSdk(config: config)
   try sdk.initialize()
   ```

4. **Use the SDK components** as demonstrated in this example.

## Notes

- This example uses mock data and endpoints for demonstration purposes
- In a real application, replace the example endpoints with your actual API endpoints
- The SDK handles all the complex FFI interactions with the underlying Rust implementation
- All operations are thread-safe and can be called from any queue
- Remember to call `sdk.shutdown()` when your app is terminating to clean up resources

## Troubleshooting

If you encounter build issues:

1. Ensure you have the latest Xcode and Swift toolchain
2. Verify the Owl SDK XCFramework is properly built
3. Check that all dependencies are correctly resolved
4. Clean and rebuild from Xcode (Product > Clean Build Folder), or:
   ```bash
   xcodebuild -project MpSdkExample/MpSdkExample.xcodeproj -scheme MpSdkExample -destination 'generic/platform=iOS' clean build
   ```

For runtime issues:

1. Check the console output for detailed error messages
2. Verify your API endpoints are accessible
3. Ensure proper network permissions in your app
4. Check authentication credentials and tokens
