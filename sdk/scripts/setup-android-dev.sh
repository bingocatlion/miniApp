#!/bin/bash
set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

# Configuration
ANDROID_SDK_VERSION="11076708"  # Latest command line tools
ANDROID_NDK_VERSION="26.3.11579264"  # Latest stable NDK
MIN_API_LEVEL=21
TARGET_API_LEVEL=34

echo -e "${BLUE}🤖 Android Development Environment Setup${NC}"
echo -e "${BLUE}=========================================${NC}"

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

# Function to check if a command exists
command_exists() {
    command -v "$1" >/dev/null 2>&1
}

# Function to detect OS
detect_os() {
    case "$(uname -s)" in
        Darwin*)
            echo "macos"
            ;;
        Linux*)
            echo "linux"
            ;;
        CYGWIN*|MINGW32*|MSYS*|MINGW*)
            echo "windows"
            ;;
        *)
            echo "unknown"
            ;;
    esac
}

# Function to get Android SDK directory
get_android_sdk_dir() {
    local os=$(detect_os)
    case "$os" in
        "macos")
            echo "$HOME/Library/Android/sdk"
            ;;
        "linux")
            echo "$HOME/Android/Sdk"
            ;;
        "windows")
            echo "$HOME/AppData/Local/Android/Sdk"
            ;;
        *)
            echo "$HOME/android-sdk"
            ;;
    esac
}

# Function to download and install Android SDK command line tools
install_android_sdk() {
    local os=$(detect_os)
    local sdk_dir=$(get_android_sdk_dir)
    
    print_status "Installing Android SDK to: $sdk_dir"
    
    # Create SDK directory
    mkdir -p "$sdk_dir"
    
    # Download command line tools
    local tools_url
    case "$os" in
        "macos")
            tools_url="https://dl.google.com/android/repository/commandlinetools-mac-${ANDROID_SDK_VERSION}_latest.zip"
            ;;
        "linux")
            tools_url="https://dl.google.com/android/repository/commandlinetools-linux-${ANDROID_SDK_VERSION}_latest.zip"
            ;;
        "windows")
            tools_url="https://dl.google.com/android/repository/commandlinetools-win-${ANDROID_SDK_VERSION}_latest.zip"
            ;;
        *)
            print_error "Unsupported OS: $os"
            return 1
            ;;
    esac
    
    print_status "Downloading Android SDK command line tools..."
    local temp_dir=$(mktemp -d)
    local zip_file="$temp_dir/commandlinetools.zip"
    
    if command_exists curl; then
        curl -L -o "$zip_file" "$tools_url"
    elif command_exists wget; then
        wget -O "$zip_file" "$tools_url"
    else
        print_error "Neither curl nor wget found. Please install one of them."
        return 1
    fi
    
    # Extract command line tools
    print_status "Extracting command line tools..."
    if command_exists unzip; then
        unzip -q "$zip_file" -d "$temp_dir"
        mkdir -p "$sdk_dir/cmdline-tools"
        mv "$temp_dir/cmdline-tools" "$sdk_dir/cmdline-tools/latest"
    else
        print_error "unzip command not found. Please install unzip."
        return 1
    fi
    
    # Clean up
    rm -rf "$temp_dir"
    
    print_status "✅ Android SDK command line tools installed"
}

# Function to install Android NDK
install_android_ndk() {
    local sdk_dir=$(get_android_sdk_dir)
    local sdkmanager="$sdk_dir/cmdline-tools/latest/bin/sdkmanager"
    
    if [ ! -f "$sdkmanager" ]; then
        print_error "Android SDK manager not found. Please install Android SDK first."
        return 1
    fi
    
    print_status "Installing Android NDK..."
    
    # Accept licenses
    yes | "$sdkmanager" --licenses >/dev/null 2>&1 || true
    
    # Install NDK
    "$sdkmanager" "ndk;$ANDROID_NDK_VERSION"
    
    # Install platform tools and build tools
    "$sdkmanager" "platform-tools"
    "$sdkmanager" "build-tools;34.0.0"
    "$sdkmanager" "platforms;android-$TARGET_API_LEVEL"
    "$sdkmanager" "platforms;android-$MIN_API_LEVEL"
    
    print_status "✅ Android NDK installed"
}

# Function to set up environment variables
setup_environment() {
    local sdk_dir=$(get_android_sdk_dir)
    local ndk_dir="$sdk_dir/ndk/$ANDROID_NDK_VERSION"
    
    print_status "Setting up environment variables..."
    
    # Create environment setup script
    local env_script="$HOME/.android_env"
    cat > "$env_script" << EOF
# Android SDK and NDK environment variables
export ANDROID_HOME="$sdk_dir"
export ANDROID_SDK_ROOT="$sdk_dir"
export ANDROID_NDK_HOME="$ndk_dir"
export ANDROID_NDK_ROOT="$ndk_dir"

# Add Android tools to PATH
export PATH="\$ANDROID_HOME/cmdline-tools/latest/bin:\$PATH"
export PATH="\$ANDROID_HOME/platform-tools:\$PATH"
export PATH="\$ANDROID_HOME/build-tools/34.0.0:\$PATH"
export PATH="\$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64/bin:\$PATH"
EOF
    
    # Source the environment
    source "$env_script"
    
    print_status "Environment variables set up in: $env_script"
    print_status "Add 'source $env_script' to your shell profile (.bashrc, .zshrc, etc.)"
}

# Function to install Rust Android targets
install_rust_targets() {
    print_status "Installing Rust Android targets..."
    
    local targets=(
        "aarch64-linux-android"
        "armv7-linux-androideabi"
        "x86_64-linux-android"
        "i686-linux-android"
    )
    
    for target in "${targets[@]}"; do
        print_status "Adding target: $target"
        rustup target add "$target"
    done
    
    print_status "✅ Rust Android targets installed"
}

