#!/bin/bash

# Owl SDK Build Configuration
# This file contains shared configuration and utility functions for all build scripts

# Colors for output
export RED='\033[0;31m'
export GREEN='\033[0;32m'
export YELLOW='\033[1;33m'
export BLUE='\033[0;34m'
export CYAN='\033[0;36m'
export BOLD='\033[1m'
export NC='\033[0m' # No Color

# Build configuration
export MP_SDK_VERSION="0.1.0"
export MP_SDK_NAME="Owl SDK"

# Default build settings
export DEFAULT_CARGO_BUILD_JOBS=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
export DEFAULT_MIN_ANDROID_API=21
export DEFAULT_MIN_IOS_VERSION="12.0"
export DEFAULT_MIN_WATCHOS_VERSION="5.0"
export DEFAULT_MIN_TVOS_VERSION="12.0"

# Platform detection
detect_platform() {
    local os=$(uname -s)
    local arch=$(uname -m)
    
    case "$os" in
        Linux*)
            case "$arch" in
                x86_64) echo "linux-x64" ;;
                aarch64|arm64) echo "linux-arm64" ;;
                *) echo "linux-unknown" ;;
            esac
            ;;
        Darwin*)
            case "$arch" in
                x86_64) echo "macos-x64" ;;
                arm64) echo "macos-arm64" ;;
                *) echo "macos-unknown" ;;
            esac
            ;;
        CYGWIN*|MINGW*|MSYS*)
            case "$arch" in
                x86_64) echo "windows-x64" ;;
                *) echo "windows-unknown" ;;
            esac
            ;;
        *)
            echo "unknown"
            ;;
    esac
}

# Utility functions
print_status() {
    echo -e "${GREEN}[INFO]${NC} $1"
}

print_warning() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

print_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

print_section() {
    echo
    echo -e "${BOLD}${CYAN}$1${NC}"
    echo -e "${CYAN}$(printf '=%.0s' $(seq 1 ${#1}))${NC}"
}

# Time utilities
get_timestamp() {
    date +%s
}

format_duration() {
    local duration=$1
    local minutes=$((duration / 60))
    local seconds=$((duration % 60))
    
    if [ $minutes -gt 0 ]; then
        echo "${minutes}m ${seconds}s"
    else
        echo "${seconds}s"
    fi
}

# File size utilities
format_file_size() {
    local size=$1
    local size_kb=$((size / 1024))
    local size_mb=$((size_kb / 1024))
    local size_gb=$((size_mb / 1024))
    
    if [ $size_gb -gt 0 ]; then
        echo "${size_gb} GB"
    elif [ $size_mb -gt 0 ]; then
        echo "${size_mb} MB"
    elif [ $size_kb -gt 0 ]; then
        echo "${size_kb} KB"
    else
        echo "${size} bytes"
    fi
}

# Tool checking utilities
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

check_rust_toolchain() {
    if ! command_exists cargo || ! command_exists rustc; then
        print_error "Rust toolchain not found. Please install Rust from https://rustup.rs/"
        return 1
    fi
    
    local rust_version=$(rustc --version)
    print_status "Rust toolchain: $rust_version"
    return 0
}

# Environment setup
setup_build_environment() {
    local production=${1:-false}
    
    # Set build parallelism
    if [ -z "$CARGO_BUILD_JOBS" ]; then
        export CARGO_BUILD_JOBS="$DEFAULT_CARGO_BUILD_JOBS"
    fi
    
    # Set production optimizations
    if [ "$production" = true ]; then
        export CARGO_PROFILE_RELEASE_LTO=true
        export CARGO_PROFILE_RELEASE_OPT_LEVEL=3
        export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
        export CARGO_PROFILE_RELEASE_PANIC=abort
        export CARGO_PROFILE_RELEASE_STRIP=symbols
        print_status "Production build environment configured"
    else
        print_status "Development build environment configured"
    fi
    
    print_status "Build jobs: $CARGO_BUILD_JOBS"
}

# Android utilities
setup_android_environment() {
    # Auto-detect Android NDK if not set
    if [ -z "$ANDROID_NDK_HOME" ] && [ -z "$ANDROID_NDK_ROOT" ]; then
        local common_ndk_paths=(
            "$HOME/Library/Android/sdk/ndk"
            "$HOME/Android/Sdk/ndk"
            "$HOME/AppData/Local/Android/Sdk/ndk"
            "/opt/android-ndk"
            "/usr/local/android-ndk"
        )
        
        for ndk_base in "${common_ndk_paths[@]}"; do
            if [ -d "$ndk_base" ]; then
                local latest_ndk=$(find "$ndk_base" -maxdepth 1 -type d -name "*.*.*" | sort -V | tail -1)
                if [ -n "$latest_ndk" ] && [ -d "$latest_ndk" ]; then
                    export ANDROID_NDK_HOME="$latest_ndk"
                    export ANDROID_NDK_ROOT="$latest_ndk"
                    print_status "Auto-detected Android NDK: $latest_ndk"
                    break
                fi
            fi
        done
    fi
    
    # Check if cargo-ndk is available
    if ! command_exists cargo-ndk; then
        print_warning "cargo-ndk not found. Install with: cargo install cargo-ndk"
        return 1
    fi
    
    return 0
}

