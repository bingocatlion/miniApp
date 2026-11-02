#!/bin/bash
set -e

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
BOLD='\033[1m'
NC='\033[0m' # No Color

# Script configuration
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"
FFI_DIR="$WORKSPACE_DIR/bindings-ffi"

# Supported languages
SUPPORTED_LANGUAGES=("kotlin" "swift" "dart" "python" "ruby")
BINDGEN_BIN=""

echo -e "${BOLD}${BLUE}🔧 Owl SDK - Bindings Generation Script${NC}"
echo -e "${BLUE}===========================================${NC}"
echo -e "Generating language bindings for Owl SDK"
echo -e "Workspace: ${CYAN}$WORKSPACE_DIR${NC}"
echo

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

print_section() {
    echo
    echo -e "${BOLD}${CYAN}$1${NC}"
    echo -e "${CYAN}$(printf '=%.0s' $(seq 1 ${#1}))${NC}"
}

# Function to check if uniffi-bindgen is available
check_uniffi_bindgen() {
    cd "$FFI_DIR"

    local candidate_bins=(
        "$WORKSPACE_DIR/target/release/uniffi-bindgen"
        "$FFI_DIR/target/release/uniffi-bindgen"
    )

    for candidate in "${candidate_bins[@]}"; do
        if [ -x "$candidate" ]; then
            BINDGEN_BIN="$candidate"
            print_status "✅ Using prebuilt uniffi-bindgen: $BINDGEN_BIN"
            return 0
        fi
    done

    print_status "Building uniffi-bindgen (release)..."
    if cargo build --release --bin uniffi-bindgen >/dev/null 2>&1; then
        BINDGEN_BIN="$WORKSPACE_DIR/target/release/uniffi-bindgen"
        if [ ! -x "$BINDGEN_BIN" ]; then
            BINDGEN_BIN="$FFI_DIR/target/release/uniffi-bindgen"
        fi
    fi

    if [ -z "$BINDGEN_BIN" ] || [ ! -x "$BINDGEN_BIN" ]; then
        print_error "uniffi-bindgen not available in FFI project"
        print_error "Make sure the bindings-ffi project is properly configured"
        return 1
    fi

    print_status "✅ uniffi-bindgen is available: $BINDGEN_BIN"
}

run_bindgen() {
    if [ -z "$BINDGEN_BIN" ] || [ ! -x "$BINDGEN_BIN" ]; then
        print_error "uniffi-bindgen binary not ready"
        return 1
    fi
    "$BINDGEN_BIN" "$@"
}

# Function to find the best library for binding generation
find_library_for_bindings() {
    local host_os
    host_os="$(uname -s)"
    local target_preference
    case "$host_os" in
        Darwin)
            target_preference=(
                "aarch64-apple-darwin"
                "x86_64-apple-darwin"
                "x86_64-unknown-linux-gnu"
                "aarch64-unknown-linux-gnu"
                "x86_64-pc-windows-msvc"
                "aarch64-linux-android"
                "aarch64-apple-ios"
            )
            ;;
        Linux)
            target_preference=(
                "x86_64-unknown-linux-gnu"
                "aarch64-unknown-linux-gnu"
                "x86_64-apple-darwin"
                "aarch64-apple-darwin"
                "x86_64-pc-windows-msvc"
                "aarch64-linux-android"
                "aarch64-apple-ios"
            )
            ;;
        *)
            target_preference=(
                "x86_64-unknown-linux-gnu"
                "aarch64-unknown-linux-gnu"
                "x86_64-apple-darwin"
                "aarch64-apple-darwin"
                "x86_64-pc-windows-msvc"
                "aarch64-linux-android"
                "aarch64-apple-ios"
            )
            ;;
    esac
    local target_roots=(
        "$FFI_DIR/target"
        "$WORKSPACE_DIR/target"
    )
    
    # Try top-level release artifacts first (typically host-loadable).
    for root in "${target_roots[@]}"; do
        for ext in "so" "dylib" "a" "dll"; do
            local lib_path="$root/release/libmp_sdk_ffi.$ext"
            if [ -f "$lib_path" ]; then
                echo "$lib_path"
                return 0
            fi
        done
    done

    # Try target-scoped release builds next.
    for target in "${target_preference[@]}"; do
        for root in "${target_roots[@]}"; do
            for ext in "so" "dylib" "a" "dll"; do
                local lib_path="$root/$target/release/libmp_sdk_ffi.$ext"
                if [ -f "$lib_path" ]; then
                    echo "$lib_path"
                    return 0
                fi
            done
        done
    done
    
    # Try debug builds as fallback
    for target in "${target_preference[@]}"; do
        for root in "${target_roots[@]}"; do
            for ext in "so" "dylib" "a" "dll"; do
                local lib_path="$root/$target/debug/libmp_sdk_ffi.$ext"
                if [ -f "$lib_path" ]; then
                    echo "$lib_path"
                    return 0
                fi
            done
        done
    done

    # Try top-level debug artifacts as final fallback
    for root in "${target_roots[@]}"; do
        for ext in "so" "dylib" "a" "dll"; do
            local lib_path="$root/debug/libmp_sdk_ffi.$ext"
            if [ -f "$lib_path" ]; then
                echo "$lib_path"
                return 0
            fi
        done
    done
    
    return 1
}