# Function to install cargo-ndk
install_cargo_ndk() {
    if ! command_exists cargo-ndk; then
        print_status "Installing cargo-ndk..."
        cargo install cargo-ndk
    else
        print_status "cargo-ndk is already installed"
    fi
}

# Function to verify installation
verify_installation() {
    print_status "Verifying Android development environment..."
    
    local errors=0
    local sdk_dir=$(get_android_sdk_dir)
    local ndk_dir="$sdk_dir/ndk/$ANDROID_NDK_VERSION"
    
    # Check SDK
    if [ -d "$sdk_dir" ]; then
        print_status "✅ Android SDK found at: $sdk_dir"
    else
        print_error "❌ Android SDK not found"
        ((errors++))
    fi
    
    # Check NDK
    if [ -d "$ndk_dir" ]; then
        print_status "✅ Android NDK found at: $ndk_dir"
    else
        print_error "❌ Android NDK not found"
        ((errors++))
    fi
    
    # Check command line tools
    local sdkmanager="$sdk_dir/cmdline-tools/latest/bin/sdkmanager"
    if [ -f "$sdkmanager" ]; then
        print_status "✅ Android SDK manager found"
    else
        print_error "❌ Android SDK manager not found"
        ((errors++))
    fi
    
    # Check Rust targets
    local missing_targets=()
    local targets=(
        "aarch64-linux-android"
        "armv7-linux-androideabi"
        "x86_64-linux-android"
        "i686-linux-android"
    )
    
    for target in "${targets[@]}"; do
        if rustup target list --installed | grep -q "$target"; then
            print_status "✅ Rust target: $target"
        else
            print_error "❌ Missing Rust target: $target"
            missing_targets+=("$target")
            ((errors++))
        fi
    done
    
    # Check cargo-ndk
    if command_exists cargo-ndk; then
        print_status "✅ cargo-ndk installed"
    else
        print_error "❌ cargo-ndk not found"
        ((errors++))
    fi
    
    if [ $errors -eq 0 ]; then
        print_status "🎉 Android development environment is ready!"
        return 0
    else
        print_error "❌ Setup incomplete with $errors errors"
        return 1
    fi
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [OPTIONS]"
    echo
    echo "Options:"
    echo "  -h, --help          Show this help message"
    echo "  --sdk-only          Install only Android SDK (skip NDK)"
    echo "  --ndk-only          Install only Android NDK (requires SDK)"
    echo "  --rust-only         Install only Rust components"
    echo "  --verify-only       Only verify existing installation"
    echo "  --force             Force reinstallation even if components exist"
    echo
    echo "Environment Variables:"
    echo "  ANDROID_SDK_VERSION    Android SDK version (default: $ANDROID_SDK_VERSION)"
    echo "  ANDROID_NDK_VERSION    Android NDK version (default: $ANDROID_NDK_VERSION)"
    echo
}

# Parse command line arguments
SDK_ONLY=false
NDK_ONLY=false
RUST_ONLY=false
VERIFY_ONLY=false
FORCE=false

while [[ $# -gt 0 ]]; do
    case $1 in
        -h|--help)
            show_usage
            exit 0
            ;;
        --sdk-only)
            SDK_ONLY=true
            shift
            ;;
        --ndk-only)
            NDK_ONLY=true
            shift
            ;;
        --rust-only)
            RUST_ONLY=true
            shift
            ;;
        --verify-only)
            VERIFY_ONLY=true
            shift
            ;;
        --force)
            FORCE=true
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
    local os=$(detect_os)
    print_status "Detected OS: $os"
    
    if [ "$VERIFY_ONLY" = true ]; then
        verify_installation
        exit $?
    fi
    
    # Check prerequisites
    if ! command_exists rustup; then
        print_error "Rust is not installed. Please install Rust first: https://rustup.rs/"
        exit 1
    fi
    
    if [ "$RUST_ONLY" = true ]; then
        install_rust_targets
        install_cargo_ndk
        verify_installation
        exit $?
    fi
    
    local sdk_dir=$(get_android_sdk_dir)
    
    # Install Android SDK
    if [ "$NDK_ONLY" != true ]; then
        if [ "$FORCE" = true ] || [ ! -d "$sdk_dir/cmdline-tools" ]; then
            install_android_sdk
        else
            print_status "Android SDK already exists. Use --force to reinstall."
        fi
    fi
    
    # Install Android NDK
    if [ "$SDK_ONLY" != true ]; then
        if [ "$FORCE" = true ] || [ ! -d "$sdk_dir/ndk" ]; then
            install_android_ndk
        else
            print_status "Android NDK already exists. Use --force to reinstall."
        fi
    fi
    
    # Set up environment
    setup_environment
    
    # Install Rust components
    install_rust_targets
    install_cargo_ndk
    
    # Verify installation
    verify_installation
    
    echo
    echo -e "${BLUE}📋 Setup Summary${NC}"
    echo -e "${BLUE}================${NC}"
    echo -e "Android SDK: ${GREEN}$sdk_dir${NC}"
    echo -e "Android NDK: ${GREEN}$sdk_dir/ndk/$ANDROID_NDK_VERSION${NC}"
    echo -e "Min API Level: ${GREEN}$MIN_API_LEVEL${NC}"
    echo -e "Target API Level: ${GREEN}$TARGET_API_LEVEL${NC}"
    echo
    echo -e "${YELLOW}Next steps:${NC}"
    echo -e "1. Add 'source $HOME/.android_env' to your shell profile"
    echo -e "2. Restart your terminal or run: source $HOME/.android_env"
    echo -e "3. Run: ./scripts/build-android.sh"
    echo
}

# Run main function
main "$@"