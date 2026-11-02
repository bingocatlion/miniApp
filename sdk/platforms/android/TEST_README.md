# Owl SDK Android Tests

This document describes the comprehensive test suite for the Owl SDK Android bindings, implementing **Requirements 10.2 and 10.6**.

## Test Structure

### Unit Tests (`src/test/kotlin/`)

Located in `src/test/kotlin/co/mp/sdk/`, these tests run on the JVM using Robolectric for Android framework simulation.

#### 1. MpSdkUnitTest.kt
**Comprehensive SDK component testing:**
- ✅ SDK Configuration creation and validation
- ✅ Authentication manager functionality
- ✅ File operations (client and manager)
- ✅ Messaging client operations
- ✅ Error type verification
- ✅ Integration testing between components

**Key Test Categories:**
- SDK Configuration Tests (valid/invalid parameters)
- Authentication Tests (login, logout, token management)
- File Operations Tests (upload, download, cache management)
- Messaging Tests (connection states, message handling)
- Integration Tests (component interaction)

#### 2. CallbackMechanismTest.kt
**Callback mechanism comprehensive testing:**
- ✅ ProgressListener functionality and thread safety
- ✅ MessageListener callback handling
- ✅ ConnectionStateListener state transitions
- ✅ Callback performance testing (10,000+ callbacks)
- ✅ Concurrent callback execution
- ✅ Memory management for callbacks
- ✅ Error handling in callbacks

**Key Test Categories:**
- Basic callback functionality
- Thread safety with concurrent access
- Performance testing with high callback volumes
- Error handling and recovery
- Memory leak prevention

#### 3. ErrorHandlingTest.kt
**Comprehensive error handling verification:**
- ✅ All SdkError types (NetworkError, AuthenticationError, etc.)
- ✅ Error message accuracy and formatting
- ✅ Input validation errors
- ✅ Network error simulation
- ✅ File operation error scenarios
- ✅ Authentication error handling
- ✅ Error recovery mechanisms

**Key Test Categories:**
- SDK Error type verification
- Authentication error scenarios
- File operation error handling
- Messaging error scenarios
- Network error simulation
- Callback error handling
- Error recovery testing

#### 4. ExamplesTest.kt
**Example code verification:**
- ✅ Data model creation (SdkConfig, AuthToken, User, etc.)
- ✅ Interface implementations
- ✅ Basic functionality verification

### Instrumentation Tests (`src/androidTest/kotlin/`)

Located in `src/androidTest/kotlin/co/mp/sdk/`, these tests run on real Android devices/emulators.

#### 1. MpSdkInstrumentationTest.kt
**Android-specific functionality testing:**
- ✅ SDK initialization with Android Context
- ✅ File operations with Android storage
- ✅ Messaging with Android context
- ✅ Android storage integration
- ✅ Performance testing on real devices
- ✅ Memory usage verification
- ✅ Error handling in Android environment

**Key Test Categories:**
- Android Context integration
- File system operations on Android
- Performance on real devices
- Memory management
- Android-specific error scenarios

#### 2. CallbackInstrumentationTest.kt
**Android callback mechanism testing:**
- ✅ Main thread callback execution
- ✅ UI thread safety verification
- ✅ Background thread callback handling
- ✅ Android lifecycle integration
- ✅ Performance on Android devices
- ✅ Memory management with callbacks
- ✅ UI update simulation

**Key Test Categories:**
- Main thread callback execution
- Thread safety verification
- Android lifecycle integration
- Performance on real devices
- Memory management
- UI integration testing

## Test Requirements Coverage

### Requirement 10.2: Kotlin Unit Tests
✅ **Fully Implemented**
- Comprehensive unit tests for all SDK components
- Authentication, file operations, messaging testing
- Error handling verification
- Callback mechanism testing
- Integration testing between components

### Requirement 10.6: Callback and Error Testing
✅ **Fully Implemented**
- Progress callback testing (thread safety, performance)
- Message listener callback testing
- Connection state callback testing
- Comprehensive error handling for all error types
- Error recovery mechanism testing
- Callback error handling and recovery

## Running Tests

### Prerequisites
1. **Android SDK** installed and configured
2. **Java 17** or higher
3. **Kotlin bindings** generated from UniFFI
4. **JNI libraries** built and copied to `src/main/jniLibs/`

### Quick Test Execution
```bash
# Run all tests (unit + instrumentation if device available)
./run-tests.sh

# Run only unit tests
./gradlew test

# Run only instrumentation tests (requires Android device/emulator)
./gradlew connectedAndroidTest
```

### Detailed Test Commands

#### Unit Tests
```bash
# Run all unit tests
./gradlew testDebugUnitTest

# Run specific test class
./gradlew testDebugUnitTest --tests "co.mp.sdk.MpSdkUnitTest"

# Run with verbose output
./gradlew testDebugUnitTest --info

# Generate test report
./gradlew testDebugUnitTest
# Report: build/reports/tests/testDebugUnitTest/index.html
```

#### Instrumentation Tests
```bash
# Ensure Android device/emulator is connected
adb devices

# Run all instrumentation tests
./gradlew connectedAndroidTest

# Run specific instrumentation test
./gradlew connectedAndroidTest -Pandroid.testInstrumentationRunnerArguments.class=co.mp.sdk.MpSdkInstrumentationTest

# Generate instrumentation test report
# Report: build/reports/androidTests/connected/index.html
```

### Test Suites
```bash
# Run unit test suite
./gradlew testDebugUnitTest --tests "co.mp.sdk.MpSdkTestSuite"

# Run instrumentation test suite
./gradlew connectedAndroidTest -Pandroid.testInstrumentationRunnerArguments.class=co.mp.sdk.MpSdkInstrumentationTestSuite
```

