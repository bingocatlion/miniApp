# Owl SDK for iOS

Swift bindings for the Owl SDK, providing authentication, file management, and messaging capabilities for iOS applications.

Platform hosts use `MpSdkBuilder`, `MpSdk.bindApp`, and `AppSession.im()`. See the [native host binding guide](../../../docs/detailed-design/sdk/bindings.md#21-新增-udl节选).

The upstream examples that call `createClient` use a compatibility XCFramework. Set `MP_SDK_LEGACY_CLIENT=true` for `sdk/scripts/build-ios.sh`, or include `legacy-client` in `MP_SDK_FFI_FEATURES` for `sdk/scripts/build-xcframework.sh --sync-swift`.

## Features

- **Authentication**: User login, logout, and token management
- **File Operations**: Upload, download, and manage files with progress tracking
- **Messaging**: Real-time messaging with connection state management
- **Cross-platform**: Supports iOS 12.0+, macOS 10.15+, watchOS 5.0+, and tvOS 12.0+

## Installation

### Swift Package Manager

Add the following to your `Package.swift` file:

```swift
dependencies: [
    .package(url: "https://github.co/mp/sdk", from: "0.1.0")
]
```

Or add it through Xcode:
1. File → Add Package Dependencies
2. Enter the repository URL: `https://github.co/mp/sdk`
3. Select the version and add to your target

### CocoaPods

Add to your `Podfile`:

```ruby
pod 'MpSdk', '~> 0.1.0'
```

## Quick Start

### Initialize the SDK

```swift
import MpSdk

let config = MpSdk.Config(
    apiEndpoint: "https://your-api-endpoint.com",
    storagePath: nil, // Storage DIRECTORY; nil uses the defaults (see "Storage directory")
    cacheSizeLimit: 100 * 1024 * 1024, // 100MB
    chunkSize: 1024 * 1024, // 1MB
    enableAutoRetry: true
)

let sdk = MpSdk(config: config)
try sdk.initialize()
```

### Storage directory (`storagePath`)

`storagePath` names a **directory**, not a database file (decision 2026-10-28,
D-SDK-FFI-01). The SDK creates the directory if it is missing and keeps all of
its stores inside it: `messaging_storage.db`, `updates_storage.db`, the
file-task sidecar `messaging_storage.db.file_tasks.sqlite` and `file_cache/`.
`":memory:"` keeps every database in memory. A database file path (an existing
file, or a name ending in `.db`, `.sqlite`, `.sqlite3`, `.redb` or `.db3`) fails
initialization with `ConfigurationError`; the error detail says
"storage_path must be a directory". `clearCache()` removes only `file_cache/`,
and `clearAllData()` removes only the SDK-owned entries, never other files in
the directory. Apps that used to pass a file such as `<dir>/updates.sqlite`
must pass a directory such as `<dir>/mp-sdk`; data in the old file is not
migrated automatically.

### Authentication

```swift
let authManager = AuthManager(apiEndpoint: "https://your-api-endpoint.com")

// Login
try authManager.login(username: "your-username", password: "your-password")

// Check authentication status
if authManager.isAuthenticated {
    print("User is authenticated")
    print("Token: \(authManager.token ?? "No token")")
}

// Logout
try authManager.logout()
```

### File Operations

```swift
let fileClient = try FileClient(apiEndpoint: "https://your-api-endpoint.com", authManager: authManager)
let fileManager = try await FileManager.create(fileClient: fileClient)

final class MyProgressListener: ProgressListener {
    func onProgress(current: UInt64, total: UInt64) {
        guard total > 0 else { return }
        let progress = Double(current) / Double(total) * 100
        print("Transfer progress: \(progress)%")
    }

    func onProgressWithSpeed(current: UInt64, total: UInt64, speedBytesPerSec: Double) {}
    func onStageChanged(stageName: String, stageDescription: String) {}
    func onError(errorMessage: String) {}
    func onCompleted() {}
    func onCancelled() {}
}

let progressListener = MyProgressListener()
let fileData = Data("Hello, World!".utf8)

let fileId = try await fileManager.uploadLargeFile(
    fileData: fileData,
    filename: "hello.txt",
    progressListener: progressListener
)

// Download a file
let downloadedData = try await fileManager.downloadFile(
    fileId: fileId,
    progressListener: progressListener
)
```

### Native Video Compression Upload

The iOS platform layer registers a `PlatformMediaProcessor` with Rust `FileManager`. AVFoundation objects, security-scoped URL handling, and native compressor details stay inside Swift glue; Rust SDK owns cache import, cover-before-video upload ordering, encryption, media relation writing, and progress stages.

Use the Rust high-level upload flow. The async facade initializer registers the processors before returning. Call `registerPlatformMediaProcessor()` to register the default iOS upload processor with a custom timeout.

```swift
let facade = await MpFileResourceFacade(fileManager: fileManager)

let preparedVideoJson = try await fileManager.prepareLocalFileFromPathJson(
    localPath: pickedVideoUrl.path,
    mimeType: "video/quicktime"
)
let preparedData = preparedVideoJson.data(using: .utf8)!
let prepared = try JSONSerialization.jsonObject(with: preparedData) as! [String: Any]
let videoLocalFileId = prepared["file_id"] as! String

let resultJson = try fileManager.prepareAndUploadVideoExtractingCoverJson(
    videoLocalFileId: videoLocalFileId,
    optionsJson: """
    {
      "transcode": {
        "policy": "ForcePlatformNative",
        "resolution_preset": "720p",
        "quality": "medium",
        "video_codec": "h264",
        "audio_codec": "aac",
        "container": "mp4",
        "disable_audio": false
      },
      "cover": {
        "enabled": true,
        "format": "jpg",
        "quality": 72,
        "time_ms": 0
      },
      "encrypt": true
    }
    """,
    progressListener: progressListener
)
```

Native compression is available on iOS/tvOS targets through AVFoundation. The facade opens security-scoped URLs only while preparing readable local input for the platform processor. If `ForcePlatformNative` is selected and no processor is registered, the SDK returns `platform_media_processor_not_registered` instead of crashing.

`prepareAndUploadNativeCompressedVideoJson(...)` remains available as a transitional helper and low-level example. New App code should prefer `prepareAndUploadVideoExtractingCoverJson(...)` so Rust SDK controls cache IDs, encryption, upload dependencies, and media relation metadata. VP9/WebM and complex media tasks remain explicit low-level `FileManager.enqueueMediaTaskJson(...)` workflows.

### Messaging

```swift
let messagingClient = try await MessagingClient.create(apiEndpoint: "https://your-api-endpoint.com", authManager: authManager)

// Set up listeners
class MyMessageListener: MessageListener {
    func onMessage(_ message: Message) {
        print("Received message: \(message.content) from \(message.sender)")
    }
}

class MyConnectionListener: ConnectionStateListener {
    func onStateChange(_ state: ConnectionState) {
        switch state {
        case .connected:
            print("Connected to messaging service")
        case .disconnected:
            print("Disconnected from messaging service")
        case .connecting:
            print("Connecting...")
        case .reconnecting:
            print("Reconnecting...")
        }
    }
}

messagingClient.messageListener = MyMessageListener()
messagingClient.connectionStateListener = MyConnectionListener()

// Connect and send messages
try messagingClient.connect()
try messagingClient.sendMessage(content: "Hello!", recipient: "user123")

// Get scoped private history. Pass the peer user id as conversationId so the
// native runtime enters the core hole-aware history path.
let messages = try messagingClient.getMessageHistoryWithCursor(
    limit: 50,
    cursor: nil,
    conversationId: "user123"
)
```

### App-facing Difference Harness

`RealBackendDifferenceHarness` is a validation harness for the iOS API surface.
It creates a storage-configured `MessagingClient`, configures the protocol
runtime with an `AUTH_JSON:` token, reads scoped private history with
`getMessageHistoryWithCursor(...)`, and asserts that local hole open / close
metrics increase while `historyFetchTotal` stays unchanged. That makes the
expected production path explicit: App code should recover offline private
history through `updates.getDifference` and local hole closure, not by calling
bare `messages.getHistory`.

```swift
let result = try RealBackendDifferenceHarness.run(
    RealBackendDifferenceHarnessConfig(
        apiEndpoint: "ws://127.0.0.1:18082/ws/integrated",
        appId: 9,
        receiverUserId: 42002,
        senderUserId: 42001,
        receiverAuthJson: authJson,
        storageDir: "\(documentsDir)/mp-sdk", // a directory, not a .sqlite file
        expectedText: "ios-app-facing-difference"
    )
)
```

The Swift API-shape test is currently guarded by source/static checks because
plain `swift test` on macOS is blocked by existing package issues:
`CADisplayLink` macOS availability and missing UniFFI C symbols such as
`RustBuffer`. Use the iOS simulator / device build pipeline for full iOS binary
verification after those package-level blockers are cleared.

The optional real backend XCTest is
`RealBackendDifferenceHarnessTests.testAppFacingDifferenceHarnessAgainstRealBackendWhenConfigured`.
It reads `IOS_API_ENDPOINT`, `APP_ID`, `RECEIVER_PROTOCOL_USER_ID`,
`SENDER_PROTOCOL_USER_ID`, `RECEIVER_AUTH_JSON`, `STORAGE_DIR` (a directory), and
`MESSAGE_TEXT` from the environment, and skips when `IOS_API_ENDPOINT` is not
configured. The backend service-process smoke script exposes
`SKIP_IOS_APP_HARNESS=0` plus `IOS_APP_HARNESS_CMD` so an iOS simulator or
device runner can execute that XCTest and report `ios_app_difference=ok`.

## Requirements Fulfilled

This implementation fulfills the following requirements:

- **Requirement 3.2**: ✅ THE iOS bindings SHALL 支持 iOS 12.0+
- **Requirement 3.2**: ✅ THE iOS bindings SHALL 提供 Swift Package Manager 支持
- **Requirement 3.8**: ✅ THE iOS bindings SHALL 提供 Swift 友好的 API 命名

## Current Status

✅ **Completed**:
- Complete Swift API surface with type-safe interfaces
- Swift Package Manager support
- Comprehensive test coverage (12 tests passing)
- Error handling with localized descriptions
- Progress tracking and callback support
- Cross-platform support (iOS, macOS, watchOS, tvOS)

⏳ **In Progress**:
- FFI integration with Rust core (placeholder implementations currently)
- XCFramework generation for binary distribution

## Building and Testing

```bash
# Build the Swift package
swift build

# Run tests
swift test

# All tests should pass:
# Test Suite 'All tests' passed at 2026-01-28 16:46:30.036.
# Executed 12 tests, with 0 failures (0 unexpected) in 0.006 (0.009) seconds
```

## Requirements

- iOS 12.0+ / macOS 10.15+ / watchOS 5.0+ / tvOS 12.0+
- Swift 5.9+
- Xcode 15.0+

## License

MIT License - see LICENSE file for details.
