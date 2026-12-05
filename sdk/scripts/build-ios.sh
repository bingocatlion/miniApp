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
FFI_DIR="$WORKSPACE_DIR/bindings-ffi"
IOS_DIR="$WORKSPACE_DIR/platforms/ios"
CARGO_TARGET_DIR_EFFECTIVE="${CARGO_TARGET_DIR:-$WORKSPACE_DIR/target}"
FILTERED_UDL=""
FFMPEG_ROOT="${MP_FFMPEG_ROOT:-$(cd "$WORKSPACE_DIR/.." && pwd)/ffmpeg_lib}"
RLOTTIE_SOURCE_DIR="${RLOTTIE_SOURCE_DIR:-$(cd "$WORKSPACE_DIR/.." && pwd)/third_party/rlottie}"
ANIMATION_RLOTTIE=false  # animation-rlottie feature removed in migration (Q15); flag kept for CLI compatibility

# iOS target architectures (using arrays instead of associative arrays for compatibility)
IOS_TARGETS=(
    "aarch64-apple-ios"           # iOS device (ARM64)
    "aarch64-apple-ios-sim"       # iOS simulator (M1 Macs)
    "x86_64-apple-ios"            # iOS simulator (Intel Macs)
)

if [ -n "${IOS_TARGETS_OVERRIDE:-}" ]; then
    IFS=',' read -r -a IOS_TARGETS <<< "$IOS_TARGETS_OVERRIDE"
fi

# Optional targets for extended Apple platform support
EXTENDED_TARGETS=(
    "aarch64-apple-watchos"
    "aarch64-apple-watchos-sim"
    "x86_64-apple-watchos-sim"
    "aarch64-apple-tvos"
    "aarch64-apple-tvos-sim"
    "x86_64-apple-tvos"
)

# Minimum iOS deployment target
MIN_IOS_VERSION="12.0"
MIN_WATCHOS_VERSION="5.0"
MIN_TVOS_VERSION="12.0"

echo -e "${BLUE}🍎 Building iOS bindings for Owl SDK${NC}"
echo -e "${BLUE}======================================${NC}"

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

build_features() {
    local features="bundled-sqlite,rustls-tls,host,im-group"
    if [ "${MP_SDK_LEGACY_CLIENT:-false}" = true ]; then
        features="$features,legacy-client"
    fi
    if [ "${MP_P2P_IROH:-true}" = true ]; then
        features="$features,p2p-iroh"
    fi
    if [ "$ANIMATION_RLOTTIE" = true ]; then
        print_warning "animation-rlottie was removed in migration (Q15); ignoring" >&2
    fi
    if [ "$FFMPEG_LINKED" = true ]; then
        features="$features,ffmpeg-linked"
    fi
    echo "$features"
}

bindgen_host_features() {
    echo "bundled-sqlite,rustls-tls"
}

check_ffmpeg_bundle() {
    if [ "$FFMPEG_LINKED" != true ]; then
        return 0
    fi

    export MP_FFMPEG_ROOT="$FFMPEG_ROOT"
    print_status "Using linked FFmpeg bundle: $MP_FFMPEG_ROOT"

    local missing=0
    for dir in "$FFMPEG_ROOT/ios/arm64/lib" "$FFMPEG_ROOT/ios/arm64-simulator/lib"; do
        if [ ! -f "$dir/libavcodec.a" ] && [ ! -f "$dir/libavcodec.dylib" ] && [ ! -f "$dir/libavcodec.so" ]; then
            print_error "Missing iOS FFmpeg avcodec library under: $dir"
            missing=1
        fi
    done

    if [ "$missing" -ne 0 ]; then
        return 1
    fi

    if [ "$REQUIRE_LIBVPX" = true ]; then
        FFMPEG_BUNDLE_TARGETS="${FFMPEG_BUNDLE_TARGETS:-ios-arm64,ios-arm64-simulator,ios-x86_64-simulator}" \
            "$SCRIPT_DIR/check-ffmpeg-libvpx-vp9-bundle.sh"
    fi
}

