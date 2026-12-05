#!/bin/bash
set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Script configuration
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"
REPO_DIR="$(dirname "$WORKSPACE_DIR")"
FFI_DIR="$WORKSPACE_DIR/bindings-ffi"
DART_DIR="$WORKSPACE_DIR/bindings-dart"
FLUTTER_DIR="$WORKSPACE_DIR/platforms/flutter"
FFMPEG_ROOT="${MP_FFMPEG_ROOT:-$REPO_DIR/ffmpeg_lib}"
# Resolve a caller-relative override before the script changes directories.
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_DIR/target}"
case "$CARGO_TARGET_DIR" in
    /*) ;;
    *) CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR" ;;
esac
export CARGO_TARGET_DIR
DART_BIN="${DART_BIN:-}"
FLUTTER_BIN="${FLUTTER_BIN:-}"
PUB_RUNNER=""

# Dart FFI target architectures and extensions
# Using functions instead of associative arrays for better compatibility

get_platform_name() {
    case "$1" in
        "x86_64-unknown-linux-gnu") echo "linux-x64" ;;
        "aarch64-unknown-linux-gnu") echo "linux-arm64" ;;
        "x86_64-pc-windows-msvc") echo "windows-x64" ;;
        "x86_64-apple-darwin") echo "macos-x64" ;;
        "aarch64-apple-darwin") echo "macos-arm64" ;;
        "aarch64-linux-android") echo "android-arm64" ;;
        "armv7-linux-androideabi") echo "android-arm" ;;
        "x86_64-linux-android") echo "android-x64" ;;
        "i686-linux-android") echo "android-x86" ;;
        "aarch64-apple-ios") echo "ios-arm64" ;;
        "aarch64-apple-ios-sim") echo "ios-arm64-sim" ;;
        "x86_64-apple-ios") echo "ios-x64-sim" ;;
        *) echo "" ;;
    esac
}

get_lib_extension() {
    case "$1" in
        "linux-x64"|"linux-arm64"|"android-arm64"|"android-arm"|"android-x64"|"android-x86") echo "so" ;;
        "windows-x64") echo "dll" ;;
        "macos-x64"|"macos-arm64") echo "dylib" ;;
        "ios-arm64"|"ios-arm64-sim"|"ios-x64-sim") echo "a" ;;
        *) echo "so" ;;
    esac
}

echo -e "${BLUE}🎯 Building Dart FFI bindings for Owl SDK${NC}"
echo -e "${BLUE}=============================================${NC}"

# Function to print status messages
print_status() {
    echo -e "${GREEN}[INFO]${NC} $1"
}

print_warning() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

print_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

feature_list() {
    local base="$1"
    if [ "$FFMPEG_LINKED" = true ]; then
        echo "$base,ffmpeg-linked"
    else
        echo "$base"
    fi
}

check_ffmpeg_bundle() {
    if [ "$FFMPEG_LINKED" != true ]; then
        return 0
    fi

    export MP_FFMPEG_ROOT="$FFMPEG_ROOT"
    print_status "Using linked FFmpeg bundle: $MP_FFMPEG_ROOT"

    if [ "$REQUIRE_LIBVPX" = true ]; then
        "$SCRIPT_DIR/check-ffmpeg-libvpx-vp9-bundle.sh"
    fi
}

# Function to check if a command exists
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

resolve_flutter_bin() {
    if [ -n "$FLUTTER_BIN" ] && [ -x "$FLUTTER_BIN" ]; then
        echo "$FLUTTER_BIN"
        return 0
    fi

    if command_exists flutter; then
        command -v flutter
        return 0
    fi

    local homebrew_flutter="/opt/homebrew/Caskroom/flutter/3.41.7/flutter/bin/flutter"
    if [ -x "$homebrew_flutter" ]; then
        echo "$homebrew_flutter"
        return 0
    fi

    return 1
}

flutter_bundled_dart() {
    local flutter_bin="$1"
    local flutter_dir
    flutter_dir="$(cd "$(dirname "$flutter_bin")/.." && pwd)"
    local bundled="$flutter_dir/bin/cache/dart-sdk/bin/dart"

    if [ -x "$bundled" ]; then
        echo "$bundled"
        return 0
    fi

    bundled="$flutter_dir/bin/dart"
    if [ -x "$bundled" ]; then
        echo "$bundled"
        return 0
    fi

    return 1
}

dart_version_tuple() {
    "$1" --version 2>&1 | sed -nE 's/.*Dart SDK version: ([0-9]+)\.([0-9]+)\.([0-9]+).*/\1 \2 \3/p' | head -n 1
}

dart_meets_minimum() {
    local dart_bin="$1"
    local version
    version="$(dart_version_tuple "$dart_bin")"
    if [ -z "$version" ]; then
        return 1
    fi

    local major minor patch
    read -r major minor patch <<< "$version"
    if [ "$major" -gt 3 ]; then
        return 0
    fi
    if [ "$major" -eq 3 ] && [ "$minor" -ge 1 ]; then
        return 0
    fi
    return 1
}

