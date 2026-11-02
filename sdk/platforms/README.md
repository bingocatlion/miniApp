# Platform-Specific Packages

This directory contains platform-specific packages and wrappers for the Owl SDK.

## Structure

- `android/` - Android library (Kotlin/Java) with AAR packaging
- `ios/` - iOS framework (Swift) with XCFramework and CocoaPods/SPM support
- `flutter/` - Flutter plugin that wraps the Dart FFI bindings

## Build Process

Each platform directory contains its own build scripts and configuration:

1. **Android**: Uses Gradle for building AAR packages
2. **iOS**: Uses Xcode and Swift Package Manager for building XCFramework
3. **Flutter**: Uses Flutter's plugin system with platform channels

## Usage

These packages are built on top of the core FFI bindings and provide platform-specific conveniences and integrations.

### Android

```kotlin
implementation 'co.mp:sdk-android:0.1.0'
```

### iOS (CocoaPods)

```ruby
pod 'MpSdk', '~> 0.1.0'
```

### iOS (Swift Package Manager)

```swift
.package(url: "https://github.co/mp/sdk", from: "0.1.0")
```

### Flutter

```yaml
dependencies:
  mp_sdk: ^0.1.0
```