check_rlottie_bundle() {
    if [ "$ANIMATION_RLOTTIE" != true ]; then
        return 0
    fi

    export RLOTTIE_SOURCE_DIR="$RLOTTIE_SOURCE_DIR"
    print_status "Using rlottie source bundle: $RLOTTIE_SOURCE_DIR"
    if [ ! -f "$RLOTTIE_SOURCE_DIR/CMakeLists.txt" ] || [ ! -f "$RLOTTIE_SOURCE_DIR/inc/rlottie.h" ]; then
        print_error "Missing rlottie source bundle. Expected CMakeLists.txt and inc/rlottie.h under: $RLOTTIE_SOURCE_DIR"
        print_error "Clone Samsung rlottie once, then rerun: git clone https://github.com/Samsung/rlottie.git $RLOTTIE_SOURCE_DIR"
        return 1
    fi
}

# Function to check if a command exists
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

cargo_target_artifact() {
    local target=$1
    local profile=$2
    local filename=$3
    echo "$CARGO_TARGET_DIR_EFFECTIVE/$target/$profile/$filename"
}

# Function to check Xcode installation
check_xcode() {
    if ! command_exists xcodebuild; then
        print_error "Xcode command line tools not found. Please install Xcode."
        exit 1
    fi
    
    local xcode_version=$(xcodebuild -version | head -n 1 | awk '{print $2}')
    print_status "Using Xcode version: $xcode_version"
}

# Function to add iOS targets
add_ios_targets() {
    print_status "Adding iOS target architectures..."
    
    for target in "${IOS_TARGETS[@]}"; do
        print_status "Adding target: $target"
        rustup target add "$target"
    done
    
    # Add extended targets if requested
    if [ "$INCLUDE_EXTENDED" = true ]; then
        print_status "Adding extended Apple platform targets..."
        for target in "${EXTENDED_TARGETS[@]}"; do
            print_status "Adding extended target: $target"
            rustup target add "$target"
        done
    fi
}

# Function to set deployment target environment variables
set_deployment_targets() {
    export IPHONEOS_DEPLOYMENT_TARGET="$MIN_IOS_VERSION"
    
    print_status "Set iOS deployment target: $MIN_IOS_VERSION"
    if [ "$INCLUDE_EXTENDED" = true ]; then
        export WATCHOS_DEPLOYMENT_TARGET="$MIN_WATCHOS_VERSION"
        export TVOS_DEPLOYMENT_TARGET="$MIN_TVOS_VERSION"
        print_status "Set watchOS deployment target: $MIN_WATCHOS_VERSION"
        print_status "Set tvOS deployment target: $MIN_TVOS_VERSION"
    fi
}

# Function to build FFI library for a specific target
build_target() {
    local target=$1
    
    print_status "Building for target: $target"
    
    cd "$FFI_DIR"
    
    # Set target-specific environment variables
    case "$target" in
        *apple-ios*)
            # For iOS builds, set deployment target
            print_status "Configuring for iOS target: $target"
            
            case "$target" in
                "aarch64-apple-ios")
                    export IPHONEOS_DEPLOYMENT_TARGET="$MIN_IOS_VERSION"
                    ;;
                "aarch64-apple-ios-sim"|"x86_64-apple-ios")
                    export IPHONEOS_DEPLOYMENT_TARGET="$MIN_IOS_VERSION"
                    ;;
            esac
            ;;
        *watchos*)
            # Apply watchOS simulator CoreFoundation workaround
            if [[ "$target" == *"-sim" ]]; then
                print_status "Applying watchOS simulator CoreFoundation workaround"
                export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-framework -C link-arg=CoreFoundation"
            fi
            ;;
    esac
    
    # Build with cargo, using rustls-tls for iOS to avoid native OpenSSL issues.
    if [[ "$target" == *"apple-ios"* ]]; then
        local features
        features="$(build_features)"
        if [ "$SKIP_BINDINGS" = true ]; then
            cargo build --release --target "$target" --no-default-features --features "$features" || return 1
        else
            local out_dir udl
            if ! out_dir=$(
                set -o pipefail
                cargo build --release --target "$target" --no-default-features --features "$features" \
                    --message-format=json-render-diagnostics |
                    jq -er --arg package "$FFI_PACKAGE_ID" \
                        'select(.reason == "build-script-executed" and .package_id == $package) | .out_dir'
            ); then
                print_error "Failed to build for $target or locate its filtered UniFFI definition"
                exit 1
            fi
            udl="$out_dir/api.udl"
            if [ ! -s "$udl" ]; then
                print_error "No filtered UniFFI definition for $target at $udl"
                exit 1
            fi
            if [ -z "$FILTERED_UDL" ]; then
                FILTERED_UDL="$udl"
            elif ! cmp -s "$FILTERED_UDL" "$udl"; then
                print_error "UniFFI definitions differ across iOS targets: $udl"
                exit 1
            fi
        fi
    else
        cargo build --release --target "$target" || return 1
    fi
    print_status "✅ Successfully built for $target"
}