select_dart_bin() {
    local candidates=()
    local flutter_bin=""

    if [ -n "$DART_BIN" ]; then
        candidates+=("$DART_BIN")
    fi

    if flutter_bin="$(resolve_flutter_bin 2>/dev/null)"; then
        FLUTTER_BIN="$flutter_bin"
        local bundled_dart
        if bundled_dart="$(flutter_bundled_dart "$flutter_bin" 2>/dev/null)"; then
            candidates+=("$bundled_dart")
        fi
    fi

    if command_exists dart; then
        candidates+=("$(command -v dart)")
    fi

    local candidate
    for candidate in "${candidates[@]}"; do
        if [ -x "$candidate" ] && dart_meets_minimum "$candidate"; then
            DART_BIN="$candidate"
            export DART_BIN
            return 0
        fi
    done

    return 1
}

# Function to detect current platform
detect_platform() {
    local os=$(uname -s)
    local arch=$(uname -m)
    
    case "$os" in
        Linux*)
            case "$arch" in
                x86_64) echo "x86_64-unknown-linux-gnu" ;;
                aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
                *) print_error "Unsupported Linux architecture: $arch"; exit 1 ;;
            esac
            ;;
        Darwin*)
            case "$arch" in
                x86_64) echo "x86_64-apple-darwin" ;;
                arm64) echo "aarch64-apple-darwin" ;;
                *) print_error "Unsupported macOS architecture: $arch"; exit 1 ;;
            esac
            ;;
        CYGWIN*|MINGW*|MSYS*)
            case "$arch" in
                x86_64) echo "x86_64-pc-windows-msvc" ;;
                *) print_error "Unsupported Windows architecture: $arch"; exit 1 ;;
            esac
            ;;
        *)
            print_error "Unsupported operating system: $os"
            exit 1
            ;;
    esac
}

# Function to check Dart/Flutter installation
check_dart_flutter() {
    if ! select_dart_bin; then
        print_error "Dart SDK >= 3.1.0 not found."
        print_error "Set DART_BIN to a Dart 3.1+ executable or install/update Flutter/Dart."
        if command_exists dart; then
            print_error "Detected global Dart: $(dart --version 2>&1 | head -n 1)"
        fi
        exit 1
    fi

    local dart_version=$("$DART_BIN" --version 2>&1 | head -n 1)
    print_status "Using Dart: $dart_version ($DART_BIN)"

    if [ -n "$FLUTTER_BIN" ] && [ -x "$FLUTTER_BIN" ]; then
        PUB_RUNNER="$FLUTTER_BIN"
        local flutter_version=$("$FLUTTER_BIN" --version | head -n 1)
        print_status "Using Flutter: $flutter_version"
    else
        PUB_RUNNER="$DART_BIN"
        print_warning "Flutter not found. Flutter-specific features will be skipped."
    fi
}

# Function to check ffigen installation
check_ffigen() {
    if ! "$DART_BIN" pub global list | grep -q "ffigen"; then
        print_status "Installing ffigen..."
        "$DART_BIN" pub global activate ffigen
    else
        print_status "ffigen is already installed"
    fi
}

# Function to add Rust targets
add_rust_targets() {
    print_status "Adding Rust target architectures..."
    
    local targets_to_add=()
    
    if [ "$BUILD_DESKTOP" = true ]; then
        targets_to_add+=(
            "x86_64-unknown-linux-gnu"
            "aarch64-unknown-linux-gnu"
            "x86_64-pc-windows-msvc"
            "x86_64-apple-darwin"
            "aarch64-apple-darwin"
        )
    fi
    
    if [ "$BUILD_MOBILE" = true ]; then
        targets_to_add+=(
            "aarch64-linux-android"
            "armv7-linux-androideabi"
            "x86_64-linux-android"
            "i686-linux-android"
            "aarch64-apple-ios"
            "aarch64-apple-ios-sim"
            "x86_64-apple-ios"
        )
    fi
    
    if [ "$BUILD_CURRENT_ONLY" = true ]; then
        local current_target=$(detect_platform)
        targets_to_add=("$current_target")
    fi
    
    for target in "${targets_to_add[@]}"; do
        print_status "Adding target: $target"
        rustup target add "$target"
    done
}

# Function to build FFI library for a specific target
build_target() {
    local target=$1
    local platform=$(get_platform_name "$target")
    
    if [ -z "$platform" ]; then
        print_warning "Unknown platform mapping for target: $target"
        return 1
    fi
    
    print_status "Building for target: $target ($platform)"
    
    cd "$FFI_DIR"
    
    # Set target-specific build configuration
    local build_args="--release --target $target"
    
    # Configure features based on target platform
    case "$target" in
        *android*)
            # Android builds
            if ! command_exists cargo-ndk; then
                print_error "cargo-ndk not found. Please install: cargo install cargo-ndk"
                return 1
            fi
            
            # Use cargo-ndk for Android builds
            cargo ndk --target "$target" --platform 21 build --release --no-default-features --features "$(feature_list android,legacy-client)"
            ;;
        *apple-ios*)
            # iOS builds - disable OpenSSL, use native TLS
            cargo build $build_args --no-default-features --features "$(feature_list bundled-sqlite,rustls-tls,legacy-client)"
            ;;
        *apple-darwin)
            # Strip debug data at link time. Rust's Darwin objcopy pass can
            # misalign the Mach-O string table and make the dylib unloadable.
            cargo rustc $build_args --lib --no-default-features --features "$(feature_list bundled-sqlite,native-tls,animation,legacy-client)" -- \
                -C strip=none -C link-arg=-Wl,-S
            ;;
        *)
            # Linux and Windows builds
            cargo build $build_args --no-default-features --features "$(feature_list bundled-sqlite,native-tls,animation,legacy-client)"
            ;;
    esac
    
    if [ $? -eq 0 ]; then
        print_status "✅ Successfully built for $target"
    else
        print_error "❌ Failed to build for $target"
        return 1
    fi
}