# iOS utilities
setup_ios_environment() {
    # Check if we're on macOS
    if [[ "$OSTYPE" != "darwin"* ]]; then
        print_warning "iOS builds are only supported on macOS"
        return 1
    fi
    
    # Check Xcode
    if ! command_exists xcodebuild; then
        print_error "Xcode command line tools not found"
        return 1
    fi
    
    # Set deployment targets
    export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-$DEFAULT_MIN_IOS_VERSION}"
    export WATCHOS_DEPLOYMENT_TARGET="${WATCHOS_DEPLOYMENT_TARGET:-$DEFAULT_MIN_WATCHOS_VERSION}"
    export TVOS_DEPLOYMENT_TARGET="${TVOS_DEPLOYMENT_TARGET:-$DEFAULT_MIN_TVOS_VERSION}"
    
    print_status "iOS deployment target: $IPHONEOS_DEPLOYMENT_TARGET"
    return 0
}

# WASM utilities
setup_wasm_environment() {
    local script_dir
    script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

    if [ -f "$script_dir/setup-wasm-toolchain.sh" ]; then
        # shellcheck source=/dev/null
        source "$script_dir/setup-wasm-toolchain.sh"
        if ! setup_wasm_toolchain; then
            return 1
        fi
    fi

    # Check if wasm-pack is available
    if ! command_exists wasm-pack; then
        print_warning "wasm-pack not found. Install from: https://rustwasm.github.io/wasm-pack/"
        return 1
    fi
    
    # Add WASM target
    rustup target add wasm32-unknown-unknown
    
    return 0
}

# Dart utilities
setup_dart_environment() {
    # Check Dart SDK
    if ! command_exists dart; then
        print_warning "Dart SDK not found. Install from: https://dart.dev/get-dart"
        return 1
    fi
    
    # Check Flutter (optional)
    if command_exists flutter; then
        local flutter_version=$(flutter --version | head -n 1)
        print_status "Flutter: $flutter_version"
    else
        print_warning "Flutter not found (optional for Dart FFI)"
    fi
    
    # Check ffigen
    if ! dart pub global list | grep -q "ffigen"; then
        print_status "Installing ffigen..."
        dart pub global activate ffigen
    fi
    
    return 0
}

# Validation utilities
validate_file() {
    local file_path=$1
    local description=$2
    
    if [ -f "$file_path" ]; then
        local size=$(stat -f%z "$file_path" 2>/dev/null || stat -c%s "$file_path" 2>/dev/null)
        print_status "✅ $description: $(format_file_size $size)"
        return 0
    else
        print_error "❌ $description missing: $file_path"
        return 1
    fi
}

validate_directory() {
    local dir_path=$1
    local description=$2
    local file_pattern=${3:-"*"}
    
    if [ -d "$dir_path" ]; then
        local file_count=$(find "$dir_path" -name "$file_pattern" -type f | wc -l)
        if [ $file_count -gt 0 ]; then
            print_status "✅ $description: $file_count files"
        else
            print_warning "⚠️  $description: empty directory"
        fi
        return 0
    else
        print_error "❌ $description missing: $dir_path"
        return 1
    fi
}

# Error handling
handle_build_error() {
    local component=$1
    local error_msg=$2
    local log_file=${3:-""}
    
    print_error "Build failed for $component: $error_msg"
    
    if [ -n "$log_file" ] && [ -f "$log_file" ]; then
        print_error "Last 10 lines of build log:"
        tail -n 10 "$log_file" | sed 's/^/  /'
    fi
    
    return 1
}

# Success reporting
report_build_success() {
    local component=$1
    local duration=$2
    local artifacts=${3:-""}
    
    print_status "✅ $component built successfully in $(format_duration $duration)"
    
    if [ -n "$artifacts" ]; then
        print_status "Artifacts: $artifacts"
    fi
}

# Export all functions for use in other scripts
export -f detect_platform
export -f print_status print_warning print_error print_section
export -f get_timestamp format_duration format_file_size
export -f command_exists check_rust_toolchain
export -f setup_build_environment
export -f setup_android_environment setup_ios_environment
export -f setup_wasm_environment setup_dart_environment
export -f validate_file validate_directory
export -f handle_build_error report_build_success