# Function to build all iOS targets
build_all_targets() {
    print_status "Building FFI library for all iOS architectures..."
    
    local failed_targets=()
    local successful_targets=()
    
    # Build core iOS targets
    for target in "${IOS_TARGETS[@]}"; do
        if build_target "$target"; then
            successful_targets+=("$target")
        else
            failed_targets+=("$target")
        fi
    done
    
    # Build extended targets if requested
    if [ "$INCLUDE_EXTENDED" = true ]; then
        for target in "${EXTENDED_TARGETS[@]}"; do
            if build_target "$target"; then
                successful_targets+=("$target")
            else
                failed_targets+=("$target")
            fi
        done
    fi
    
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

# Function to generate Swift bindings
generate_swift_bindings() {
    print_status "Generating Swift bindings..."
    
    cd "$FFI_DIR"
    
    # Create output directory for Swift bindings
    local swift_output_dir="$IOS_DIR/Sources/MpSdk"
    mkdir -p "$swift_output_dir"
    
    if [ ! -s "$FILTERED_UDL" ]; then
        print_error "No filtered UniFFI definition from a successful iOS build"
        return 1
    fi
    if cargo run --no-default-features --features "$(bindgen_host_features)" --bin uniffi-bindgen -- generate \
        "$FILTERED_UDL" \
        --language swift \
        --out-dir "$swift_output_dir"; then
        print_status "✅ Swift bindings generated successfully"
        print_status "Output directory: $swift_output_dir"
    else
        print_error "❌ Failed to generate Swift bindings"
        return 1
    fi
}

# Function to create universal libraries for simulator
create_universal_libraries() {
    print_status "Creating universal libraries for simulator..."
    
    cd "$FFI_DIR"
    
    # Create universal library for iOS simulator
    local sim_targets=()
    local sim_libs=()
    
    for target in "${IOS_TARGETS[@]}"; do
        if [[ "$target" == *"-sim" ]] || [[ "$target" == "x86_64-apple-ios" ]]; then
            local lib_path
            lib_path="$(cargo_target_artifact "$target" release "libmp_sdk_ffi.a")"
            if [ -f "$lib_path" ]; then
                sim_targets+=("$target")
                sim_libs+=("$lib_path")
            fi
        fi
    done
    
    if [ ${#sim_libs[@]} -gt 1 ]; then
        print_status "Creating universal simulator library from: ${sim_targets[*]}"
        lipo -create "${sim_libs[@]}" -output "libmp_sdk_ffi_sim.a"
        print_status "✅ Universal simulator library created"
    elif [ ${#sim_libs[@]} -eq 1 ]; then
        print_status "Single simulator architecture, copying library"
        cp "${sim_libs[0]}" "libmp_sdk_ffi_sim.a"
    else
        print_error "No simulator libraries found"
        return 1
    fi
}

# Function to create XCFramework
create_xcframework() {
    print_status "Creating XCFramework..."
    
    cd "$FFI_DIR"
    
    local xcframework_path="$IOS_DIR/MpSdk.xcframework"
    local headers_source_dir="$IOS_DIR/Sources/MpSdk"
    
    # Remove existing XCFramework
    rm -rf "$xcframework_path"
    
    # Verify required files exist
    local device_lib
    device_lib="$(cargo_target_artifact "aarch64-apple-ios" release "libmp_sdk_ffi.a")"
    local sim_lib="libmp_sdk_ffi_sim.a"
    
    if [ ! -f "$device_lib" ]; then
        print_error "Device library not found: $device_lib"
        return 1
    fi
    
    if [ ! -f "$sim_lib" ]; then
        print_error "Simulator library not found: $sim_lib"
        return 1
    fi
    
    if [ ! -f "$headers_source_dir/MpSdkFFI.h" ]; then
        print_error "Header file not found: $headers_source_dir/MpSdkFFI.h"
        return 1
    fi

    local headers_staging
    headers_staging="$(mktemp -d)"
    local libs_staging
    libs_staging="$(mktemp -d)"
    cp "$headers_source_dir/MpSdkFFI.h" "$headers_staging/"
    if [ -f "$headers_source_dir/MpSdkFFI.modulemap" ]; then
        cp "$headers_source_dir/MpSdkFFI.modulemap" "$headers_staging/module.modulemap"
    fi

    # CocoaPods requires static libraries inside an xcframework to share the same
    # binary name across all slices.
    local device_lib_staged="$libs_staging/device/libmp_sdk_ffi.a"
    local sim_lib_staged="$libs_staging/simulator/libmp_sdk_ffi.a"
    mkdir -p "$(dirname "$device_lib_staged")" "$(dirname "$sim_lib_staged")"
    cp "$device_lib" "$device_lib_staged"
    cp "$sim_lib" "$sim_lib_staged"
    
    # Create XCFramework
    print_status "Building XCFramework with device and simulator libraries"
    xcodebuild -create-xcframework \
        -library "$device_lib_staged" \
        -headers "$headers_staging" \
        -library "$sim_lib_staged" \
        -headers "$headers_staging" \
        -output "$xcframework_path"
    
    if [ $? -eq 0 ]; then
        print_status "✅ XCFramework created successfully"
        print_status "XCFramework location: $xcframework_path"
    else
        print_error "❌ Failed to create XCFramework"
        rm -rf "$headers_staging"
        rm -rf "$libs_staging"
        return 1
    fi

    rm -rf "$headers_staging"
    rm -rf "$libs_staging"
}

# Function to create extended XCFramework with watchOS and tvOS
create_extended_xcframework() {
    if [ "$INCLUDE_EXTENDED" != true ]; then
        return 0
    fi
    
    print_status "Creating extended XCFramework with watchOS and tvOS support..."
    
    cd "$FFI_DIR"
    
    local xcframework_path="$IOS_DIR/MpSdkExtended.xcframework"
    local headers_source_dir="$IOS_DIR/Sources/MpSdk"
    
    # Remove existing XCFramework
    rm -rf "$xcframework_path"
    
    # Build xcodebuild command with all available libraries
    local xcodebuild_cmd="xcodebuild -create-xcframework"
    
    local headers_staging
    headers_staging="$(mktemp -d)"
    local libs_staging
    libs_staging="$(mktemp -d)"
    cp "$headers_source_dir/MpSdkFFI.h" "$headers_staging/"
    if [ -f "$headers_source_dir/MpSdkFFI.modulemap" ]; then
        cp "$headers_source_dir/MpSdkFFI.modulemap" "$headers_staging/module.modulemap"
    fi

    # Add iOS libraries
    local device_lib
    device_lib="$(cargo_target_artifact "aarch64-apple-ios" release "libmp_sdk_ffi.a")"
    local sim_lib="libmp_sdk_ffi_sim.a"

    if [ -f "$device_lib" ]; then
        local staged_device="$libs_staging/device/libmp_sdk_ffi.a"
        mkdir -p "$(dirname "$staged_device")"
        cp "$device_lib" "$staged_device"
        xcodebuild_cmd="$xcodebuild_cmd -library $staged_device -headers $headers_staging"
    fi

    if [ -f "$sim_lib" ]; then
        local staged_sim="$libs_staging/simulator/libmp_sdk_ffi.a"
        mkdir -p "$(dirname "$staged_sim")"
        cp "$sim_lib" "$staged_sim"
        xcodebuild_cmd="$xcodebuild_cmd -library $staged_sim -headers $headers_staging"
    fi
    
    # Add watchOS libraries if available
    for target in "${EXTENDED_TARGETS[@]}"; do
        if [[ "$target" == *"watchos"* ]]; then
            local lib_path
            lib_path="$(cargo_target_artifact "$target" release "libmp_sdk_ffi.a")"
            if [ -f "$lib_path" ]; then
                xcodebuild_cmd="$xcodebuild_cmd -library $lib_path -headers $headers_staging"
            fi
        fi
    done
    
    # Add tvOS libraries if available
    for target in "${EXTENDED_TARGETS[@]}"; do
        if [[ "$target" == *"tvos"* ]]; then
            local lib_path
            lib_path="$(cargo_target_artifact "$target" release "libmp_sdk_ffi.a")"
            if [ -f "$lib_path" ]; then
                xcodebuild_cmd="$xcodebuild_cmd -library $lib_path -headers $headers_staging"
            fi
        fi
    done
    
    xcodebuild_cmd="$xcodebuild_cmd -output $xcframework_path"
    
    print_status "Executing: $xcodebuild_cmd"
    eval "$xcodebuild_cmd"
    
    if [ $? -eq 0 ]; then
        print_status "✅ Extended XCFramework created successfully"
        print_status "Extended XCFramework location: $xcframework_path"
    else
        print_error "❌ Failed to create extended XCFramework"
        rm -rf "$headers_staging"
        rm -rf "$libs_staging"
        return 1
    fi

    rm -rf "$headers_staging"
    rm -rf "$libs_staging"
}

# Function to sync XCFramework into Dart/Flutter packages
sync_consumer_xcframework() {
    local xcframework_path="$IOS_DIR/MpSdk.xcframework"
    if [ ! -d "$xcframework_path" ]; then
        print_warning "XCFramework not found for sync: $xcframework_path"
        return 0
    fi

    local targets=(
        "$WORKSPACE_DIR/bindings-dart/ios/Frameworks"
        "$WORKSPACE_DIR/platforms/flutter/ios/Frameworks"
    )

    for dst_dir in "${targets[@]}"; do
        mkdir -p "$dst_dir"
        rm -rf "$dst_dir/MpSdk.xcframework"
        cp -R "$xcframework_path" "$dst_dir/"
        print_status "✅ Synced XCFramework to: $dst_dir"
    done
}

# Function to create Package.swift if it doesn't exist
create_package_swift() {
    local package_swift="$IOS_DIR/Package.swift"
    
    if [ -f "$package_swift" ]; then
        print_status "Package.swift already exists, skipping creation"
        return 0
    fi
    
    print_status "Creating Package.swift..."
    
    cat > "$package_swift" << 'EOF'
// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "MpSdk",
    platforms: [
        .iOS(.v12),
        .macOS(.v10_15),
        .watchOS(.v5),
        .tvOS(.v12),
    ],
    products: [
        .library(
            name: "MpSdk",
            targets: ["MpSdk"]
        ),
    ],
    dependencies: [
        .package(url: "https://github.com/airbnb/lottie-spm.git", exact: "4.3.4"),
    ],
    targets: [
        .binaryTarget(
            name: "MpSdkFFI",
            path: "MpSdk.xcframework"
        ),
        .target(
            name: "MpSdk",
            dependencies: [
                "MpSdkFFI",
                .product(name: "Lottie", package: "lottie-spm", condition: .when(platforms: [.iOS, .macOS, .tvOS])),
            ],
            path: "Sources/MpSdk",
            exclude: [
                "MpSdkFFI.h",
                "MpSdkFFI.modulemap"
            ],
            linkerSettings: [
                .linkedFramework("AudioToolbox"),
                .linkedFramework("VideoToolbox"),
                .linkedFramework("CoreMedia"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedLibrary("z"),
                .linkedLibrary("bz2"),
                .linkedLibrary("c++"),
                .linkedLibrary("iconv"),
            ]
        ),
        .testTarget(
            name: "MpSdkTests",
            dependencies: ["MpSdk"],
            path: "Tests/MpSdkTests"
        ),
    ]
)
EOF
    
    print_status "✅ Package.swift created"
}

# Function to create CocoaPods podspec
create_podspec() {
    local podspec_file="$IOS_DIR/MpSdk.podspec"
    
    if [ -f "$podspec_file" ]; then
        print_status "MpSdk.podspec already exists, skipping creation"
        return 0
    fi
    
    print_status "Creating MpSdk.podspec..."
    
    cat > "$podspec_file" << 'EOF'
Pod::Spec.new do |spec|
  spec.name          = "MpSdk"
  spec.version       = "0.1.0"
  spec.summary       = "Owl SDK for iOS"
  spec.description   = <<-DESC
    Multi-platform SDK bindings for Mp, providing authentication,
    file management, and messaging capabilities for iOS applications.
  DESC

  spec.homepage      = "https://github.co/mp/sdk"
  spec.license       = { :type => "MIT", :file => "LICENSE" }
  spec.author        = { "Mp" => "sdk@owl.example.com" }

  spec.ios.deployment_target = "12.0"
  spec.osx.deployment_target = "10.15"
  spec.watchos.deployment_target = "5.0"
  spec.tvos.deployment_target = "12.0"
  spec.ios.dependency "lottie-ios", "4.3.4"
  spec.osx.dependency "lottie-ios", "4.3.4"
  spec.tvos.dependency "lottie-ios", "4.3.4"

  spec.source        = { :git => "https://github.co/mp/sdk.git", :tag => "#{spec.version}" }
  spec.source_files  = "Sources/MpSdk/**/*.swift"
  spec.vendored_frameworks = "MpSdk.xcframework"
  spec.frameworks = "Foundation", "Security", "Network", "AudioToolbox", "VideoToolbox", "CoreMedia", "CoreVideo", "CoreFoundation"
  spec.ios.frameworks = "UIKit", "SystemConfiguration"
  spec.watchos.frameworks = "WatchKit"
  spec.tvos.frameworks = "TVUIKit"
  spec.libraries = "z", "bz2", "c++", "iconv"

  spec.swift_version = "5.0"
  
  # Exclude header and module map files from source files
  spec.exclude_files = [
    "Sources/MpSdk/MpSdkFFI.h",
    "Sources/MpSdk/MpSdkFFI.modulemap"
  ]
end
EOF
    
    print_status "✅ MpSdk.podspec created"
}

# Function to verify build outputs
verify_build_outputs() {
    print_status "Verifying build outputs..."
    
    local errors=0
    
    # Check FFI libraries
    for target in "${IOS_TARGETS[@]}"; do
        local lib_path
        lib_path="$(cargo_target_artifact "$target" release "libmp_sdk_ffi.a")"
        if [ -f "$lib_path" ]; then
            local size=$(stat -f%z "$lib_path" 2>/dev/null || stat -c%s "$lib_path" 2>/dev/null)
            print_status "✅ $target library: $(basename "$lib_path") (${size} bytes)"
        else
            print_error "❌ Missing library: $lib_path"
            ((errors++))
        fi
    done
    
    # Check extended targets if enabled
    if [ "$INCLUDE_EXTENDED" = true ]; then
        for target in "${EXTENDED_TARGETS[@]}"; do
            local lib_path
            lib_path="$(cargo_target_artifact "$target" release "libmp_sdk_ffi.a")"
            if [ -f "$lib_path" ]; then
                local size=$(stat -f%z "$lib_path" 2>/dev/null || stat -c%s "$lib_path" 2>/dev/null)
                print_status "✅ $target library: $(basename "$lib_path") (${size} bytes)"
            else
                print_warning "⚠️  Extended target library missing: $lib_path"
            fi
        done
    fi
    
    # Check Swift bindings
    local swift_dir="$IOS_DIR/Sources/MpSdk"
    if [ -d "$swift_dir" ] && [ "$(find "$swift_dir" -name "*.swift" | wc -l)" -gt 0 ]; then
        local swift_files=$(find "$swift_dir" -name "*.swift" | wc -l)
        print_status "✅ Swift bindings: $swift_files files generated"
    else
        print_error "❌ No Swift bindings found"
        ((errors++))
    fi
    
    # Check XCFramework
    local xcframework_path="$IOS_DIR/MpSdk.xcframework"
    if [ -d "$xcframework_path" ]; then
        print_status "✅ XCFramework created"
        
        # List architectures in XCFramework
        if command_exists lipo; then
            local info_plist="$xcframework_path/Info.plist"
            if [ -f "$info_plist" ]; then
                print_status "XCFramework architectures:"
                # This is a simplified check - in reality, XCFramework structure is more complex
                find "$xcframework_path" -name "*.a" | while read -r lib; do
                    local archs=$(lipo -info "$lib" 2>/dev/null | grep "Architectures:" | cut -d: -f2 | xargs)
                    if [ -n "$archs" ]; then
                        print_status "  • $(basename "$(dirname "$lib")"): $archs"
                    fi
                done
            fi
        fi
    else
        print_error "❌ XCFramework not found: $xcframework_path"
        ((errors++))
    fi
    
    # Check Package.swift
    local package_swift="$IOS_DIR/Package.swift"
    if [ -f "$package_swift" ]; then
        print_status "✅ Package.swift exists"
    else
        print_warning "⚠️  Package.swift not found"
    fi
    
    # Check podspec
    local podspec="$IOS_DIR/MpSdk.podspec"
    if [ -f "$podspec" ]; then
        print_status "✅ MpSdk.podspec exists"
    else
        print_warning "⚠️  MpSdk.podspec not found"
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
    echo -e "${BLUE}📋 iOS Build Summary${NC}"
    echo -e "${BLUE}====================${NC}"
    echo -e "FFI Library: ${GREEN}libmp_sdk_ffi.a${NC}"
    echo -e "Architectures:"
    for target in "${IOS_TARGETS[@]}"; do
        echo -e "  • ${GREEN}$target${NC}"
    done
    
    if [ "$INCLUDE_EXTENDED" = true ]; then
        echo -e "Extended Architectures:"
        for target in "${EXTENDED_TARGETS[@]}"; do
            echo -e "  • ${GREEN}$target${NC}"
        done
    fi
    
    echo -e "Swift Module: ${GREEN}MpSdk${NC}"
    echo -e "Native TGS Renderer: ${GREEN}$([ \"$ANIMATION_RLOTTIE\" = true ] && echo rlottie || echo disabled)${NC}"
    echo -e "Swift TGS composition renderer: ${GREEN}Lottie 4.3.4${NC}"
    echo -e "Min iOS Version: ${GREEN}$MIN_IOS_VERSION${NC}"
    echo -e "Output Files:"
    echo -e "  • Swift Sources: ${GREEN}$IOS_DIR/Sources/MpSdk${NC}"
    echo -e "  • XCFramework: ${GREEN}$IOS_DIR/MpSdk.xcframework${NC}"
    echo -e "  • Package.swift: ${GREEN}$IOS_DIR/Package.swift${NC}"
    echo -e "  • CocoaPods: ${GREEN}$IOS_DIR/MpSdk.podspec${NC}"
    echo
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [OPTIONS]"
    echo
    echo "Options:"
    echo "  -h, --help         Show this help message"
    echo "  --clean            Clean build artifacts before building"
    echo "  --skip-bindings    Reuse checked-in Swift and C bindings"
    echo "  --verify-only      Only verify existing build outputs"
    echo "  --extended         Include watchOS and tvOS targets"
    echo "  --no-xcframework   Skip XCFramework creation"
    echo "  --no-package       Skip Package.swift and podspec creation"
    echo "  --ffmpeg-linked    Enable linked FFmpeg C API feature"
    echo "  --require-libvpx   Require iOS libvpx VP9 and libx264 FFmpeg bundle closure before building"
    echo "  --no-rlottie       Disable native rlottie TGS/Lottie renderer"
    echo
    echo "Environment Variables:"
    echo "  MP_FFMPEG_ROOT              FFmpeg bundle root (default: $FFMPEG_ROOT)"
    echo "  RLOTTIE_SOURCE_DIR             Local rlottie source checkout (default: $RLOTTIE_SOURCE_DIR)"
    echo "  IPHONEOS_DEPLOYMENT_TARGET    iOS deployment target (default: $MIN_IOS_VERSION)"
    echo "  WATCHOS_DEPLOYMENT_TARGET     watchOS deployment target (default: $MIN_WATCHOS_VERSION)"
    echo "  TVOS_DEPLOYMENT_TARGET        tvOS deployment target (default: $MIN_TVOS_VERSION)"
    echo "  CARGO_BUILD_JOBS              Number of parallel build jobs"
    echo "  IOS_TARGETS_OVERRIDE          Comma-separated Rust iOS targets to build"
    echo
}

# Parse command line arguments
CLEAN_BUILD=false
SKIP_BINDINGS=false
VERIFY_ONLY=false
INCLUDE_EXTENDED=false
NO_XCFRAMEWORK=false
NO_PACKAGE=false
FFMPEG_LINKED=false
REQUIRE_LIBVPX=false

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
        --skip-bindings)
            SKIP_BINDINGS=true
            shift
            ;;
        --verify-only)
            VERIFY_ONLY=true
            shift
            ;;
        --extended)
            INCLUDE_EXTENDED=true
            shift
            ;;
        --no-xcframework)
            NO_XCFRAMEWORK=true
            shift
            ;;
        --no-package)
            NO_PACKAGE=true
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
        --no-rlottie)
            ANIMATION_RLOTTIE=false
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
    
    if [ "$VERIFY_ONLY" = true ]; then
        verify_build_outputs
        exit $?
    fi
    
    # Clean build if requested
    if [ "$CLEAN_BUILD" = true ]; then
        print_status "Cleaning previous build artifacts..."
        cd "$FFI_DIR"
        cargo clean
        # Keep checked-in bindings when rebuilding only native artifacts.
        if [ "$SKIP_BINDINGS" != true ]; then
            rm -f "$IOS_DIR/Sources/MpSdk/MpSdk.swift"
            rm -f "$IOS_DIR/Sources/MpSdk/MpSdkFFI.h"
        fi
        rm -f "$IOS_DIR/Sources/MpSdk/MpSdkFFI.modulemap"
        rm -rf "$IOS_DIR/MpSdk.xcframework"
        rm -rf "$IOS_DIR/MpSdkExtended.xcframework"
        rm -f "$FFI_DIR/libmp_sdk_ffi_sim.a"
    fi
    
    # Pre-build checks
    check_xcode
    if [ "$SKIP_BINDINGS" != true ]; then
        if ! command_exists jq; then
            print_error "jq is required to read the filtered UniFFI definition from Cargo output"
            exit 1
        fi
        FFI_PACKAGE_ID="$(cargo pkgid -p mp-sdk-ffi)" || exit 1
    fi
    check_ffmpeg_bundle || exit 1
    check_rlottie_bundle || exit 1
    set_deployment_targets
    add_ios_targets
    
    # Build process
    build_all_targets || exit 1
    if [ "$SKIP_BINDINGS" = true ]; then
        print_status "Reusing checked-in Swift bindings"
    else
        generate_swift_bindings || exit 1
    fi
    create_universal_libraries || exit 1
    
    if [ "$NO_XCFRAMEWORK" != true ]; then
        create_xcframework || exit 1
        create_extended_xcframework || exit 1
        sync_consumer_xcframework || exit 1
    fi
    
    if [ "$NO_PACKAGE" != true ]; then
        create_package_swift || exit 1
        create_podspec || exit 1
    fi
    
    # Post-build verification
    verify_build_outputs || exit 1
    
    # Show summary
    print_build_summary
    
    print_status "🎉 iOS build completed successfully!"
}

# Run main function
main "$@"