# Function to build all selected targets
build_all_targets() {
    print_status "Building FFI library for selected architectures..."
    
    local failed_targets=()
    local successful_targets=()
    
    local targets_to_build=()
    
    if [ "$BUILD_DESKTOP" = true ]; then
        targets_to_build+=(
            "x86_64-unknown-linux-gnu"
            "aarch64-unknown-linux-gnu"
            "x86_64-pc-windows-msvc"
            "x86_64-apple-darwin"
            "aarch64-apple-darwin"
        )
    fi
    
    if [ "$BUILD_MOBILE" = true ]; then
        targets_to_build+=(
            "aarch64-linux-android"
            "armv7-linux-androideabi"
            "x86_64-linux-android"
            "i686-linux-android"
            "aarch64-apple-ios"
            "aarch64-apple-ios-sim"
            "x86_64-apple-ios"
        )
    fi
    
    if [ "$BUILD_CURRENT_ONLY" = true ]; then
        local current_target=$(detect_platform)
        targets_to_build=("$current_target")
    fi
    
    for target in "${targets_to_build[@]}"; do
        if build_target "$target"; then
            successful_targets+=("$target")
        else
            failed_targets+=("$target")
        fi
    done
    
    if [ ${#successful_targets[@]} -eq 0 ]; then
        print_error "No targets built successfully"
        return 1
    fi
    
    if [ ${#failed_targets[@]} -gt 0 ]; then
        print_warning "Some targets failed to build: ${failed_targets[*]}"
        print_status "Continuing with successful targets: ${successful_targets[*]}"
    else
        print_status "✅ All targets built successfully"
    fi
}

# Function to generate C header file
generate_c_header() {
    print_status "Generating C header file for Dart FFI..."
    
    cd "$FFI_DIR"
    
    # Find the first available library for header generation
    local lib_path=""
    local current_target=$(detect_platform)
    local platform=$(get_platform_name "$current_target")
    local extension=$(get_lib_extension "$platform")
    
    # Try current platform first
    local potential_path="$CARGO_TARGET_DIR/$current_target/release/libmp_sdk_ffi.$extension"
    if [ -f "$potential_path" ]; then
        lib_path="$potential_path"
    else
        # Try any available library
        for target in "x86_64-unknown-linux-gnu" "aarch64-unknown-linux-gnu" "x86_64-pc-windows-msvc" "x86_64-apple-darwin" "aarch64-apple-darwin" "aarch64-linux-android" "armv7-linux-androideabi" "x86_64-linux-android" "i686-linux-android" "aarch64-apple-ios" "aarch64-apple-ios-sim" "x86_64-apple-ios"; do
            local target_platform=$(get_platform_name "$target")
            local target_extension=$(get_lib_extension "$target_platform")
            potential_path="$CARGO_TARGET_DIR/$target/release/libmp_sdk_ffi.$target_extension"
            if [ -f "$potential_path" ]; then
                lib_path="$potential_path"
                break
            fi
        done
    fi
    
    if [ -z "$lib_path" ]; then
        print_error "No built library found for header generation"
        return 1
    fi
    
    print_status "Using library: $lib_path"
    
    # Generate C header using bundled generator
    local header_output_dir="$DART_DIR/lib/src"
    mkdir -p "$header_output_dir"
    
    local header_gen_bin="$WORKSPACE_DIR/generate_c_header"
    if [ ! -x "$header_gen_bin" ]; then
        print_error "generate_c_header binary not found or not executable: $header_gen_bin"
        return 1
    fi
    
    "$header_gen_bin" "$lib_path" "$header_output_dir"
    
    if [ $? -eq 0 ]; then
        print_status "✅ C header generated successfully"
        print_status "Header location: $header_output_dir"
    else
        print_error "❌ Failed to generate C header"
        return 1
    fi
}

# Function to create ffigen configuration
create_ffigen_config() {
    print_status "Creating ffigen configuration..."
    
    local ffigen_config="$DART_DIR/ffigen.yaml"
    if [ -f "$ffigen_config" ]; then
        print_status "Reusing existing ffigen configuration: $ffigen_config"
        return 0
    fi
    
    cat > "$ffigen_config" << 'EOF'
# Configuration for ffigen to generate Dart FFI bindings
name: MpSdkBindings
description: 'FFI bindings for Owl SDK'
output: 'lib/src/bindings.dart'

headers:
  entry-points:
    - 'lib/src/mp_sdk_ffi.h'
  include-directives:
    - 'lib/src/mp_sdk_ffi.h'

compiler-opts:
  - '-I.'
  - '-Ilib/src'

# Include specific functions we want to expose
functions:
  include:
    - 'mp_sdk_ffi_*'

# Configure struct handling
structs:
  include:
    - 'MpSdk*'
    - 'SdkConfig'
    - 'Message'

# Configure enum handling
enums:
  include:
    - 'SdkError'
    - 'ConnectionState'

# Configure typedef handling
typedefs:
  include:
    - 'MpSdk*'

# Configure macro handling
macros:
  include:
    - 'MP_SDK_*'

# Comments and documentation
comments:
  style: doxygen
  length: brief
EOF
    
    print_status "✅ ffigen configuration created: $ffigen_config"
}

# Function to create pubspec.yaml for Dart package
create_pubspec_yaml() {
    print_status "Creating pubspec.yaml for Dart package..."
    
    local pubspec_file="$DART_DIR/pubspec.yaml"
    if [ -f "$pubspec_file" ]; then
        print_status "Reusing existing pubspec.yaml: $pubspec_file"
        return 0
    fi
    
    cat > "$pubspec_file" << 'EOF'
name: mp_sdk
description: Owl SDK for Dart and Flutter applications
version: 0.1.0
homepage: https://github.co/mp/sdk
repository: https://github.co/mp/sdk
issue_tracker: https://github.co/mp/sdk/issues

environment:
  sdk: '>=3.0.0 <4.0.0'

dependencies:
  ffi: ^2.1.0
  path: ^1.8.3
  meta: ^1.9.1

dev_dependencies:
  ffigen: ^11.0.0
  test: ^1.24.0
  lints: ^3.0.0

# Flutter plugin configuration (optional)
flutter:
  plugin:
    platforms:
      android:
        package: co.mp.sdk
        pluginClass: MpSdkPlugin
        ffiPlugin: true
      ios:
        pluginClass: MpSdkPlugin
        ffiPlugin: true
      linux:
        pluginClass: MpSdkPlugin
        ffiPlugin: true
      macos:
        pluginClass: MpSdkPlugin
        ffiPlugin: true
      windows:
        pluginClass: MpSdkPlugin
        ffiPlugin: true

# FFI plugin configuration
ffigen:
  output: 'lib/src/bindings.dart'
  headers:
    entry-points:
      - 'lib/src/mp_sdk_ffi.h'
EOF
    
    print_status "✅ pubspec.yaml created: $pubspec_file"
}

# Function to generate Dart FFI bindings using ffigen
generate_dart_bindings() {
    print_status "Generating Dart FFI bindings using ffigen..."
    
    cd "$DART_DIR"
    
    # Install dependencies
    print_status "Installing Dart dependencies..."
    if [ -n "$PUB_RUNNER" ] && [ "$(basename "$PUB_RUNNER")" = "flutter" ]; then
        "$PUB_RUNNER" pub get
    else
        "$DART_BIN" pub get
    fi
    
    # Run ffigen to generate bindings
    print_status "Running ffigen to generate Dart bindings..."
    if [ -n "$PUB_RUNNER" ] && [ "$(basename "$PUB_RUNNER")" = "flutter" ]; then
        "$PUB_RUNNER" pub run ffigen --config ffigen.yaml
    else
        "$DART_BIN" run ffigen --config ffigen.yaml
    fi
    
    if [ $? -eq 0 ]; then
        print_status "✅ Dart FFI bindings generated successfully"
    else
        print_error "❌ Failed to generate Dart FFI bindings"
        return 1
    fi
}

# Function to create Dart API wrapper classes
create_dart_api_wrappers() {
    print_status "Creating Dart API wrapper classes..."
    
    # Create lib directory structure
    mkdir -p "$DART_DIR/lib/src"
    if [ -f "$DART_DIR/lib/mp_sdk.dart" ] && \
       [ -f "$DART_DIR/lib/src/sdk_client.dart" ] && \
       [ -f "$DART_DIR/lib/src/auth_manager.dart" ] && \
       [ -f "$DART_DIR/lib/src/file_manager.dart" ] && \
       [ -f "$DART_DIR/lib/src/messaging_client.dart" ] && \
       [ -f "$DART_DIR/lib/src/types.dart" ] && \
       [ -f "$DART_DIR/lib/src/exceptions.dart" ]; then
        print_status "Reusing existing Dart API wrapper classes"
        return 0
    fi
    
    # Create main library file
    cat > "$DART_DIR/lib/mp_sdk.dart" << 'EOF'
/// Owl SDK for Dart and Flutter
/// 
/// This library provides access to Owl SDK functionality including
/// authentication, file management, and messaging capabilities.
library mp_sdk;

export 'src/sdk_client.dart';
export 'src/auth_manager.dart';
export 'src/file_manager.dart';
export 'src/messaging_client.dart';
export 'src/types.dart';
export 'src/exceptions.dart';
EOF
    
    # Create types file
    cat > "$DART_DIR/lib/src/types.dart" << 'EOF'
/// Common types and data structures for Owl SDK
library mp_sdk.types;

/// SDK configuration
class SdkConfig {
  final String apiEndpoint;
  final String? storagePath;
  final int cacheSizeLimit;
  final int chunkSize;
  final bool enableAutoRetry;
  
  const SdkConfig({
    required this.apiEndpoint,
    this.storagePath,
    this.cacheSizeLimit = 100 * 1024 * 1024, // 100MB
    this.chunkSize = 1024 * 1024, // 1MB
    this.enableAutoRetry = true,
  });
}

/// Message data structure
class Message {
  final String id;
  final String content;
  final String sender;
  final String recipient;
  final DateTime timestamp;
  
  const Message({
    required this.id,
    required this.content,
    required this.sender,
    required this.recipient,
    required this.timestamp,
  });
  
  factory Message.fromMap(Map<String, dynamic> map) {
    return Message(
      id: map['id'] as String,
      content: map['content'] as String,
      sender: map['sender'] as String,
      recipient: map['recipient'] as String,
      timestamp: DateTime.fromMillisecondsSinceEpoch(map['timestamp'] as int),
    );
  }
}

/// Connection state enumeration
enum ConnectionState {
  connected,
  disconnected,
  connecting,
  reconnecting,
}

/// Progress callback function type
typedef ProgressCallback = void Function(int current, int total);

/// Message callback function type
typedef MessageCallback = void Function(Message message);

/// Connection state callback function type
typedef ConnectionStateCallback = void Function(ConnectionState state);
EOF
    
    # Create exceptions file
    cat > "$DART_DIR/lib/src/exceptions.dart" << 'EOF'
/// Exception classes for Owl SDK
library mp_sdk.exceptions;

/// Base exception class for SDK errors
abstract class SdkException implements Exception {
  final String message;
  final String? details;
  
  const SdkException(this.message, [this.details]);
  
  @override
  String toString() {
    if (details != null) {
      return 'SdkException: $message\nDetails: $details';
    }
    return 'SdkException: $message';
  }
}

/// Network-related errors
class NetworkException extends SdkException {
  const NetworkException(String message, [String? details]) 
      : super(message, details);
}

/// Authentication-related errors
class AuthenticationException extends SdkException {
  const AuthenticationException(String message, [String? details]) 
      : super(message, details);
}

/// File operation errors
class FileOperationException extends SdkException {
  const FileOperationException(String message, [String? details]) 
      : super(message, details);
}

/// Invalid input errors
class InvalidInputException extends SdkException {
  const InvalidInputException(String message, [String? details]) 
      : super(message, details);
}

/// Operation cancelled errors
class OperationCancelledException extends SdkException {
  const OperationCancelledException(String message, [String? details]) 
      : super(message, details);
}

/// Storage-related errors
class StorageException extends SdkException {
  const StorageException(String message, [String? details]) 
      : super(message, details);
}

/// Unknown errors
class UnknownException extends SdkException {
  const UnknownException(String message, [String? details]) 
      : super(message, details);
}
EOF
    
    # Create placeholder API wrapper files
    cat > "$DART_DIR/lib/src/sdk_client.dart" << 'EOF'
/// Main SDK client implementation
library mp_sdk.sdk_client;

import 'dart:ffi';
import 'dart:io';
import 'package:ffi/ffi.dart';
import 'package:path/path.dart' as path;

import 'bindings.dart';
import 'types.dart';
import 'exceptions.dart';
import 'auth_manager.dart';
import 'file_manager.dart';
import 'messaging_client.dart';

/// Main SDK client class
class SdkClient {
  static DynamicLibrary? _library;
  static MpSdkBindings? _bindings;
  
  late final AuthManager _authManager;
  late final FileManager _fileManager;
  late final MessagingClient _messagingClient;
  
  bool _initialized = false;
  
  /// Create a new SDK client with the given configuration
  SdkClient(SdkConfig config) {
    _loadLibrary();
    // TODO: Initialize with config
  }
  
  /// Initialize the SDK
  Future<void> initialize() async {
    if (_initialized) return;
    
    // TODO: Initialize SDK components
    _initialized = true;
  }
  
  /// Get the authentication manager
  AuthManager get authManager => _authManager;
  
  /// Get the file manager
  FileManager get fileManager => _fileManager;
  
  /// Get the messaging client
  MessagingClient get messagingClient => _messagingClient;
  
  /// Check if the SDK is ready
  bool get isReady => _initialized;
  
  /// Shutdown the SDK
  void shutdown() {
    if (!_initialized) return;
    
    // TODO: Cleanup resources
    _initialized = false;
  }
  
  /// Load the native library
  static void _loadLibrary() {
    if (_library != null) return;
    
    final libraryPath = _getLibraryPath();
    _library = DynamicLibrary.open(libraryPath);
    _bindings = MpSdkBindings(_library!);
  }
  
  /// Get the platform-specific library path
  static String _getLibraryPath() {
    if (Platform.isAndroid) {
      return 'libmp_sdk_ffi.so';
    } else if (Platform.isIOS) {
      return 'MpSdk.framework/MpSdk';
    } else if (Platform.isLinux) {
      return path.join(
        path.dirname(Platform.resolvedExecutable),
        'lib',
        'libmp_sdk_ffi.so',
      );
    } else if (Platform.isMacOS) {
      return path.join(
        path.dirname(Platform.resolvedExecutable),
        'lib',
        'libmp_sdk_ffi.dylib',
      );
    } else if (Platform.isWindows) {
      return path.join(
        path.dirname(Platform.resolvedExecutable),
        'mp_sdk_ffi.dll',
      );
    } else {
      throw UnsupportedError('Unsupported platform: ${Platform.operatingSystem}');
    }
  }
}
EOF
    
    # Create placeholder wrapper files for other components
    for component in "auth_manager" "file_manager" "messaging_client"; do
        local class_name=$(echo "$component" | sed 's/_/ /g' | sed 's/\b\w/\U&/g' | sed 's/ //g')
        
        cat > "$DART_DIR/lib/src/$component.dart" << EOF
/// $class_name implementation
library mp_sdk.$component;

import 'dart:ffi';
import 'bindings.dart';
import 'types.dart';
import 'exceptions.dart';

/// $class_name class
class $class_name {
  final MpSdkBindings _bindings;
  
  $class_name(this._bindings);
  
  // TODO: Implement $class_name methods
}
EOF
    done
    
    print_status "✅ Dart API wrapper classes created"
}

# Function to copy native libraries to Dart package
copy_native_libraries() {
    print_status "Copying native libraries to Dart package..."
    
    local lib_dir="$DART_DIR/lib/native"
    mkdir -p "$lib_dir"
    
    # Copy libraries for each built target
    local all_targets="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios"
    
    for target in $all_targets; do
        local platform=$(get_platform_name "$target")
        local extension=$(get_lib_extension "$platform")
        local src_lib="$CARGO_TARGET_DIR/$target/release/libmp_sdk_ffi.$extension"
        
        if [ -f "$src_lib" ]; then
            local dst_dir="$lib_dir/$platform"
            mkdir -p "$dst_dir"
            cp "$src_lib" "$dst_dir/"
            print_status "✅ Copied $platform library"
        fi
    done
    
    print_status "✅ Native libraries copied to: $lib_dir"
}

# Function to create Flutter plugin structure
create_flutter_plugin() {
    if [ "$CREATE_FLUTTER_PLUGIN" != true ]; then
        return 0
    fi
    
    print_status "Creating Flutter plugin structure..."
    if [ -f "$FLUTTER_DIR/pubspec.yaml" ] && [ -f "$FLUTTER_DIR/lib/mp_sdk_flutter.dart" ]; then
        print_status "Reusing existing Flutter plugin structure: $FLUTTER_DIR"
        return 0
    fi
    
    mkdir -p "$FLUTTER_DIR"
    cd "$FLUTTER_DIR"
    
    # Create Flutter plugin pubspec.yaml
    cat > "$FLUTTER_DIR/pubspec.yaml" << 'EOF'
name: mp_sdk_flutter
description: Owl SDK Flutter plugin
version: 0.1.0
homepage: https://github.co/mp/sdk

environment:
  sdk: '>=3.0.0 <4.0.0'
  flutter: '>=3.0.0'

dependencies:
  flutter:
    sdk: flutter
  mp_sdk:
    path: ../../bindings-dart
  ffi: ^2.1.0

dev_dependencies:
  flutter_test:
    sdk: flutter
  flutter_lints: ^3.0.0

flutter:
  plugin:
    platforms:
      android:
        package: co.mp.sdk.flutter
        pluginClass: MpSdkFlutterPlugin
        ffiPlugin: true
      ios:
        pluginClass: MpSdkFlutterPlugin
        ffiPlugin: true
      linux:
        pluginClass: MpSdkFlutterPlugin
        ffiPlugin: true
      macos:
        pluginClass: MpSdkFlutterPlugin
        ffiPlugin: true
      windows:
        pluginClass: MpSdkFlutterPlugin
        ffiPlugin: true
EOF
    
    # Create basic Flutter plugin structure
    mkdir -p "$FLUTTER_DIR/lib"
    mkdir -p "$FLUTTER_DIR/example"
    
    cat > "$FLUTTER_DIR/lib/mp_sdk_flutter.dart" << 'EOF'
/// Flutter plugin for Owl SDK
library mp_sdk_flutter;

// Re-export the core SDK
export 'package:mp_sdk/mp_sdk.dart';

/// Flutter-specific extensions and utilities
class MpSdkFlutter {
  static const String version = '0.1.0';
  
  /// Initialize the Flutter plugin
  static Future<void> initialize() async {
    // TODO: Flutter-specific initialization
  }
}
EOF
    
    print_status "✅ Flutter plugin structure created"
}

# Function to run tests
run_tests() {
    if [ "$RUN_TESTS" != true ]; then
        return 0
    fi
    
    print_status "Running Dart tests..."
    
    cd "$DART_DIR"
    
    # Create a basic test file if it doesn't exist
    mkdir -p test
    if [ ! -f "test/sdk_test.dart" ]; then
        cat > "test/sdk_test.dart" << 'EOF'
import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('Owl SDK Tests', () {
    test('SDK configuration creation', () {
      final config = SdkConfig(
        apiEndpoint: 'https://api.example.com',
        storagePath: '/tmp/test',
      );
      
      expect(config.apiEndpoint, equals('https://api.example.com'));
      expect(config.storagePath, equals('/tmp/test'));
    });
    
    // TODO: Add more tests
  });
}
EOF
    fi
    
    # Run tests
    "$DART_BIN" test
    
    if [ $? -eq 0 ]; then
        print_status "✅ All tests passed"
    else
        print_warning "⚠️  Some tests failed"
    fi
}

# Function to verify build outputs
verify_build_outputs() {
    print_status "Verifying build outputs..."
    
    local errors=0
    
    # Check FFI libraries
    local lib_count=0
    local all_targets="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios"
    
    for target in $all_targets; do
        local platform=$(get_platform_name "$target")
        local extension=$(get_lib_extension "$platform")
        local lib_path="$CARGO_TARGET_DIR/$target/release/libmp_sdk_ffi.$extension"
        
        if [ -f "$lib_path" ]; then
            local size=$(stat -f%z "$lib_path" 2>/dev/null || stat -c%s "$lib_path" 2>/dev/null)
            print_status "✅ $target library: $(basename "$lib_path") (${size} bytes)"
            ((lib_count++))
        fi
    done
    
    if [ $lib_count -eq 0 ]; then
        print_error "❌ No FFI libraries found"
        ((errors++))
    fi
    
    # Check C header
    local header_path="$DART_DIR/lib/src/mp_sdk_ffi.h"
    if [ -f "$header_path" ]; then
        print_status "✅ C header file exists"
    else
        print_error "❌ C header file not found: $header_path"
        ((errors++))
    fi
    
    # Check Dart bindings
    local bindings_path="$DART_DIR/lib/src/bindings.dart"
    if [ -f "$bindings_path" ]; then
        print_status "✅ Dart FFI bindings generated"
    else
        print_error "❌ Dart FFI bindings not found: $bindings_path"
        ((errors++))
    fi
    
    # Check pubspec.yaml
    local pubspec_path="$DART_DIR/pubspec.yaml"
    if [ -f "$pubspec_path" ]; then
        print_status "✅ pubspec.yaml exists"
    else
        print_error "❌ pubspec.yaml not found: $pubspec_path"
        ((errors++))
    fi
    
    # Check API wrapper files
    local wrapper_files=("sdk_client.dart" "auth_manager.dart" "file_manager.dart" "messaging_client.dart" "types.dart" "exceptions.dart")
    for wrapper in "${wrapper_files[@]}"; do
        local wrapper_path="$DART_DIR/lib/src/$wrapper"
        if [ -f "$wrapper_path" ]; then
            print_status "✅ API wrapper: $wrapper"
        else
            print_warning "⚠️  API wrapper missing: $wrapper"
        fi
    done
    
    # Check Flutter plugin if created
    if [ "$CREATE_FLUTTER_PLUGIN" = true ]; then
        local flutter_pubspec="$FLUTTER_DIR/pubspec.yaml"
        if [ -f "$flutter_pubspec" ]; then
            print_status "✅ Flutter plugin created"
        else
            print_warning "⚠️  Flutter plugin not found"
        fi
    fi
    
    if [ $errors -eq 0 ]; then
        print_status "✅ All build outputs verified successfully"
        return 0
    else
        print_error "❌ Build verification failed with $errors errors"
        return 1
    fi
}

# Function to print build summary
print_build_summary() {
    echo
    echo -e "${BLUE}📋 Dart FFI Build Summary${NC}"
    echo -e "${BLUE}=========================${NC}"
    echo -e "FFI Library: ${GREEN}libmp_sdk_ffi${NC}"
    echo -e "Package Name: ${GREEN}mp_sdk${NC}"

    if [ -n "$DART_BIN" ] && [ -x "$DART_BIN" ]; then
        echo -e "Dart SDK: ${GREEN}$("$DART_BIN" --version 2>&1 | head -n 1) ($DART_BIN)${NC}"
    fi

    if [ -n "$FLUTTER_BIN" ] && [ -x "$FLUTTER_BIN" ]; then
        echo -e "Flutter SDK: ${GREEN}$("$FLUTTER_BIN" --version | head -n 1) ($FLUTTER_BIN)${NC}"
    fi
    
    echo -e "Built Targets:"
    local all_targets="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios"
    
    for target in $all_targets; do
        local platform=$(get_platform_name "$target")
        local extension=$(get_lib_extension "$platform")
        local lib_path="$CARGO_TARGET_DIR/$target/release/libmp_sdk_ffi.$extension"
        
        if [ -f "$lib_path" ]; then
            echo -e "  • ${GREEN}$platform${NC} ($target)"
        fi
    done
    
    echo -e "Output Files:"
    echo -e "  • Dart Package: ${GREEN}$DART_DIR${NC}"
    echo -e "  • FFI Bindings: ${GREEN}$DART_DIR/lib/src/bindings.dart${NC}"
    echo -e "  • C Header: ${GREEN}$DART_DIR/lib/src/mp_sdk_ffi.h${NC}"
    echo -e "  • Native Libraries: ${GREEN}$DART_DIR/lib/native${NC}"
    
    if [ "$CREATE_FLUTTER_PLUGIN" = true ]; then
        echo -e "  • Flutter Plugin: ${GREEN}$FLUTTER_DIR${NC}"
    fi
    
    echo
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [OPTIONS]"
    echo
    echo "Options:"
    echo "  -h, --help           Show this help message"
    echo "  --clean              Clean build artifacts before building"
    echo "  --verify-only        Only verify existing build outputs"
    echo "  --desktop            Build for desktop platforms (Linux, macOS, Windows)"
    echo "  --mobile             Build for mobile platforms (Android, iOS)"
    echo "  --current-only       Build only for current platform"
    echo "  --platform-host      Build and stage the shared C ABI for MpSdk"
    echo "  --target TRIPLE      Select a platform-host target (repeatable)"
    echo "  --flutter-plugin     Create Flutter plugin structure"
    echo "  --no-bindings        Skip Dart bindings generation"
    echo "  --generate-header    Regenerate lib/src/mp_sdk_ffi.h"
    echo "  --run-ffigen         Regenerate lib/src/bindings.dart with ffigen"
    echo "  --no-copy            Skip copying native libraries"
    echo "  --run-tests          Run Dart tests after build"
    echo "  --ffmpeg-linked      Enable linked FFmpeg C API feature"
    echo "  --require-libvpx     Require libvpx-enabled FFmpeg bundle before building"
    echo
    echo "Environment Variables:"
    echo "  MP_FFMPEG_ROOT   FFmpeg bundle root (default: $FFMPEG_ROOT)"
    echo "  DART_BIN             Path to a Dart >= 3.1 executable"
    echo "  FLUTTER_BIN          Path to Flutter; bundled Dart is preferred when compatible"
    echo "  CARGO_BUILD_JOBS     Number of parallel build jobs"
    echo
}

# Parse command line arguments
CLEAN_BUILD=false
VERIFY_ONLY=false
BUILD_DESKTOP=false
BUILD_MOBILE=false
BUILD_CURRENT_ONLY=true
CREATE_FLUTTER_PLUGIN=false
NO_BINDINGS=false
GENERATE_HEADER=false
RUN_FFIGEN=false
NO_COPY=false
RUN_TESTS=false
FFMPEG_LINKED=false
REQUIRE_LIBVPX=false
PLATFORM_HOST=false
PLATFORM_TARGETS=()

while [[ $# -gt 0 ]]; do
    case $1 in
        -h|--help)
            show_usage
            exit 0
            ;;
        --clean)
            CLEAN_BUILD=true
            shift
            ;;
        --verify-only)
            VERIFY_ONLY=true
            shift
            ;;
        --desktop)
            BUILD_DESKTOP=true
            BUILD_CURRENT_ONLY=false
            shift
            ;;
        --mobile)
            BUILD_MOBILE=true
            BUILD_CURRENT_ONLY=false
            shift
            ;;
        --current-only)
            BUILD_CURRENT_ONLY=true
            BUILD_DESKTOP=false
            BUILD_MOBILE=false
            shift
            ;;
        --platform-host)
            PLATFORM_HOST=true
            shift
            ;;
        --target)
            if [[ $# -lt 2 || "$2" == --* ]]; then
                print_error "--target requires a target triple"
                exit 1
            fi
            PLATFORM_TARGETS+=("$2")
            shift 2
            ;;
        --flutter-plugin)
            CREATE_FLUTTER_PLUGIN=true
            shift
            ;;
        --no-bindings)
            NO_BINDINGS=true
            shift
            ;;
        --generate-header)
            GENERATE_HEADER=true
            shift
            ;;
        --run-ffigen)
            RUN_FFIGEN=true
            shift
            ;;
        --no-copy)
            NO_COPY=true
            shift
            ;;
        --run-tests)
            RUN_TESTS=true
            shift
            ;;
        --ffmpeg-linked)
            FFMPEG_LINKED=true
            shift
            ;;
        --require-libvpx)
            FFMPEG_LINKED=true
            REQUIRE_LIBVPX=true
            shift
            ;;
        *)
            print_error "Unknown option: $1"
            show_usage
            exit 1
            ;;
    esac