# Function to generate Kotlin bindings
generate_kotlin_bindings() {
    print_section "Generating Kotlin Bindings"
    
    local output_dir="$WORKSPACE_DIR/platforms/android/src/main/kotlin"
    mkdir -p "$output_dir"
    
    local lib_path=$(find_library_for_bindings)
    if [ -z "$lib_path" ]; then
        print_error "No suitable library found for Kotlin binding generation"
        print_error "Please build the FFI library first: cd bindings-ffi && cargo build --release"
        return 1
    fi
    
    print_status "Using library: $lib_path"
    print_status "Output directory: $output_dir"
    
    cd "$FFI_DIR"
    
    if run_bindgen generate \
        --library "$lib_path" \
        --language kotlin \
        --out-dir "$output_dir"; then
        
        print_status "✅ Kotlin bindings generated successfully"
        
        # List generated files
        local kt_files=$(find "$output_dir" -name "*.kt" | wc -l)
        print_status "Generated $kt_files Kotlin files"
        
        if [ $kt_files -gt 0 ]; then
            print_status "Generated files:"
            find "$output_dir" -name "*.kt" -exec basename {} \; | sed 's/^/  • /'
        fi
        
        return 0
    else
        print_error "❌ Failed to generate Kotlin bindings"
        return 1
    fi
}

# Function to generate Swift bindings
generate_swift_bindings() {
    print_section "Generating Swift Bindings"
    
    local output_dir="$WORKSPACE_DIR/platforms/ios/Sources/MpSdk"
    mkdir -p "$output_dir"
    
    local lib_path=$(find_library_for_bindings)
    if [ -z "$lib_path" ]; then
        print_error "No suitable library found for Swift binding generation"
        print_error "Please build the FFI library first: cd bindings-ffi && cargo build --release"
        return 1
    fi
    
    print_status "Using library: $lib_path"
    print_status "Output directory: $output_dir"
    
    cd "$FFI_DIR"
    
    if run_bindgen generate \
        --library "$lib_path" \
        --language swift \
        --out-dir "$output_dir"; then
        
        print_status "✅ Swift bindings generated successfully"
        
        # List generated files
        local swift_files=$(find "$output_dir" -name "*.swift" | wc -l)
        local header_files=$(find "$output_dir" -name "*.h" | wc -l)
        local modulemap_files=$(find "$output_dir" -name "*.modulemap" | wc -l)
        
        print_status "Generated $swift_files Swift files, $header_files headers, $modulemap_files module maps"
        
        if [ $swift_files -gt 0 ]; then
            print_status "Generated Swift files:"
            find "$output_dir" -name "*.swift" -exec basename {} \; | sed 's/^/  • /'
        fi
        
        if [ $header_files -gt 0 ]; then
            print_status "Generated header files:"
            find "$output_dir" -name "*.h" -exec basename {} \; | sed 's/^/  • /'
        fi
        
        return 0
    else
        print_error "❌ Failed to generate Swift bindings"
        return 1
    fi
}

# Function to generate Dart bindings (C header for FFI)
generate_dart_bindings() {
    print_section "Generating Dart FFI Bindings"

    local dart_build_script="$SCRIPT_DIR/build-dart.sh"
    if [ ! -x "$dart_build_script" ]; then
        print_error "Dart build script not found or not executable: $dart_build_script"
        return 1
    fi

    print_status "Using Dart build script: $dart_build_script"
    if "$dart_build_script" --current-only --no-copy; then
        print_status "✅ Dart FFI bindings generated successfully"
        return 0
    else
        print_error "❌ Failed to generate Dart bindings"
        return 1
    fi
}

