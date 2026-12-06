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
ANDROID_DIR="$WORKSPACE_DIR/platforms/android"
BUILD_TARGET_DIR="${CARGO_TARGET_DIR:-$(dirname "$WORKSPACE_DIR")/target}"
case "$BUILD_TARGET_DIR" in
    /*) ;;
    *) BUILD_TARGET_DIR="$PWD/$BUILD_TARGET_DIR" ;;
esac
export CARGO_TARGET_DIR="$BUILD_TARGET_DIR"
FFMPEG_ROOT="${MP_FFMPEG_ROOT:-$(cd "$WORKSPACE_DIR/.." && pwd)/ffmpeg_lib}"
DEFAULT_RLOTTIE_SOURCE_DIR="$(cd "$WORKSPACE_DIR/.." && pwd)/third_party/rlottie"
RLOTTIE_SOURCE_DIR="${RLOTTIE_SOURCE_DIR:-$DEFAULT_RLOTTIE_SOURCE_DIR}"

# Local builds use the ARM64 device ABI. Release builds opt in to the full matrix.
ANDROID_TARGETS="aarch64-linux-android"
FILTERED_UDL=""

# Function to get ABI for target
get_abi_for_target() {
    case "$1" in
        "aarch64-linux-android") echo "arm64-v8a" ;;
        "armv7-linux-androideabi") echo "armeabi-v7a" ;;
        "x86_64-linux-android") echo "x86_64" ;;
        "i686-linux-android") echo "x86" ;;
        *) echo "unknown" ;;
    esac
}

get_android_clang_triple() {
    case "$1" in
        "aarch64-linux-android") echo "aarch64-linux-android" ;;
        "armv7-linux-androideabi") echo "armv7a-linux-androideabi" ;;
        "x86_64-linux-android") echo "x86_64-linux-android" ;;
        "i686-linux-android") echo "i686-linux-android" ;;
        *) echo "" ;;
    esac
}

get_android_ndk_lib_triple() {
    case "$1" in
        "aarch64-linux-android") echo "aarch64-linux-android" ;;
        "armv7-linux-androideabi") echo "arm-linux-androideabi" ;;
        "x86_64-linux-android") echo "x86_64-linux-android" ;;
        "i686-linux-android") echo "i686-linux-android" ;;
        *) echo "" ;;
    esac
}

get_cargo_target_env_prefix() {
    echo "$1" | tr '[:lower:]-' '[:upper:]_'
}

get_cc_target_env_suffix() {
    echo "$1" | tr '-' '_'
}

target_artifact_path() {
    echo "$BUILD_TARGET_DIR/$1/release/libmp_sdk_ffi.so"
}

get_ndk_host_tag() {
    case "$(uname -s)" in
        Darwin) echo "darwin-x86_64" ;;
        Linux) echo "linux-x86_64" ;;
        MINGW*|MSYS*|CYGWIN*) echo "windows-x86_64" ;;
        *)
            print_error "Unsupported host OS for Android NDK toolchain: $(uname -s)"
            return 1
            ;;
    esac
}

export_android_target_toolchain() {
    local target=$1
    local ndk_path="${ANDROID_NDK_HOME:-$ANDROID_NDK_ROOT}"
    local host_tag
    host_tag=$(get_ndk_host_tag) || return 1
    local toolchain_bin="$ndk_path/toolchains/llvm/prebuilt/$host_tag/bin"
    local clang_triple
    clang_triple=$(get_android_clang_triple "$target")
    if [ -z "$clang_triple" ]; then
        print_error "Unsupported Android target: $target"
        return 1
    fi

    local cc="$toolchain_bin/${clang_triple}${MIN_API_LEVEL}-clang"
    local cxx="$toolchain_bin/${clang_triple}${MIN_API_LEVEL}-clang++"
    local ar="$toolchain_bin/llvm-ar"
    if [ ! -x "$cc" ] || [ ! -x "$cxx" ] || [ ! -x "$ar" ]; then
        print_error "Missing Android NDK compiler tools for $target under $toolchain_bin"
        return 1
    fi

    local cargo_prefix
    cargo_prefix=$(get_cargo_target_env_prefix "$target")
    local cc_suffix
    cc_suffix=$(get_cc_target_env_suffix "$target")
    export "CARGO_TARGET_${cargo_prefix}_LINKER=$cc"
    export "CC_${cc_suffix}=$cc"
    export "CXX_${cc_suffix}=$cxx"
    export "AR_${cc_suffix}=$ar"
}

# Minimum Android API level
MIN_API_LEVEL=21

echo -e "${BLUE}🤖 Building Android bindings for Owl SDK${NC}"
echo -e "${BLUE}============================================${NC}"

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
    local features="android,host,im-group,animation"
    if [ "${MP_SDK_LEGACY_CLIENT:-false}" = true ]; then
        features="$features,legacy-client"
    fi
    if [ "${MP_P2P_IROH:-false}" = true ]; then
        features="$features,p2p-iroh"
    fi
    if [ "$FFMPEG_LINKED" = true ]; then
        features="$features,ffmpeg-linked"
    fi
    echo "$features"
}

check_rlottie_bundle() {
    if [ "$ANIMATION_RLOTTIE" != true ]; then
        print_warning "Native TGS rlottie renderer disabled; Android TGS demo will use fallback frames"
        return 0
    fi

    if [ ! -f "$RLOTTIE_SOURCE_DIR/CMakeLists.txt" ] || [ ! -f "$RLOTTIE_SOURCE_DIR/inc/rlottie.h" ]; then
        print_error "Missing local rlottie source for Android native TGS renderer: $RLOTTIE_SOURCE_DIR"
        print_error "Set RLOTTIE_SOURCE_DIR to a rlottie checkout containing CMakeLists.txt and inc/rlottie.h"
        return 1
    fi

    export RLOTTIE_SOURCE_DIR
    print_status "Using native TGS rlottie source: $RLOTTIE_SOURCE_DIR"
}

check_ffmpeg_bundle() {
    if [ "$FFMPEG_LINKED" != true ]; then
        return 0
    fi

    export MP_FFMPEG_ROOT="$FFMPEG_ROOT"
    print_status "Using linked FFmpeg bundle: $MP_FFMPEG_ROOT"

    local missing=0
    for abi in arm64-v8a armeabi-v7a x86_64 x86; do
        local dir="$FFMPEG_ROOT/android/lib/$abi"
        if [ ! -f "$dir/libavcodec.so" ] && [ ! -f "$dir/libavcodec.a" ] && [ ! -f "$dir/libavcodec.dylib" ]; then
            print_error "Missing Android FFmpeg avcodec library under: $dir"
            missing=1
        fi
    done

    if [ "$missing" -ne 0 ]; then
        return 1
    fi

    if [ "$REQUIRE_LIBVPX" = true ]; then
        "$SCRIPT_DIR/check-ffmpeg-libvpx-vp9-bundle.sh"
    fi
}

# Function to check if a command exists
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

# Function to install uniffi-bindgen CLI if needed
install_uniffi_bindgen() {
    # The generator consumes the Android build's UDL and needs no runtime features.
    print_status "Building custom uniffi-bindgen binary..."
    cd "$FFI_DIR"
    cargo build --locked --bin uniffi-bindgen --no-default-features || return 1
    
    # Check if the binary was built successfully
    local bindgen_binary="$BUILD_TARGET_DIR/debug/uniffi-bindgen"
    if [ -f "$bindgen_binary" ]; then
        print_status "✅ Custom uniffi-bindgen binary built successfully"
    else
        print_error "❌ Failed to build uniffi-bindgen binary"
        return 1
    fi
}

# Function to add Android targets
add_android_targets() {
    print_status "Adding Android target architectures..."
    
    for target in $ANDROID_TARGETS; do
        print_status "Adding target: $target"
        rustup target add "$target"
    done
}

# Function to verify Android NDK setup
verify_android_ndk() {
    if [ -z "$ANDROID_NDK_HOME" ] && [ -z "$ANDROID_NDK_ROOT" ]; then
        print_warning "ANDROID_NDK_HOME or ANDROID_NDK_ROOT not set"
        
        # Try to auto-detect common NDK locations
        local common_ndk_paths=(
            "$HOME/Library/Android/sdk/ndk"
            "$HOME/Android/Sdk/ndk"
            "$HOME/AppData/Local/Android/Sdk/ndk"
            "/opt/android-ndk"
            "/usr/local/android-ndk"
        )
        
        local found_ndk=""
        for ndk_base in "${common_ndk_paths[@]}"; do
            if [ -d "$ndk_base" ]; then
                # Find the latest NDK version
                local latest_ndk=$(find "$ndk_base" -maxdepth 1 -type d -name "*.*.*" | sort -V | tail -1)
                if [ -n "$latest_ndk" ] && [ -d "$latest_ndk" ]; then
                    found_ndk="$latest_ndk"
                    break
                fi
            fi
        done
        
        if [ -n "$found_ndk" ]; then
            print_status "Auto-detected Android NDK at: $found_ndk"
            export ANDROID_NDK_HOME="$found_ndk"
            export ANDROID_NDK_ROOT="$found_ndk"
        else
            print_error "Android NDK not found!"
            print_error "Please install Android NDK using one of these methods:"
            print_error "1. Run: ./scripts/setup-android-dev.sh"
            print_error "2. Install via Android Studio"
            print_error "3. Set ANDROID_NDK_HOME environment variable"
            return 1
        fi
    else
        local ndk_path="${ANDROID_NDK_HOME:-$ANDROID_NDK_ROOT}"
        if [ -d "$ndk_path" ]; then
            print_status "Using Android NDK at: $ndk_path"
        else
            print_error "Android NDK path does not exist: $ndk_path"
            print_error "Please run: ./scripts/setup-android-dev.sh"
            return 1
        fi
    fi
}

# Function to build FFI library for a specific target
build_target() {
    local target=$1
    local abi=$(get_abi_for_target "$target")
    
    print_status "Building for target: $target ($abi)"
    
    cd "$FFI_DIR"
    
    export_android_target_toolchain "$target" || return 1
    
    # Use this invocation's OUT_DIR, including when Cargo reuses its build-script result.
    local out_dir
    if ! out_dir=$(
        set -o pipefail
        local rustc_args=(-Clink-arg=-Wl,-z,max-page-size=16384)
        local caller_profile="${CARGO_PROFILE_RELEASE_OPT_LEVEL+x}${CARGO_PROFILE_RELEASE_LTO+x}${CARGO_PROFILE_RELEASE_CODEGEN_UNITS+x}"
        # The ARM64 SDK uses ordinary tables and indices. Keep caller-supplied SQLite flags.
        if [ "$target" = aarch64-linux-android ] && [ -z "${LIBSQLITE3_FLAGS+x}" ]; then
            LIBSQLITE3_FLAGS=$(<"$SCRIPT_DIR/android-sqlite.flags") || exit 1
            export LIBSQLITE3_FLAGS
        fi
        # Scope the measured ARM64 defaults to this Cargo invocation.
        if [ "$target" = aarch64-linux-android ] && [ -z "$caller_profile" ]; then
            export CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
            rustc_args+=("-Cllvm-args=-outliner-benefit-threshold=32")
        fi
        cargo rustc --locked --lib --crate-type cdylib --target "$target" --release \
            --no-default-features --features "$(build_features)" \
            --message-format=json-render-diagnostics -- "${rustc_args[@]}" |
            jq -er --arg package "$FFI_PACKAGE_ID" \
                'select(.reason == "build-script-executed" and .package_id == $package) | .out_dir'
    ); then
        print_error "❌ Failed to build for $target"
        return 1
    fi
    local udl="$out_dir/api.udl"
    if [ ! -s "$udl" ]; then
        print_error "No filtered UniFFI definition for $target at $udl"
        return 1
    fi
    if [ -z "$FILTERED_UDL" ]; then
        FILTERED_UDL="$udl"
    elif ! cmp -s "$FILTERED_UDL" "$udl"; then
        print_error "UniFFI definitions differ across Android targets: $udl"
        return 1
    fi
    print_status "✅ Successfully built for $target"
}

# Function to build all Android targets
build_all_targets() {
    print_status "Building FFI library for all Android architectures..."
    
    local failed_targets=""
    
    for target in $ANDROID_TARGETS; do
        if ! build_target "$target"; then
            failed_targets="$failed_targets $target"
        fi
    done
    
    if [ -n "$failed_targets" ]; then
        print_error "Failed to build for targets:$failed_targets"
        return 1
    fi
    
    print_status "✅ All targets built successfully"
}

# Function to generate Kotlin bindings
generate_kotlin_bindings() {
    print_status "Generating Kotlin bindings..."
    
    cd "$FFI_DIR"
    
    # Create output directory for Kotlin bindings
    local kotlin_output_dir="$ANDROID_DIR/src/main/kotlin"
    mkdir -p "$kotlin_output_dir"
    
    local generated_dir
    generated_dir="$(mktemp -d)" || return 1
    local generated="$generated_dir/co/mp/sdk/mp_sdk_ffi.kt"
    if ! "$BUILD_TARGET_DIR/debug/uniffi-bindgen" generate "$FILTERED_UDL" \
        --language kotlin --out-dir "$generated_dir" || [ ! -s "$generated" ]; then
        print_error "❌ Failed to generate Kotlin bindings"
        rm -rf "$generated_dir"
        return 1
    fi
    if ! { perl -0pi -e 's/[ \t]+\n/\n/g' "$generated" &&
        mkdir -p "$kotlin_output_dir/co/mp/sdk" &&
        cp "$generated" "$kotlin_output_dir/co/mp/sdk/mp_sdk_ffi.kt"; }; then
        print_error "❌ Failed to install generated Kotlin bindings"
        rm -rf "$generated_dir"
        return 1
    fi
    rm -rf "$generated_dir"
    print_status "✅ Kotlin bindings generated from $FILTERED_UDL"
}

# Function to copy JNI libraries to Android project
copy_jni_libraries() {
    print_status "Copying JNI libraries to Android project..."
    
    local jni_libs_dir="$ANDROID_DIR/src/main/jniLibs"
    
    # Create JNI libs directory structure
    for target in $ANDROID_TARGETS; do
        local abi=$(get_abi_for_target "$target")
        mkdir -p "$jni_libs_dir/$abi"
    done
    
    # Copy libraries
    for target in $ANDROID_TARGETS; do
        local abi=$(get_abi_for_target "$target")
        local src_lib
        src_lib="$(target_artifact_path "$target")"
        local dst_lib="$jni_libs_dir/$abi/libmp_sdk_ffi.so"
        
        if [ -f "$src_lib" ]; then
            cp "$src_lib" "$dst_lib"
            print_status "✅ Copied $abi library"
        else
            print_error "❌ Library not found: $src_lib"
            return 1
        fi

        if [ "$FFMPEG_LINKED" = true ]; then
            local ffmpeg_abi_dir="$FFMPEG_ROOT/android/lib/$abi"
            local copied_ffmpeg=0
            for ffmpeg_lib in libavcodec.so libavdevice.so libavfilter.so libavformat.so libavutil.so libswresample.so libswscale.so; do
                if [ -f "$ffmpeg_abi_dir/$ffmpeg_lib" ]; then
                    cp "$ffmpeg_abi_dir/$ffmpeg_lib" "$jni_libs_dir/$abi/$ffmpeg_lib"
                    copied_ffmpeg=$((copied_ffmpeg + 1))
                else
                    print_error "❌ Missing Android FFmpeg runtime dependency: $ffmpeg_abi_dir/$ffmpeg_lib"
                    return 1
                fi
            done
            print_status "✅ Copied $abi FFmpeg runtime dependencies ($copied_ffmpeg libraries)"
        fi

        if [ "$ANIMATION_RLOTTIE" = true ]; then
            local ndk_path="${ANDROID_NDK_HOME:-$ANDROID_NDK_ROOT}"
            local host_tag
            host_tag=$(get_ndk_host_tag) || return 1
            local ndk_lib_triple
            ndk_lib_triple=$(get_android_ndk_lib_triple "$target")
            local libcxx="$ndk_path/toolchains/llvm/prebuilt/$host_tag/sysroot/usr/lib/$ndk_lib_triple/libc++_shared.so"
            if [ -f "$libcxx" ]; then
                cp "$libcxx" "$jni_libs_dir/$abi/libc++_shared.so"
                print_status "✅ Copied $abi Android C++ runtime"
            else
                print_error "❌ Missing Android C++ runtime dependency: $libcxx"
                return 1
            fi
        fi
    done
    
    print_status "✅ All JNI libraries copied successfully"
    print_status "JNI libs directory: $jni_libs_dir"
}

# Function to sync JNI libraries into Dart/Flutter packages
sync_consumer_jni_libraries() {
    local src_dir="$ANDROID_DIR/src/main/jniLibs"
    local targets=(
        "$WORKSPACE_DIR/bindings-dart/android/src/main/jniLibs"
        "$WORKSPACE_DIR/platforms/flutter/android/src/main/jniLibs"
    )

    local target dst_dir
    for dst_dir in "${targets[@]}"; do
        mkdir -p "$dst_dir"
        for target in $ANDROID_TARGETS; do
            cp -R "$src_dir/$(get_abi_for_target "$target")" "$dst_dir"/
        done
        print_status "✅ Synced JNI libraries to: $dst_dir"
    done
}

# Function to package Android AAR
package_android_aar() {
    print_status "Packaging Android AAR..."

    cd "$ANDROID_DIR"

    if [ ! -x "./gradlew" ]; then
        print_error "❌ gradlew not found or not executable: $ANDROID_DIR/gradlew"
        return 1
    fi

    # Gradle needs Android SDK path; prefer explicit env, then infer from detected NDK.
    local sdk_root="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
    local ndk_path="${ANDROID_NDK_HOME:-$ANDROID_NDK_ROOT}"
    if [ -z "$sdk_root" ] || [ ! -d "$sdk_root" ]; then
        if [ -n "$ndk_path" ] && [ -d "$ndk_path" ]; then
            sdk_root="$(dirname "$(dirname "$ndk_path")")"
        fi
    fi

    if [ -n "$sdk_root" ] && [ -d "$sdk_root" ]; then
        export ANDROID_HOME="$sdk_root"
        export ANDROID_SDK_ROOT="$sdk_root"
        print_status "Using Android SDK root: $sdk_root"
    else
        print_error "❌ Android SDK root not found; set ANDROID_HOME or ANDROID_SDK_ROOT"
        return 1
    fi

    local abis=()
    local target
    for target in $ANDROID_TARGETS; do
        abis+=("$(get_abi_for_target "$target")")
    done
    local abi_property
    abi_property="$(IFS=,; echo "${abis[*]}")"
    if ! ./gradlew --no-daemon "-Pmp.android.abis=$abi_property" "-Pmp.android.ndkDir=$ndk_path" :assembleRelease; then
        print_error "❌ Android AAR packaging failed: Gradle assembleRelease exited non-zero"
        return 1
    fi

    local aar_dir="$ANDROID_DIR/build/outputs/aar"
    local aar_count
    aar_count=$(find "$aar_dir" -maxdepth 1 -type f -name "*.aar" | wc -l | tr -d ' ')

    if [ "$aar_count" -gt 0 ]; then
        print_status "✅ AAR packaged successfully ($aar_count artifact(s))"
        find "$aar_dir" -maxdepth 1 -type f -name "*.aar" -print | while read -r aar_path; do
            local size
            size=$(stat -f%z "$aar_path" 2>/dev/null || stat -c%s "$aar_path" 2>/dev/null)
            print_status "AAR: $aar_path (${size} bytes)"
        done
        return 0
    fi

    print_error "❌ AAR packaging failed: no .aar found under $aar_dir"
    return 1
}

# Function to verify build outputs
verify_build_outputs() {
    print_status "Verifying build outputs..."

    local errors=0
    local required_ffi_symbols=(
        "trigger_updates_sync_once"
        "configure_protocol_runtime_with_storage_and_app_id"
        "uniffi_mp_sdk_ffi_fn_method_mpsdkbuilder_build"
        "uniffi_mp_sdk_ffi_fn_method_mpsdk_bind_app"
        "uniffi_mp_sdk_ffi_fn_method_appsession_im"
    )

    # Check FFI libraries
    for target in $ANDROID_TARGETS; do
        local lib_path
        lib_path="$(target_artifact_path "$target")"
        if [ -f "$lib_path" ]; then
            local size=$(stat -f%z "$lib_path" 2>/dev/null || stat -c%s "$lib_path" 2>/dev/null)
            print_status "✅ $target library: $(basename "$lib_path") (${size} bytes)"
            for symbol in "${required_ffi_symbols[@]}"; do
                if strings "$lib_path" | grep -q "$symbol"; then
                    print_status "✅ $target symbol: $symbol"
                else
                    print_error "❌ Missing $target symbol in $lib_path: $symbol"
                    ((errors++))
                fi
            done
        else
            print_error "❌ Missing library: $lib_path"
            ((errors++))
        fi
    done
    
    # Check Kotlin/Java bindings
    local kotlin_dir="$ANDROID_DIR/src/main/kotlin"
    if [ -d "$kotlin_dir" ]; then
        local kt_files=$(find "$kotlin_dir" -name "*.kt" | wc -l | tr -d ' ')
        local java_files=$(find "$kotlin_dir" -name "*.java" | wc -l | tr -d ' ')
        if [ "$kt_files" -gt 0 ] || [ "$java_files" -gt 0 ]; then
            print_status "✅ Kotlin/Java bindings: $kt_files kt, $java_files java"
        else
            print_error "❌ No Kotlin/Java bindings found"
            ((errors++))
        fi
    else
        print_error "❌ Kotlin directory not found: $kotlin_dir"
        ((errors++))
    fi
    
    # Check JNI libraries
    local jni_libs_dir="$ANDROID_DIR/src/main/jniLibs"
    for target in $ANDROID_TARGETS; do
        local abi=$(get_abi_for_target "$target")
        local jni_lib="$jni_libs_dir/$abi/libmp_sdk_ffi.so"
        if [ -f "$jni_lib" ]; then
            print_status "✅ JNI library for $abi"
            for symbol in "${required_ffi_symbols[@]}"; do
                if strings "$jni_lib" | grep -q "$symbol"; then
                    print_status "✅ JNI symbol for $abi: $symbol"
                else
                    print_error "❌ Missing JNI symbol for $abi in $jni_lib: $symbol"
                    ((errors++))
                fi
            done
            if [ "$ANIMATION_RLOTTIE" = true ]; then
                if strings "$jni_lib" | grep -q "runtime_info_json" &&
                    [ -f "$jni_libs_dir/$abi/libc++_shared.so" ] &&
                    ! nm -D "$jni_lib" 2>/dev/null | grep -q " U lottie_animation_"; then
                    print_status "✅ Native TGS renderer for $abi: rlottie"
                else
                    print_error "❌ Native TGS renderer missing, unresolved, or missing libc++_shared.so in $jni_lib; rebuild with animation-rlottie"
                    ((errors++))
                fi
            fi
        else
            print_error "❌ Missing JNI library: $jni_lib"
            ((errors++))
        fi
        if [ "$FFMPEG_LINKED" = true ]; then
            for ffmpeg_lib in libavcodec.so libavformat.so libavutil.so libswresample.so libswscale.so; do
                local runtime_lib="$jni_libs_dir/$abi/$ffmpeg_lib"
                if [ -f "$runtime_lib" ]; then
                    print_status "✅ FFmpeg runtime library for $abi: $ffmpeg_lib"
                else
                    print_error "❌ Missing FFmpeg runtime library: $runtime_lib"
                    ((errors++))
                fi
            done
        fi
    done

    # Check AAR artifacts
    local aar_dir="$ANDROID_DIR/build/outputs/aar"
    local aar_count=0
    if [ -d "$aar_dir" ]; then
        aar_count=$(find "$aar_dir" -maxdepth 1 -type f -name "*.aar" | wc -l | tr -d ' ')
    fi
    if [ "$aar_count" -gt 0 ]; then
        print_status "✅ Android AAR artifacts: $aar_count"
    else
        print_error "❌ No Android AAR artifact found under: $aar_dir"
        ((errors++))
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
    echo -e "${BLUE}📋 Android Build Summary${NC}"
    echo -e "${BLUE}========================${NC}"
    echo -e "FFI Library: ${GREEN}libmp_sdk_ffi.so${NC}"
    echo -e "Architectures:"
    for target in $ANDROID_TARGETS; do
        local abi=$(get_abi_for_target "$target")
        echo -e "  • ${GREEN}$abi${NC} ($target)"
    done
    echo -e "Kotlin Package: ${GREEN}co.mp.sdk${NC}"
    echo -e "Min API Level: ${GREEN}$MIN_API_LEVEL${NC}"
    echo -e "Output Directories:"
    echo -e "  • Kotlin: ${GREEN}$ANDROID_DIR/src/main/kotlin${NC}"
    echo -e "  • JNI Libs: ${GREEN}$ANDROID_DIR/src/main/jniLibs${NC}"
    echo -e "  • AAR: ${GREEN}$ANDROID_DIR/build/outputs/aar${NC}"
    echo
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [OPTIONS]"
    echo
    echo "Options:"
    echo "  -h, --help     Show this help message"
    echo "  --clean        Clean build artifacts before building"
    echo "  --verify-only  Only verify existing build outputs"
    echo "  --all-abis     Build arm64-v8a, armeabi-v7a and x86_64"
    echo "  --no-copy      Skip copying JNI libraries"
    echo "  --ffmpeg-linked    Enable linked FFmpeg C API feature"
    echo "  --require-libvpx   Require libvpx-enabled FFmpeg bundle before building"
    echo "  --no-animation-rlottie Disable native rlottie TGS renderer"
    echo
    echo "Environment Variables:"
    echo "  MP_FFMPEG_ROOT FFmpeg bundle root (default: $FFMPEG_ROOT)"
    echo "  MP_SDK_LEGACY_CLIENT=true  Build the upstream integrated-client compatibility SDK"
    echo "  RLOTTIE_SOURCE_DIR  Local rlottie source checkout (default: $DEFAULT_RLOTTIE_SOURCE_DIR)"
    echo "  ANDROID_NDK_HOME    Path to Android NDK"
    echo "  ANDROID_NDK_ROOT    Alternative path to Android NDK"
    echo "  CARGO_BUILD_JOBS    Number of parallel build jobs"
    echo
}

# Parse command line arguments
CLEAN_BUILD=false
VERIFY_ONLY=false
NO_COPY=false
FFMPEG_LINKED=false
REQUIRE_LIBVPX=false
ANIMATION_RLOTTIE=false  # animation-rlottie feature removed in migration (Q15); flag kept for CLI compatibility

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
        --all-abis)
            ANDROID_TARGETS="aarch64-linux-android armv7-linux-androideabi x86_64-linux-android"
            shift
            ;;
        --no-copy)
            NO_COPY=true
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
        --no-animation-rlottie)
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
        rm -rf "$ANDROID_DIR/src/main/jniLibs"
    fi
    
    # Pre-build checks
    if ! command_exists jq; then
        print_error "jq is required to read the filtered UniFFI definition from Cargo output"
        exit 1
    fi
    FFI_PACKAGE_ID="$(cargo pkgid -p mp-sdk-ffi)" || exit 1
    verify_android_ndk || exit 1
    check_rlottie_bundle || exit 1
    check_ffmpeg_bundle || exit 1
    install_uniffi_bindgen || exit 1
    add_android_targets
    
    # Build process
    build_all_targets || exit 1
    generate_kotlin_bindings || exit 1
    
    if [ "$NO_COPY" != true ]; then
        copy_jni_libraries || exit 1
        sync_consumer_jni_libraries || exit 1
    fi

    package_android_aar || exit 1
    
    # Post-build verification
    verify_build_outputs || exit 1
    
    # Show summary
    print_build_summary
    
    print_status "🎉 Android build completed successfully!"
}

# Run main function
main "$@"