done

# Main execution
main() {
    # Change to workspace directory
    cd "$WORKSPACE_DIR"

    if [ "$PLATFORM_HOST" = true ]; then
        source "$SCRIPT_DIR/dart-platform-build.sh"
        build_platform_host
        return
    fi
    if [ ${#PLATFORM_TARGETS[@]} -ne 0 ]; then
        print_error "--target requires --platform-host"
        return 1
    fi
    
    if [ "$VERIFY_ONLY" = true ]; then
        verify_build_outputs
        exit $?
    fi
    
    # Clean build if requested
    if [ "$CLEAN_BUILD" = true ]; then
        print_status "Cleaning previous build artifacts..."
        cd "$FFI_DIR"
        cargo clean
        rm -f "$DART_DIR/lib/src/bindings.dart"
        rm -f "$DART_DIR/lib/src/mp_sdk_ffi.h"
        rm -rf "$DART_DIR/lib/native"
    fi
    
    # Pre-build checks
    check_dart_flutter
    check_ffmpeg_bundle || exit 1
    check_ffigen
    add_rust_targets
    
    # Build process
    build_all_targets || exit 1
    if [ "$GENERATE_HEADER" = true ]; then
        generate_c_header || exit 1
    else
        print_status "Keeping hand-maintained C header: $DART_DIR/lib/src/mp_sdk_ffi.h"
    fi
    
    if [ "$NO_BINDINGS" != true ]; then
        create_ffigen_config || exit 1
        create_pubspec_yaml || exit 1
        if [ "$RUN_FFIGEN" = true ]; then
            generate_dart_bindings || exit 1
        else
            print_status "Keeping hand-maintained Dart FFI facade: $DART_DIR/lib/src/bindings.dart"
        fi
        create_dart_api_wrappers || exit 1
    fi
    
    if [ "$NO_COPY" != true ]; then
        copy_native_libraries || exit 1
    fi
    
    create_flutter_plugin || exit 1
    run_tests || exit 1
    
    # Post-build verification
    verify_build_outputs || exit 1
    
    # Show summary
    print_build_summary
    
    print_status "🎉 Dart FFI build completed successfully!"
}

# Run main function
main "$@"