# Function to generate Python bindings
generate_python_bindings() {
    print_section "Generating Python Bindings"
    
    local output_dir="$WORKSPACE_DIR/bindings-python"
    mkdir -p "$output_dir"
    
    local lib_path=$(find_library_for_bindings)
    if [ -z "$lib_path" ]; then
        print_error "No suitable library found for Python binding generation"
        print_error "Please build the FFI library first: cd bindings-ffi && cargo build --release"
        return 1
    fi
    
    print_status "Using library: $lib_path"
    print_status "Output directory: $output_dir"
    
    cd "$FFI_DIR"
    
    if run_bindgen generate \
        --library "$lib_path" \
        --language python \
        --out-dir "$output_dir"; then
        
        print_status "✅ Python bindings generated successfully"
        
        # List generated files
        local py_files=$(find "$output_dir" -name "*.py" | wc -l)
        print_status "Generated $py_files Python files"
        
        if [ $py_files -gt 0 ]; then
            print_status "Generated files:"
            find "$output_dir" -name "*.py" -exec basename {} \; | sed 's/^/  • /'
        fi
        
        return 0
    else
        print_error "❌ Failed to generate Python bindings"
        return 1
    fi
}

# Function to generate Ruby bindings
generate_ruby_bindings() {
    print_section "Generating Ruby Bindings"
    
    local output_dir="$WORKSPACE_DIR/bindings-ruby"
    mkdir -p "$output_dir"
    
    local lib_path=$(find_library_for_bindings)
    if [ -z "$lib_path" ]; then
        print_error "No suitable library found for Ruby binding generation"
        print_error "Please build the FFI library first: cd bindings-ffi && cargo build --release"
        return 1
    fi
    
    print_status "Using library: $lib_path"
    print_status "Output directory: $output_dir"
    
    cd "$FFI_DIR"
    
    if run_bindgen generate \
        --library "$lib_path" \
        --language ruby \
        --out-dir "$output_dir"; then
        
        print_status "✅ Ruby bindings generated successfully"
        
        # List generated files
        local rb_files=$(find "$output_dir" -name "*.rb" | wc -l)
        print_status "Generated $rb_files Ruby files"
        
        if [ $rb_files -gt 0 ]; then
            print_status "Generated files:"
            find "$output_dir" -name "*.rb" -exec basename {} \; | sed 's/^/  • /'
        fi
        
        return 0
    else
        print_error "❌ Failed to generate Ruby bindings"
        return 1
    fi
}

