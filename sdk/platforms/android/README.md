# Owl SDK for Android

A comprehensive Android SDK for authentication, file management, and real-time messaging built with Kotlin and UniFFI.

Platform hosts use `MpSdkBuilder`, `MpSdk.bindApp`, and `AppSession.im()`. See the [platform host binding guide](../../../docs/detailed-design/sdk/bindings.md#3-androidkotlin).

Use `AppSession` for authorized file transfers and `FileManager.openLocal(storageRoot)` for local media and cache operations.

The upstream example module uses the integrated client. Build its compatibility AAR with `MP_SDK_LEGACY_CLIENT=true sdk/scripts/build-android.sh` in an isolated checkout. The P2P example also uses `MP_P2P_IROH=true` during the build and `-Pmp.p2p=true` in Gradle.

Run the legacy HTTP logout instrumentation with the matching compatibility bindings and the Gradle property `-Pmp.android.legacyClient=true`.

## Verify the Android release

Run the SDK build and release checks from the repository root with Java 17 and the Android NDK configured. Use the same NDK for both Gradle packages.

ARM64 release builds use Rust size optimization, fat LTO, and one codegen unit by default. The size profile raises LLVM's minimum outlining benefit to 32 bytes to reduce the exception-unwind table overhead. The SDK build accepts explicit Cargo release profile overrides, and each ABI is configured independently.

```sh
sdk/scripts/build-android.sh --all-abis
(
  cd sdk/platforms/android
  ./gradlew --no-daemon -Pmp.android.abis=arm64-v8a,armeabi-v7a,x86_64 \
    "-Pmp.android.ndkDir=$ANDROID_NDK_HOME" \
    test generatePomFileForReleasePublication assembleDebugAndroidTest
)
python3 scripts/ci/stage_android_jitpack_release.py \
  --llvm-nm "$(command -v llvm-nm)" \
  --apk sdk/platforms/android/build/outputs/apk/androidTest/debug/mp-sdk-android-debug-androidTest.apk \
  --output "$(mktemp -d)/jitpack"
```

Put the NDK's `llvm-nm` on `PATH` before running the staging command. Staging scans the uncompressed contents of both packages for management routes, compares all three SDK libraries byte for byte, and records the instrumentation APK SHA-256 in `receipt.json`. The staged checkout contains the consumer AAR and POM. Use `connectedDebugAndroidTest` separately to execute instrumentation on a device.

## Features

- **Authentication**: Secure login/logout with token management and MFA support
- **File Management**: Upload/download files with progress tracking and resumable transfers
- **Real-time Messaging**: WebSocket-based messaging with typing indicators and read receipts
- **Coroutine Integration**: Full Kotlin coroutines support with Flow-based reactive APIs
- **Android Lifecycle**: Proper Android lifecycle management and resource cleanup
- **Type Safety**: Comprehensive error handling with sealed result classes

## Requirements

- Android API Level 21+ (Android 5.0+)
- Kotlin 1.8+
- Coroutines 1.7+

Application video composition uses Airbnb Lottie Android 6.7.1 to rasterize TGS tracks. The dependency is listed in the SDK's Maven publication and uses the Apache License 2.0. [Lottie Android license](https://github.com/airbnb/lottie-android/blob/v6.7.1/LICENSE)

## Installation

### Gradle (build.gradle.kts)

```kotlin
dependencies {
    implementation("co.mp:mp-sdk:0.1.0")
}
```

### Maven

```xml
<dependency>
    <groupId>co.mp</groupId>
    <artifactId>mp-sdk</artifactId>
    <version>0.1.0</version>
</dependency>
```

## Quick Start

### 1. Initialize the SDK

```kotlin
class MyApplication : Application() {
    override fun onCreate() {
        super.onCreate()

        val config = SdkConfig(
            apiEndpoint = "https://api.example.com",
            storagePath = filesDir.absolutePath,
            debugLogging = BuildConfig.DEBUG,
            deviceName = "My Android App"
        )

        MpSdk.initialize(config, this)
    }
}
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

### 2. Authentication

```kotlin
class MainActivity : AppCompatActivity() {
    private lateinit var authManager: AndroidAuthManager

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val sdk = MpSdk.getInstance()
        authManager = sdk.getAuthManager()

        // Observe authentication status
        lifecycleScope.launch {
            authManager.authStatus.collect { status ->
                when (status) {
                    AuthStatus.AUTHENTICATED -> {
                        // User is logged in
                    }
                    AuthStatus.NOT_AUTHENTICATED -> {
                        // User needs to log in
                    }
                    else -> {
                        // Handle other states
                    }
                }
            }
        }
    }

    private fun login() {
        lifecycleScope.launch {
            val result = authManager.login("username", "password")
            when (result) {
                is LoginResult.Success -> {
                    // Login successful
                    val session = result.session
                }
                is LoginResult.Failure -> {
                    // Handle login error
                    val error = result.error
                }
            }
        }
    }
}
```

### 3. File Operations

```kotlin
private fun uploadFile() {
    lifecycleScope.launch {
        val fileManager = MpSdk.getInstance().getFileManager()

        val result = fileManager.uploadFile(
            fileData = fileBytes,
            filename = "document.pdf"
        ) { current, total ->
            // Update progress UI
            val progress = (current * 100 / total).toInt()
            progressBar.progress = progress
        }

        when (result) {
            is FileUploadResult.Success -> {
                val fileId = result.fileId
                // File uploaded successfully
            }
            is FileUploadResult.Failure -> {
                // Handle upload error
            }
        }
    }
}