## Test Configuration

### Unit Test Configuration
- **Test Runner**: JUnit 4
- **Android Framework**: Robolectric 4.11.1
- **Coroutines Testing**: kotlinx-coroutines-test 1.7.3
- **Mocking**: MockK 1.13.8
- **Target SDK**: 34 (Android 14)
- **Min SDK**: 21 (Android 5.0)

### Instrumentation Test Configuration
- **Test Runner**: AndroidJUnitRunner
- **Target Device**: Android 5.0+ (API 21+)
- **Test Framework**: AndroidX Test
- **UI Testing**: Espresso (for future UI tests)

## Test Coverage

### Component Coverage
- ✅ **SdkClient**: Creation, initialization, component access, shutdown
- ✅ **AuthManager**: Login, logout, token management, validation
- ✅ **FileClient**: Upload, download operations
- ✅ **FileManager**: Large file handling, cache management, metadata
- ✅ **MessagingClient**: Connection, messaging, state management

### Callback Coverage
- ✅ **ProgressListener**: Progress updates, thread safety, performance
- ✅ **MessageListener**: Message delivery, concurrent handling
- ✅ **ConnectionStateListener**: State transitions, error states

### Error Coverage
- ✅ **NetworkError**: Connection timeouts, server errors
- ✅ **AuthenticationError**: Invalid credentials, token errors
- ✅ **FileOperationError**: File not found, permission errors
- ✅ **InvalidInput**: Validation errors, parameter errors
- ✅ **OperationCancelled**: User cancellation scenarios
- ✅ **StorageError**: Database and storage errors
- ✅ **Unknown**: Unexpected error scenarios

## Performance Benchmarks

### Unit Test Performance
- **Callback Performance**: < 0.1ms average per callback (10,000 callbacks)
- **Memory Usage**: < 50MB increase for 10 SDK instances
- **Thread Safety**: 100 concurrent callbacks handled correctly

### Instrumentation Test Performance
- **Device Callback Performance**: < 5ms average per callback (1,000 callbacks)
- **Memory Usage**: < 100MB for 10,000 message callbacks
- **UI Thread Safety**: All callbacks execute correctly on main thread

## Troubleshooting

### Common Issues

#### 1. JNI Library Not Found
```
Error: java.lang.UnsatisfiedLinkError: No implementation found for...
```
**Solution**: Ensure JNI libraries are built and copied:
```bash
cd ../../bindings-ffi
cargo build --release --target aarch64-linux-android
cd ../platforms/android
./gradlew copyJniLibs
```

#### 2. Kotlin Bindings Missing
```
Error: Unresolved reference: SdkClient
```
**Solution**: Generate Kotlin bindings:
```bash
./gradlew generateKotlinBindings
```

#### 3. Instrumentation Tests Fail
```
Error: No connected devices!
```
**Solution**: Start Android emulator or connect device:
```bash
# Start emulator
emulator -avd <your_avd_name>

# Or connect physical device with USB debugging enabled
adb devices
```

#### 4. Test Timeout
```
Error: Test timed out after 30 seconds
```
**Solution**: Increase timeout in test configuration or check for deadlocks.

### Debug Tips

1. **Enable Verbose Logging**:
   ```bash
   ./gradlew test --info --stacktrace
   ```

2. **Run Single Test**:
   ```bash
   ./gradlew test --tests "co.mp.sdk.MpSdkUnitTest.test SDK configuration creation"
   ```

3. **Check Test Reports**:
   - Unit Tests: `build/reports/tests/testDebugUnitTest/index.html`
   - Instrumentation: `build/reports/androidTests/connected/index.html`

4. **Memory Debugging**:
   ```bash
   # Run with memory profiling
   ./gradlew test -Dorg.gradle.jvmargs="-Xmx2g -XX:+HeapDumpOnOutOfMemoryError"
   ```

## Continuous Integration

### GitHub Actions Integration
```yaml
- name: Run Android Unit Tests
  run: |
    cd sdk-workspace/platforms/android
    ./gradlew testDebugUnitTest

- name: Run Android Instrumentation Tests
  uses: reactivecircus/android-emulator-runner@v2
  with:
    api-level: 29
    script: |
      cd sdk-workspace/platforms/android
      ./gradlew connectedAndroidTest
```

### Test Reporting
- Unit test results: JUnit XML format
- Coverage reports: JaCoCo format
- Performance metrics: Custom JSON format

## Future Enhancements

### Planned Test Additions
- [ ] UI tests using Espresso
- [ ] Network integration tests with mock server
- [ ] Performance regression tests
- [ ] Stress testing with large files
- [ ] Battery usage testing
- [ ] Accessibility testing

### Test Automation
- [ ] Automated test execution on PR
- [ ] Performance regression detection
- [ ] Test result notifications
- [ ] Coverage threshold enforcement

---

## Summary

The Owl SDK Android test suite provides comprehensive coverage of:

✅ **Requirements 10.2**: Complete Kotlin unit tests for all SDK components  
✅ **Requirements 10.6**: Thorough callback mechanism and error handling testing

**Test Statistics:**
- **Total Tests**: 100+ test methods
- **Unit Tests**: 80+ test methods across 4 test classes
- **Instrumentation Tests**: 20+ test methods across 2 test classes
- **Coverage**: All major SDK components and error scenarios
- **Performance**: Validated for high-volume callback scenarios
- **Thread Safety**: Verified for concurrent access patterns

The test suite ensures the Android SDK bindings are production-ready with robust error handling, efficient callback mechanisms, and proper Android integration.