# Function to generate all bindings
generate_all_bindings() {
    print_section "Generating All Supported Bindings"
    
    local failed_languages=()
    local successful_languages=()
    
    # Generate Kotlin bindings
    if generate_kotlin_bindings; then
        successful_languages+=("Kotlin")
    else
        failed_languages+=("Kotlin")
    fi
    
    # Generate Swift bindings
    if generate_swift_bindings; then
        successful_languages+=("Swift")
    else
        failed_languages+=("Swift")
    fi
    
    # Generate Dart bindings
    if generate_dart_bindings; then
        successful_languages+=("Dart")
    else
        failed_languages+=("Dart")
    fi
    
    # Generate Python bindings (optional)
    if [ "$INCLUDE_OPTIONAL" = true ]; then
        if generate_python_bindings; then
            successful_languages+=("Python")
        else
            failed_languages+=("Python")
        fi
        
        if generate_ruby_bindings; then
            successful_languages+=("Ruby")
        else
            failed_languages+=("Ruby")
        fi
    fi
    
    # Print summary
    print_section "Generation Summary"
    
    if [ ${#successful_languages[@]} -gt 0 ]; then
        print_status "✅ Successfully generated bindings for: ${successful_languages[*]}"
    fi
    
    if [ ${#failed_languages[@]} -gt 0 ]; then
        print_error "❌ Failed to generate bindings for: ${failed_languages[*]}"
        return 1
    fi
    
    print_status "🎉 All requested bindings generated successfully!"
    return 0
}

# Function to list available libraries
list_available_libraries() {
    print_section "Available Libraries"
    
    local found_libs=0
    
    for target_dir in "$FFI_DIR/target"/*; do
        if [ -d "$target_dir" ]; then
            local target=$(basename "$target_dir")
            
            for build_type in "release" "debug"; do
                local build_dir="$target_dir/$build_type"
                if [ -d "$build_dir" ]; then
                    for ext in "so" "dylib" "a" "dll"; do
                        local lib_path="$build_dir/libmp_sdk_ffi.$ext"
                        if [ -f "$lib_path" ]; then
                            local size=$(stat -f%z "$lib_path" 2>/dev/null || stat -c%s "$lib_path" 2>/dev/null)
                            print_status "📦 $target ($build_type): $(basename "$lib_path") (${size} bytes)"
                            found_libs=$((found_libs + 1))
                        fi
                    done
                fi
            done
        fi
    done
    
    if [ $found_libs -eq 0 ]; then
        print_warning "No built libraries found. Please build the FFI library first:"
        print_warning "  cd bindings-ffi && cargo build --release"
    else
        print_status "Found $found_libs libraries"
    fi
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [LANGUAGE] [OPTIONS]"
    echo
    echo "Generate language bindings for Owl SDK using UniFFI."
    echo
    echo "Languages:"
    echo "  kotlin               Generate Kotlin bindings"
    echo "  swift                Generate Swift bindings"
    echo "  dart                 Generate Dart FFI bindings"
    echo "  python               Generate Python bindings"
    echo "  ruby                 Generate Ruby bindings"
    echo "  all                  Generate all supported bindings (default)"
    echo
    echo "Options:"
    echo "  -h, --help           Show this help message"
    echo "  --list-libs          List available built libraries"
    echo "  --include-optional   Include optional languages (Python, Ruby)"
    echo "  --force              Force regeneration even if files exist"
    echo "  --dry-run            Show what would be generated without doing it"
    echo
    echo "Examples:"
    echo "  $0                   Generate all core bindings (Kotlin, Swift, Dart)"
    echo "  $0 kotlin            Generate only Kotlin bindings"
    echo "  $0 all --include-optional  Generate all bindings including Python/Ruby"
    echo "  $0 --list-libs       List available libraries for binding generation"
    echo
    echo "Prerequisites:"
    echo "  • Build the FFI library first: cd bindings-ffi && cargo build --release"
    echo "  • For Dart: Install ffigen with 'dart pub global activate ffigen'"
    echo
}

# Parse command line arguments
LANGUAGE=""
INCLUDE_OPTIONAL=false
FORCE_REGENERATION=false
DRY_RUN=false
LIST_LIBS=false

while [[ $# -gt 0 ]]; do
    case $1 in
        -h|--help)
            show_usage
            exit 0
            ;;
        --list-libs)
            LIST_LIBS=true
            shift
            ;;
        --include-optional)
            INCLUDE_OPTIONAL=true
            shift
            ;;
        --force)
            FORCE_REGENERATION=true
            shift
            ;;
        --dry-run)
            DRY_RUN=true
            shift
            ;;
        kotlin|swift|dart|python|ruby|all)
            if [ -z "$LANGUAGE" ]; then
                LANGUAGE=$1
            else
                print_error "Multiple languages specified. Use 'all' to generate all bindings."
                exit 1
            fi
            shift
            ;;
        *)
            print_error "Unknown option: $1"
            show_usage
            exit 1
            ;;
    esac
done

# Default to 'all' if no language specified
if [ -z "$LANGUAGE" ]; then
    LANGUAGE="all"
fi

# Main execution
main() {
    # Change to workspace directory
    cd "$WORKSPACE_DIR"
    
    # List libraries mode
    if [ "$LIST_LIBS" = true ]; then
        list_available_libraries
        exit 0
    fi
    
    # Check prerequisites
    if ! check_uniffi_bindgen; then
        exit 1
    fi
    
    # Dry run mode
    if [ "$DRY_RUN" = true ]; then
        print_section "Dry Run Mode"
        print_status "Would generate bindings for: $LANGUAGE"
        if [ "$INCLUDE_OPTIONAL" = true ]; then
            print_status "Would include optional languages: Python, Ruby"
        fi
        
        local lib_path=$(find_library_for_bindings)
        if [ -n "$lib_path" ]; then
            print_status "Would use library: $lib_path"
        else
            print_error "No suitable library found"
            exit 1
        fi
        
        exit 0
    fi
    
    # Generate bindings based on language selection
    case "$LANGUAGE" in
        "kotlin")
            generate_kotlin_bindings
            ;;
        "swift")
            generate_swift_bindings
            ;;
        "dart")
            generate_dart_bindings
            ;;
        "python")
            generate_python_bindings
            ;;
        "ruby")
            generate_ruby_bindings
            ;;
        "all")
            generate_all_bindings
            ;;
        *)
            print_error "Unsupported language: $LANGUAGE"
            print_error "Supported languages: ${SUPPORTED_LANGUAGES[*]}"
            exit 1
            ;;
    esac
    
    local exit_code=$?
    
    if [ $exit_code -eq 0 ]; then
        echo
        print_status "🎉 Binding generation completed successfully!"
        echo
        print_status "Next steps:"
        print_status "  • Review the generated bindings"
        print_status "  • Test the bindings with sample code"
        print_status "  • Integrate into platform-specific projects"
    else
        echo
        print_error "❌ Binding generation failed"
        print_error "Check the error messages above for details"
    fi
    
    exit $exit_code
}

# Run main function
main "$@"