private fun downloadFile(fileId: String) {
    lifecycleScope.launch {
        val fileManager = MpSdk.getInstance().getFileManager()

        val result = fileManager.downloadFile(fileId) { current, total ->
            // Update progress UI
            val progress = (current * 100 / total).toInt()
            progressBar.progress = progress
        }

        when (result) {
            is FileDownloadResult.Success -> {
                val fileData = result.data
                // Process downloaded file
            }
            is FileDownloadResult.Failure -> {
                // Handle download error
            }
        }
    }
}
```

### 4. Native Video Compression Upload

The Android platform layer registers a `PlatformMediaProcessor` with Rust `FileManager`. `Context`, `ContentResolver`, LightCompressor, and Android media APIs stay inside Kotlin glue; Rust SDK owns cache import, cover-before-video upload ordering, encryption, media relation writing, and progress stages.

Use the Rust high-level upload flow in a coroutine. The facade factory registers the processors before returning. Call `registerPlatformMediaProcessor()` to register the default Android upload processor with a custom timeout.

```kotlin
val facade = MpAndroidFileResourceFacade.create(applicationContext, fileManager)

val preparedVideoJson = fileManager.prepareLocalFileFromPathJson(
    localPath = copiedVideoPath,
    mimeType = "video/quicktime",
)
val videoLocalFileId = JSONObject(preparedVideoJson).getString("file_id")

val resultJson = fileManager.`prepareAndUploadVideoExtractingCoverJson`(
    videoLocalFileId = videoLocalFileId,
    optionsJson = JSONObject()
        .put(
            "transcode",
            JSONObject()
                .put("policy", "ForcePlatformNative")
                .put("resolution_preset", "720p")
                .put("quality", "medium")
                .put("video_codec", "h264")
                .put("audio_codec", "aac")
                .put("container", "mp4")
                .put("disable_audio", false),
        )
        .put(
            "cover",
            JSONObject()
                .put("enabled", true)
                .put("format", "jpg")
                .put("quality", 72)
                .put("time_ms", 0),
        )
        .put("encrypt", true)
        .toString(),
    progressListener = progressListener,
)
```

For `content://` input, the app must hold read permission and copy the stream into app cache or SDK staging before calling `prepareLocalFileFromPathJson`. The current Android processor uses the extracted LightCompressor MediaCodec/EGL/MP4Builder pipeline for H.264/MP4 compression and transcode, then extracts JPG/PNG covers with Android native media APIs. If `ForcePlatformNative` is selected and no processor is registered, the SDK returns `platform_media_processor_not_registered` instead of crashing.

`prepareAndUploadNativeCompressedVideoJson(...)` remains available as a transitional helper and low-level example. New App code should prefer `prepareAndUploadVideoExtractingCoverJson(...)` so Rust SDK controls cache IDs, encryption, upload dependencies, and media relation metadata. VP9/WebM and complex media tasks remain explicit low-level `FileManager.enqueueMediaTaskJson(...)` workflows.

### 5. Animation Emoji and WebM Custom Emoji Example

The example app also includes a native TGS player and a WebM custom emoji player. TGS loads directly from bundled assets. WebM custom emoji imports the local asset into SDK file cache with `FileManager.importLocalMediaFile(...)`, then decodes frames through the linked FFmpeg/libvpx VP9 path instead of relying on Android system player support.

Instrumentation closure:

```bash
cd sdk-workspace/platforms/android
./gradlew :examples:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=co.mp.sdk.examples.AndroidNativeVideoCompressionExampleInstrumentedTest
```

This runs compression, MP4 transcode, TGS first-frame render, and WebM RGBA frame sequence decode against `assets/media/demos_video.mov` and `assets/animation_emoji/WEBM_AgADLT8AAgiT0Uk.webm`.

### 6. Real-time Messaging

```kotlin
private fun setupMessaging() {
    lifecycleScope.launch {
        val messagingClient = MpSdk.getInstance().getMessagingClient()

        // Observe connection state
        messagingClient.connectionState.collect { state ->
            when (state) {
                ConnectionState.CONNECTED -> {
                    // Ready to send/receive messages
                }
                ConnectionState.DISCONNECTED -> {
                    // Connection lost
                }
                else -> {
                    // Handle other states
                }
            }
        }
    }

    lifecycleScope.launch {
        // Observe incoming messages
        messagingClient.messages.collect { message ->
            // Display new message in UI
            displayMessage(message)
        }
    }

    // Connect to messaging server
    lifecycleScope.launch {
        val result = messagingClient.connect()
        when (result) {
            is ConnectionResult.Success -> {
                // Connected successfully
            }
            is ConnectionResult.Failure -> {
                // Handle connection error
            }
        }
    }
}

private fun sendMessage() {
    lifecycleScope.launch {
        val messagingClient = MpSdk.getInstance().getMessagingClient()

        val result = messagingClient.sendMessage(
            content = "Hello, World!",
            recipient = "user123"
        )

        when (result) {
            is MessageSendResult.Success -> {
                val messageId = result.messageId
                // Message sent successfully
            }
            is MessageSendResult.Failure -> {
                // Handle send error
            }
        }
    }
}
```

### 7. App-facing Difference Harness

`RealBackendDifferenceHarness` is a production-path validation harness for the
Android API surface. It configures the protocol runtime with a real backend
auth JSON payload, forces SQLite updates storage, reads scoped private history
with `getMessageHistoryWithCursor(...)`, and checks that `holeOpenTotal` and
`holeCloseTotal` increase while `historyFetchTotal` does not. This proves the
App-facing path uses `updates.getDifference` to close local holes instead of
falling back to bare `messages.getHistory`.

```kotlin
val result = RealBackendDifferenceHarness.run(
    RealBackendDifferenceHarnessConfig(
        apiEndpoint = "ws://127.0.0.1:18082/ws/integrated",
        appId = 9,
        receiverUserId = 42002,
        senderUserId = 42001,
        receiverAuthJson = authJson,
        storageDir = "${context.filesDir}/mp-sdk", // a directory, not a .sqlite file
        expectedText = "android-app-facing-difference",
    )
)
```

The API-shape guard can be run without a live backend:

```bash
cd sdk-workspace/platforms/android
./gradlew :testDebugUnitTest --tests co.mp.sdk.RealBackendDifferenceHarnessTest
```

The real backend instrumentation harness uses the same `RealBackendDifferenceHarness`
against a running backend. It is wired for the shared service-process smoke script
and can also be run directly:

```bash
cd sdk-workspace/platforms/android
./gradlew :connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=co.mp.sdk.RealBackendDifferenceHarnessInstrumentedTest \
  -Pandroid.testInstrumentationRunnerArguments.apiEndpoint="ws://127.0.0.1:18082/ws/integrated" \
  -Pandroid.testInstrumentationRunnerArguments.appId="9" \
  -Pandroid.testInstrumentationRunnerArguments.receiverUserId="42002" \
  -Pandroid.testInstrumentationRunnerArguments.senderUserId="42001" \
  -Pandroid.testInstrumentationRunnerArguments.receiverAuthJson="${RECEIVER_AUTH_JSON}" \
  -Pandroid.testInstrumentationRunnerArguments.storageDir="/data/local/tmp/mp-android-sdk-storage" \
  -Pandroid.testInstrumentationRunnerArguments.expectedText="android-app-facing-difference"
```

## Advanced Usage

### Custom Configuration

```kotlin
val config = SdkConfig(
    apiEndpoint = "https://api.example.com",
    storagePath = filesDir.absolutePath,
    cacheSizeLimit = 100 * 1024 * 1024, // 100MB
    chunkSize = 1024 * 1024, // 1MB chunks
    enableAutoRetry = true,
    maxConcurrentUploads = 3,
    maxConcurrentDownloads = 5,
    debugLogging = BuildConfig.DEBUG,
    deviceName = Build.MODEL,
    connectTimeoutSecs = 30,
    requestTimeoutSecs = 60
)
```

### Error Handling

```kotlin
// All SDK operations return sealed result classes for type-safe error handling
when (val result = authManager.login(username, password)) {
    is LoginResult.Success -> {
        // Handle success
        val session = result.session
    }
    is LoginResult.Failure -> {
        // Handle specific error
        when (result.error) {
            "Invalid credentials" -> showInvalidCredentialsError()
            "Network error" -> showNetworkError()
            else -> showGenericError(result.error)
        }
    }
}
```

### Lifecycle Management

```kotlin
class MyActivity : AppCompatActivity() {
    override fun onDestroy() {
        super.onDestroy()

        // SDK automatically handles cleanup, but you can also manually disconnect
        if (MpSdk.isInitialized()) {
            val messagingClient = MpSdk.getInstance().getMessagingClient()
            messagingClient.disconnect()
        }
    }
}
```

## Permissions

Add these permissions to your `AndroidManifest.xml`:

```xml
<!-- Required for network operations -->
<uses-permission android:name="android.permission.INTERNET" />
<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />

<!-- Optional for file operations -->
<uses-permission android:name="android.permission.READ_EXTERNAL_STORAGE" />
<uses-permission android:name="android.permission.WRITE_EXTERNAL_STORAGE" />
```

## ProGuard/R8

The SDK includes ProGuard rules automatically. No additional configuration needed.

## Example App

See the complete example in `AndroidExampleActivity.kt` which demonstrates:
- Native video compression and MP4 transcode with bundled `assets/media/demos_video.mov`, `MpNativeVideoCompressor`, progress/completion callbacks, and cancel control.

- SDK initialization
- User authentication
- File upload/download with progress
- Real-time messaging
- Connection state management
- Error handling

## Architecture

The Android SDK is built with:

- **UniFFI**: Cross-platform FFI bindings from Rust core
- **Kotlin Coroutines**: Async/await support with structured concurrency
- **StateFlow/SharedFlow**: Reactive state management
- **Android Lifecycle**: Proper resource management
- **Type Safety**: Sealed classes for error handling

## Performance

- **Zero-copy**: Efficient data transfer for large files
- **Chunked uploads**: Resumable file transfers
- **Connection pooling**: Optimized network usage
- **Memory management**: Automatic cleanup with `android_cleaner`

## Support

- **Minimum SDK**: API 21 (Android 5.0)
- **Target SDK**: API 34 (Android 14)
- **Architectures**: arm64-v8a, armeabi-v7a, x86_64, x86

## Building from Source

### Prerequisites

1. Install Android SDK and NDK
2. Install Rust and required targets:
   ```bash
   rustup target add aarch64-linux-android
   rustup target add armv7-linux-androideabi
   rustup target add x86_64-linux-android
   rustup target add i686-linux-android
   ```
3. Install cargo-ndk:
   ```bash
   cargo install cargo-ndk
   ```

### Build Steps

1. **Build Rust libraries**:
   ```bash
   cd ../../scripts
   ./build-android.sh
   ```

2. **Build Android library**:
   ```bash
   ./gradlew build
   ```

3. **Run tests**:
   ```bash
   ./gradlew test
   ./gradlew connectedAndroidTest
   ```

## License

MIT License - see LICENSE file for details.
