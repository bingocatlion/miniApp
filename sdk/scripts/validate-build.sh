#!/bin/bash
set +e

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
WASM_GZIP_MAX_BYTES="${WASM_GZIP_MAX_BYTES:-2097152}"

echo -e "${BOLD}${BLUE}🔍 Owl SDK - Build Validation${NC}"
echo -e "${BLUE}=================================${NC}"
echo -e "Validating build artifacts and verifying functionality"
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

format_bytes() {
    local bytes="$1"
    local kib=$((bytes / 1024))
    local mib=$((bytes / 1024 / 1024))

    if [ "$mib" -gt 0 ]; then
        echo "${bytes} bytes (${mib} MiB, ${kib} KiB)"
    else
        echo "${bytes} bytes (${kib} KiB)"
    fi
}

# Global validation counters
TOTAL_CHECKS=0
PASSED_CHECKS=0
FAILED_CHECKS=0
WARNING_CHECKS=0
IM_SYNC_EXTERNAL_EVIDENCE_STATUS="not_checked"

# Function to record validation result
record_check() {
    local status=$1
    local message=$2
    
    ((TOTAL_CHECKS++))
    
    case "$status" in
        "pass")
            print_status "✅ $message"
            ((PASSED_CHECKS++))
            ;;
        "fail")
            print_error "❌ $message"
            ((FAILED_CHECKS++))
            ;;
        "warn")
            print_warning "⚠️  $message"
            ((WARNING_CHECKS++))
            ;;
    esac
}

# Function to check file exists and get size
check_file() {
    local file_path=$1
    local description=$2
    
    if [ -f "$file_path" ]; then
        local size=$(stat -f%z "$file_path" 2>/dev/null || stat -c%s "$file_path" 2>/dev/null)
        local size_mb=$((size / 1024 / 1024))
        local size_kb=$((size / 1024))
        
        if [ $size_mb -gt 0 ]; then
            record_check "pass" "$description exists (${size_mb} MB)"
        else
            record_check "pass" "$description exists (${size_kb} KB)"
        fi
        return 0
    else
        record_check "fail" "$description missing: $file_path"
        return 1
    fi
}

check_shell_syntax() {
    local script_path=$1
    local description=$2

    if [ ! -f "$script_path" ]; then
        record_check "fail" "$description missing: $script_path"
        return 1
    fi

    if bash -n "$script_path" >/dev/null 2>&1; then
        record_check "pass" "$description syntax is valid"
        return 0
    else
        record_check "fail" "$description has shell syntax errors"
        return 1
    fi
}

check_im_sync_closure_status() {
    local expected_status="$1"
    local description="$2"
    shift 2

    local output
    local exit_code
    output="$(TMPDIR="${TMPDIR:-/Volumes/CodeMain/tmp}" bash "../scripts/check-im-sync-closure-status.sh" "$@" 2>&1)"
    exit_code=$?

    if [ $exit_code -eq 0 ] && printf '%s\n' "$output" | grep -Fxq "[INFO] IM sync closure status: $expected_status"; then
        record_check "pass" "$description"
        return 0
    fi

    record_check "fail" "$description (expected status: $expected_status, exit: $exit_code)"
    printf '%s\n' "$output"
    return 1
}

check_im_sync_closure_status_or_mark_failed() {
    check_im_sync_closure_status "$@"
    local check_exit_code=$?
    if [ $check_exit_code -ne 0 ]; then
        IM_SYNC_EXTERNAL_EVIDENCE_STATUS="status_gate_failed"
    fi
    return $check_exit_code
}

# Function to check directory exists and count files
check_directory() {
    local dir_path=$1
    local description=$2
    local file_pattern=${3:-"*"}
    
    if [ -d "$dir_path" ]; then
        local file_count=$(find "$dir_path" -name "$file_pattern" -type f | wc -l)
        if [ $file_count -gt 0 ]; then
            record_check "pass" "$description exists with $file_count files"
        else
            record_check "warn" "$description exists but is empty"
        fi
        return 0
    else
        record_check "fail" "$description missing: $dir_path"
        return 1
    fi
}

# Function to validate core SDK artifacts
validate_core_sdk() {
    print_section "Validating Core SDK"
    
    cd "$WORKSPACE_DIR"
    
    # Check if core was built
    if [ -d "target/release" ]; then
        record_check "pass" "Release build directory exists"
        
        # Look for core library artifacts
        if find target/release -name "*mp_sdk_core*" -type f | grep -q .; then
            record_check "pass" "Core SDK artifacts found"
        else
            record_check "fail" "Core SDK artifacts not found in target/release"
        fi
    else
        record_check "fail" "Release build directory missing"
    fi
    
    # Check core source files
    check_directory "../crates/mp-sdk-core/src" "Core source directory" "*.rs"
    check_file "../crates/mp-sdk-core/Cargo.toml" "Core Cargo.toml"
}

# Function to validate FFI bindings
validate_ffi_bindings() {
    print_section "Validating FFI Bindings"
    
    cd "$WORKSPACE_DIR"
    
    # Check FFI source files
    check_file "bindings-ffi/src/api.udl" "UniFFI interface definition"
    check_file "bindings-ffi/src/api_im.udl" "UniFFI IM interface definitions"
    check_file "bindings-ffi/src/lib.rs" "FFI library source"
    check_file "bindings-ffi/uniffi.toml" "UniFFI configuration"
    
    # Check built FFI library
    local ffi_targets=("libmp_sdk_ffi.so" "libmp_sdk_ffi.dylib" "libmp_sdk_ffi.dll" "libmp_sdk_ffi.a")
    local found_ffi=false
    
    for target in "${ffi_targets[@]}"; do
        if [ -f "target/release/$target" ]; then
            check_file "target/release/$target" "FFI library"
            found_ffi=true
            break
        fi
    done
    
    if [ "$found_ffi" = false ]; then
        record_check "fail" "No FFI library found in target/release"
    fi
    
    # Check if uniffi-bindgen binary was built
    if [ -f "target/release/uniffi-bindgen" ]; then
        record_check "pass" "uniffi-bindgen binary available"
    else
        record_check "warn" "uniffi-bindgen binary not found (may use system version)"
    fi
}

# Function to validate Android artifacts
validate_android_artifacts() {
    print_section "Validating Android Artifacts"
    
    cd "$WORKSPACE_DIR"
    
    # Check Android project structure
    check_file "platforms/android/build.gradle.kts" "Android build configuration"
    
    # Check JNI libraries
    local android_abis=("arm64-v8a" "armeabi-v7a" "x86_64" "x86")
    local jni_libs_dir="platforms/android/src/main/jniLibs"
    
    if [ -d "$jni_libs_dir" ]; then
        record_check "pass" "JNI libraries directory exists"
        
        for abi in "${android_abis[@]}"; do
            local lib_path="$jni_libs_dir/$abi/libmp_sdk_ffi.so"
            if [ -f "$lib_path" ]; then
                check_file "$lib_path" "Android $abi library"
            else
                record_check "warn" "Android $abi library missing (may not be built)"
            fi
        done
    else
        record_check "fail" "JNI libraries directory missing"
    fi
    
    # Check Kotlin bindings
    check_directory "platforms/android/src/main/kotlin" "Kotlin bindings directory" "*.kt"
    
    # Validate Kotlin package structure
    local kotlin_package_dir="platforms/android/src/main/kotlin/co/mp/sdk"
    if [ -d "$kotlin_package_dir" ]; then
        record_check "pass" "Kotlin package structure exists"
    else
        record_check "warn" "Kotlin package structure not found (bindings may not be generated)"
    fi
}

# Function to validate iOS artifacts
validate_ios_artifacts() {
    print_section "Validating iOS Artifacts"
    
    cd "$WORKSPACE_DIR"
    
    # Skip iOS validation on non-macOS systems
    if [[ "$OSTYPE" != "darwin"* ]]; then
        record_check "warn" "iOS validation skipped on non-macOS system"
        return 0
    fi
    
    # Check iOS project structure
    check_file "platforms/ios/Package.swift" "Swift Package Manager configuration"
    check_file "platforms/ios/MpSdk.podspec" "CocoaPods specification"
    
    # Check XCFramework
    local xcframework_path="platforms/ios/MpSdk.xcframework"
    if [ -d "$xcframework_path" ]; then
        record_check "pass" "XCFramework exists"
        
        # Check XCFramework structure
        if [ -f "$xcframework_path/Info.plist" ]; then
            record_check "pass" "XCFramework Info.plist exists"
        else
            record_check "fail" "XCFramework Info.plist missing"
        fi
        
        # Check for architecture-specific libraries
        local arch_count=$(find "$xcframework_path" -name "*.a" | wc -l)
        if [ $arch_count -gt 0 ]; then
            record_check "pass" "XCFramework contains $arch_count architecture libraries"
        else
            record_check "fail" "XCFramework contains no architecture libraries"
        fi
    else
        record_check "fail" "XCFramework missing"
    fi
    
    # Check Swift bindings
    check_directory "platforms/ios/Sources/MpSdk" "Swift bindings directory" "*.swift"
    
    # Check for header files
    local header_path="platforms/ios/Sources/MpSdk/MpSdkFFI.h"
    if [ -f "$header_path" ]; then
        check_file "$header_path" "Swift FFI header"
    else
        record_check "warn" "Swift FFI header not found (may not be generated)"
    fi
}

# Function to validate WASM artifacts
validate_wasm_artifacts() {
    print_section "Validating WASM Artifacts"
    
    cd "$WORKSPACE_DIR"
    
    # Check WASM source files
    check_file "bindings-wasm/Cargo.toml" "WASM Cargo.toml"
    check_file "bindings-wasm/src/lib.rs" "WASM library source"
    
    # Check WASM packages
    local wasm_targets=("pkg" "pkg-web" "pkg-nodejs" "pkg-bundler" "pkg-no-modules")
    local found_wasm_pkg=false
    
    for target in "${wasm_targets[@]}"; do
        local pkg_dir="bindings-wasm/$target"
        if [ -d "$pkg_dir" ]; then
            record_check "pass" "WASM $target package exists"
            found_wasm_pkg=true
            
            # Check WASM binary
            local wasm_file="$pkg_dir/mp_sdk_wasm_bg.wasm"
            if [ -f "$wasm_file" ]; then
                local size=$(stat -f%z "$wasm_file" 2>/dev/null || stat -c%s "$wasm_file" 2>/dev/null)
                
                record_check "pass" "WASM binary exists ($(format_bytes "$size"))"
                
                # Check size requirements
                if command -v gzip >/dev/null 2>&1; then
                    local gzipped_size=$(gzip -c "$wasm_file" | wc -c | tr -d '[:space:]')
                    
                    if [ "$gzipped_size" -le "$WASM_GZIP_MAX_BYTES" ]; then
                        record_check "pass" "WASM gzipped size within limit ($(format_bytes "$gzipped_size"), limit ${WASM_GZIP_MAX_BYTES} bytes)"
                    else
                        record_check "warn" "WASM gzipped size exceeds limit ($(format_bytes "$gzipped_size"), limit ${WASM_GZIP_MAX_BYTES} bytes)"
                    fi
                else
                    record_check "warn" "Cannot verify WASM gzipped size (gzip not available)"
                fi
            else
                record_check "fail" "WASM binary missing in $target"
            fi
            
            # Check JavaScript bindings
            local js_file="$pkg_dir/mp_sdk_wasm.js"
            if [ -f "$js_file" ]; then
                record_check "pass" "JavaScript bindings exist in $target"
            else
                record_check "fail" "JavaScript bindings missing in $target"
            fi
            
            # Check TypeScript definitions
            local ts_file="$pkg_dir/mp_sdk_wasm.d.ts"
            if [ -f "$ts_file" ]; then
                record_check "pass" "TypeScript definitions exist in $target"
            else
                record_check "warn" "TypeScript definitions missing in $target"
            fi
        fi
    done
    
    if [ "$found_wasm_pkg" = false ]; then
        record_check "fail" "No WASM packages found"
    fi
    
    # Check package.json
    check_file "bindings-wasm/pkg/package.json" "WASM package.json"
}

# Function to validate Dart artifacts
validate_dart_artifacts() {
    print_section "Validating Dart Artifacts"
    
    cd "$WORKSPACE_DIR"
    
    # Check Dart project structure
    check_file "bindings-dart/pubspec.yaml" "Dart pubspec.yaml"
    check_file "bindings-dart/lib/mp_sdk.dart" "Dart main library"
    
    # Check FFI bindings
    local bindings_file="bindings-dart/lib/src/bindings.dart"
    if [ -f "$bindings_file" ]; then
        check_file "$bindings_file" "Dart FFI bindings"
        
        # Check if bindings contain expected content (ffigen outputs "class" or "final class")
        if grep -Eq "class[[:space:]]+SdkConfig" "$bindings_file"; then
            record_check "pass" "Dart FFI bindings contain expected classes"
        else
            record_check "warn" "Dart FFI bindings may be incomplete"
        fi
    else
        record_check "fail" "Dart FFI bindings missing"
    fi
    
    # Check C header
    check_file "bindings-dart/lib/src/mp_sdk_ffi.h" "C header for Dart FFI"
    
    # Check ffigen configuration
    check_file "bindings-dart/ffigen.yaml" "ffigen configuration"
    
    # Check API wrapper files
    local wrapper_files=("sdk_client.dart" "auth_manager.dart" "file_manager.dart" "messaging_client.dart" "types.dart" "exceptions.dart")
    for wrapper in "${wrapper_files[@]}"; do
        local wrapper_path="bindings-dart/lib/src/$wrapper"
        if [ -f "$wrapper_path" ]; then
            record_check "pass" "Dart API wrapper: $wrapper"
        else
            record_check "warn" "Dart API wrapper missing: $wrapper"
        fi
    done
    
    # Check native libraries directory (any platform lib)
    local native_dir="bindings-dart/lib/native"
    if [ -d "$native_dir" ]; then
        local native_count=$(find "$native_dir" -type f \( -name "*.so" -o -name "*.dylib" -o -name "*.dll" -o -name "*.a" \) | wc -l)
        if [ "$native_count" -gt 0 ]; then
            record_check "pass" "Native libraries directory exists with $native_count files"
        else
            record_check "warn" "Native libraries directory exists but is empty"
        fi
    else
        record_check "fail" "Native libraries directory missing: $native_dir"
    fi
    
    # Check Flutter plugin if it exists
    if [ -d "platforms/flutter" ]; then
        check_file "platforms/flutter/pubspec.yaml" "Flutter plugin pubspec.yaml"
        check_file "platforms/flutter/lib/mp_sdk_flutter.dart" "Flutter plugin main library"
    else
        record_check "warn" "Flutter plugin not found (may not be created)"
    fi
}

# Function to validate build configuration files
validate_build_configuration() {
    print_section "Validating Build Configuration"
    
    cd "$WORKSPACE_DIR"
    
    # Check workspace configuration
    check_file "Cargo.toml" "Workspace Cargo.toml"
    
    # Check build scripts
    local build_scripts=("build-all.sh" "build-android.sh" "build-ios.sh" "build-wasm.sh" "build-dart.sh")
    for script in "${build_scripts[@]}"; do
        local script_path="scripts/$script"
        if [ -f "$script_path" ]; then
            check_file "$script_path" "Build script: $script"
            check_shell_syntax "$script_path" "Build script: $script"
            
            # Check if script is executable
            if [ -x "$script_path" ]; then
                record_check "pass" "Build script $script is executable"
            else
                record_check "warn" "Build script $script is not executable"
            fi
        else
            record_check "fail" "Build script missing: $script"
        fi
    done
    
    # Check additional utility scripts
    local utility_scripts=("clean.sh" "generate-bindings.sh")
    for script in "${utility_scripts[@]}"; do
        local script_path="scripts/$script"
        if [ -f "$script_path" ]; then
            record_check "pass" "Utility script exists: $script"
            check_shell_syntax "$script_path" "Utility script: $script"
        else
            record_check "warn" "Utility script missing: $script"
        fi
    done

    local wasm_release_gate_scripts=(
        "check-wasm-history-api-docs.sh"
        "check-wasm-release-gates.sh"
        "check-wasm-gzip-size.sh"
    )
    for script in "${wasm_release_gate_scripts[@]}"; do
        local script_path="scripts/$script"
        check_file "$script_path" "WASM release gate script: $script"
        check_shell_syntax "$script_path" "WASM release gate script: $script"
    done

    local repo_gate_scripts=(
        "../scripts/check-p2p-media-engine-readiness.sh"
        "../scripts/check-im-sync-required-checks.sh"
        "../scripts/im-sync-external-env-lib.sh"
        "../scripts/validate-im-sync-external-closure-env.sh"
        "../scripts/check-im-sync-external-closure-gate.sh"
        "../scripts/check-im-sync-closure-status.sh"
        "../scripts/generate-im-sync-external-closure-report.sh"
    )
    for script_path in "${repo_gate_scripts[@]}"; do
        check_file "$script_path" "Repository gate script: $(basename "$script_path")"
        check_shell_syntax "$script_path" "Repository gate script: $(basename "$script_path")"
    done

    local external_gate_output
    local synthetic_env
    external_gate_output="$(TMPDIR="${TMPDIR:-/Volumes/CodeMain/tmp}" bash "../scripts/check-im-sync-external-closure-gate.sh" --print-env-path 2>&1)"
    local external_gate_exit_code=$?
    if [ $external_gate_exit_code -eq 0 ]; then
        record_check "pass" "IM sync external closure gate self-test passed"
    else
        record_check "fail" "IM sync external closure gate self-test failed"
        IM_SYNC_EXTERNAL_EVIDENCE_STATUS="status_gate_failed"
        printf '%s\n' "$external_gate_output"
    fi

    synthetic_env="$(printf '%s\n' "$external_gate_output" | awk '/\/env\.pass$/ { candidate = $0 } END { print candidate }')"
    if [ -n "$synthetic_env" ] && [ -r "$synthetic_env" ]; then
        record_check "pass" "IM sync external closure gate synthetic env path captured"
    else
        record_check "fail" "IM sync external closure gate synthetic env path missing"
        IM_SYNC_EXTERNAL_EVIDENCE_STATUS="status_gate_failed"
        printf '%s\n' "$external_gate_output"
        synthetic_env=""
    fi

    if check_im_sync_closure_status "LOCAL_GATES_SKIPPED_EXTERNAL_BLOCKED_EXPECTED" "IM sync closure status gate detects pending external evidence with skipped local gates" --skip-local-gates --expect-external-blocked; then
        if [ "$IM_SYNC_EXTERNAL_EVIDENCE_STATUS" != "status_gate_failed" ]; then
            IM_SYNC_EXTERNAL_EVIDENCE_STATUS="local_gates_skipped_external_blocked_expected"
        fi
    else
        IM_SYNC_EXTERNAL_EVIDENCE_STATUS="status_gate_failed"
    fi

    if [ -n "$synthetic_env" ]; then
        check_im_sync_closure_status_or_mark_failed "SYNTHETIC_EXTERNAL_BLOCKED_EXPECTED" "IM sync closure status gate rejects synthetic self-test evidence" --skip-local-gates --expect-external-blocked --external-env "$synthetic_env"
    fi

    if [ -n "$synthetic_env" ]; then
        local real_like_env
        real_like_env="$(dirname "$synthetic_env")/env.real-like.pass"
        if [ -r "$real_like_env" ]; then
            record_check "pass" "IM sync external closure gate real-like env path captured"
            check_im_sync_closure_status_or_mark_failed "LOCAL_GATES_SKIPPED_BLOCKED_EXPECTED" "IM sync closure status gate rejects skipped local gates" --skip-local-gates --expect-external-blocked --external-env "$real_like_env"
        else
            record_check "fail" "IM sync external closure gate real-like env path missing"
            IM_SYNC_EXTERNAL_EVIDENCE_STATUS="status_gate_failed"
            printf '%s\n' "$external_gate_output"
        fi
    fi
}

# Function to run basic functionality tests
run_basic_functionality_tests() {
    print_section "Running Basic Functionality Tests"
    
    cd "$WORKSPACE_DIR"

    # Test Rust compilation for the selected validation scope.
    if [ "$WASM_ONLY" = true ]; then
        print_status "Testing WASM Rust compilation..."
        if cargo check --manifest-path bindings-wasm/Cargo.toml --target wasm32-unknown-unknown; then
            record_check "pass" "WASM bindings compile for wasm32-unknown-unknown"
        else
            record_check "fail" "WASM bindings have compilation errors for wasm32-unknown-unknown"
        fi
    elif [ "$ANDROID_ONLY" = true ] || [ "$IOS_ONLY" = true ] || [ "$DART_ONLY" = true ]; then
        record_check "warn" "Skipping generic Rust workspace compile for selected platform validation scope"
    else
        # Skip tests/examples to avoid optional property tests.
        print_status "Testing Rust compilation..."
        if cargo check --workspace --lib --bins; then
            record_check "pass" "Rust workspace compiles without errors"
        else
            record_check "fail" "Rust workspace has compilation errors"
        fi
    fi
    
    # Test FFI library loading (if available)
    local ffi_lib=""
    for ext in "so" "dylib" "dll"; do
        if [ -f "target/release/libmp_sdk_ffi.$ext" ]; then
            ffi_lib="target/release/libmp_sdk_ffi.$ext"
            break
        fi
    done
    
    if [ -n "$ffi_lib" ]; then
        # Test library symbols (basic check)
        if command -v nm >/dev/null 2>&1; then
            if nm "$ffi_lib" | grep -q "mp_sdk_ffi"; then
                record_check "pass" "FFI library contains expected symbols"
            else
                record_check "warn" "FFI library symbols check inconclusive"
            fi
        elif command -v objdump >/dev/null 2>&1; then
            if objdump -t "$ffi_lib" | grep -q "mp_sdk_ffi"; then
                record_check "pass" "FFI library contains expected symbols"
            else
                record_check "warn" "FFI library symbols check inconclusive"
            fi
        else
            record_check "warn" "Cannot check FFI library symbols (nm/objdump not available)"
        fi
    fi
    
    # Test WASM if available
    if [ -f "bindings-wasm/pkg/mp_sdk_wasm_bg.wasm" ]; then
        if command -v wasm-validate >/dev/null 2>&1; then
            if wasm-validate "bindings-wasm/pkg/mp_sdk_wasm_bg.wasm"; then
                record_check "pass" "WASM binary is valid"
            else
                record_check "fail" "WASM binary validation failed"
            fi
        else
            record_check "warn" "Cannot validate WASM binary (wasm-validate not available)"
        fi
    fi
    
    # Test Dart package if available.
    # In scoped validation modes (e.g. --ios-only), skip unrelated Dart runtime checks.
    local skip_dart_runtime=false
    if [ "$IOS_ONLY" = true ] || [ "$ANDROID_ONLY" = true ] || [ "$WASM_ONLY" = true ] || [ "$CORE_ONLY" = true ]; then
        skip_dart_runtime=true
    fi

    if [ "$skip_dart_runtime" = true ]; then
        record_check "warn" "Skipping Dart runtime dependency test for selected validation scope"
    elif [ -f "bindings-dart/pubspec.yaml" ]; then
        cd bindings-dart
        local flutter_cmd=""
        local dart_cmd=""
        local flutter_home="${FLUTTER_HOME:-/tmp/flutter_home}"

        if command -v flutter >/dev/null 2>&1; then
            flutter_cmd="$(command -v flutter)"
        elif [ -x "/tmp/flutter-sdk/bin/flutter" ]; then
            # Fallback used by local CI/dev environments where Flutter is installed outside PATH.
            flutter_cmd="/tmp/flutter-sdk/bin/flutter"
        fi

        if command -v dart >/dev/null 2>&1; then
            dart_cmd="$(command -v dart)"
        elif [ -x "/tmp/flutter-sdk/bin/dart" ]; then
            dart_cmd="/tmp/flutter-sdk/bin/dart"
        fi

        if [ -n "$flutter_cmd" ]; then
            mkdir -p "$flutter_home" >/dev/null 2>&1 || true

            if HOME="$flutter_home" "$flutter_cmd" pub get >/dev/null 2>&1 || \
               HOME="$flutter_home" PUB_HOSTED_URL="${PUB_HOSTED_URL:-https://pub.flutter-io.cn}" FLUTTER_STORAGE_BASE_URL="${FLUTTER_STORAGE_BASE_URL:-https://storage.flutter-io.cn}" "$flutter_cmd" pub get >/dev/null 2>&1; then
                record_check "pass" "Dart dependencies resolve successfully (flutter pub)"

                if HOME="$flutter_home" "$flutter_cmd" analyze >/dev/null 2>&1 || \
                   HOME="$flutter_home" PUB_HOSTED_URL="${PUB_HOSTED_URL:-https://pub.flutter-io.cn}" FLUTTER_STORAGE_BASE_URL="${FLUTTER_STORAGE_BASE_URL:-https://storage.flutter-io.cn}" "$flutter_cmd" analyze >/dev/null 2>&1; then
                    record_check "pass" "Dart code analysis passes (flutter analyze)"
                else
                    record_check "warn" "Dart code analysis has issues"
                fi
            else
                record_check "fail" "Dart dependencies failed to resolve (flutter pub)"
            fi
        elif [ -n "$dart_cmd" ]; then
            if "$dart_cmd" pub get >/dev/null 2>&1; then
                record_check "pass" "Dart dependencies resolve successfully"

                if "$dart_cmd" analyze --fatal-infos >/dev/null 2>&1; then
                    record_check "pass" "Dart code analysis passes"
                else
                    record_check "warn" "Dart code analysis has issues"
                fi
            else
                record_check "fail" "Dart dependencies failed to resolve"
            fi
        else
            record_check "warn" "Cannot test Dart package (dart/flutter not available)"
        fi
        cd ..
    fi
}

# Function to generate validation report
generate_validation_report() {
    print_section "Generating Validation Report"
    
    local report_file="${VALIDATION_REPORT_FILE:-$WORKSPACE_DIR/VALIDATION_REPORT.md}"
    local timestamp=$(date)
    local pass_rate="N/A"
    mkdir -p "$(dirname "$report_file")"
    if [ "$TOTAL_CHECKS" -gt 0 ]; then
        pass_rate="$(( (PASSED_CHECKS * 100) / TOTAL_CHECKS ))%"
    fi
    
    cat > "$report_file" << EOF
# Owl SDK - Build Validation Report

**Generated**: $timestamp
**Workspace**: \`$WORKSPACE_DIR\`

## Validation Summary

- **Total Checks**: $TOTAL_CHECKS
- **Passed**: ✅ $PASSED_CHECKS
- **Failed**: ❌ $FAILED_CHECKS
- **Warnings**: ⚠️ $WARNING_CHECKS

## Validation Results

### Overall Status
EOF

    if [ $TOTAL_CHECKS -eq 0 ]; then
        echo "ℹ️ **NO CHECKS EXECUTED**" >> "$report_file"
        echo "" >> "$report_file"
        echo "This report was generated without running validation checks. Use it only to verify report rendering, not build readiness." >> "$report_file"
    elif [ $FAILED_CHECKS -eq 0 ]; then
        echo "🎉 **BUILD VALIDATION PASSED**" >> "$report_file"
        echo "" >> "$report_file"
        echo "All critical checks passed successfully. The build appears to be complete and functional." >> "$report_file"
    else
        echo "❌ **BUILD VALIDATION FAILED**" >> "$report_file"
        echo "" >> "$report_file"
        echo "$FAILED_CHECKS critical issues were found that need to be addressed." >> "$report_file"
    fi
    
    if [ $WARNING_CHECKS -gt 0 ]; then
        echo "" >> "$report_file"
        echo "⚠️ **$WARNING_CHECKS warnings** were found. These may indicate missing optional components or platform-specific limitations." >> "$report_file"
    fi

    cat >> "$report_file" << EOF

### IM Sync External Closure Status
EOF

    case "$IM_SYNC_EXTERNAL_EVIDENCE_STATUS" in
        "local_gates_skipped_external_blocked_expected")
            cat >> "$report_file" << EOF
⚠️ **EXTERNAL EVIDENCE PENDING; LOCAL CLOSURE GATES SKIPPED IN THIS BUILD VALIDATION**

This build validation passed, but it does **not** close the IM sync / local hole-table task. The diagnostic closure status gate was run with \`--skip-local-gates\` and reported \`LOCAL_GATES_SKIPPED_EXTERNAL_BLOCKED_EXPECTED\`; final closure still requires the full \`check-im-sync-closure-status.sh\` run to report exactly \`IM sync closure status: PASS\`.

Required external evidence still includes real GitHub Actions required checks, iOS real-device App E2E, complete App examples against a real backend, cross-machine DB/MQ deployment evidence, and real WebRTC/RingRTC media engine E2E.
EOF
            ;;
        "external_blocked_expected")
            cat >> "$report_file" << EOF
⚠️ **EXTERNAL EVIDENCE PENDING**

This build validation passed, but it does **not** close the IM sync / local hole-table task. The closure status gate still reports \`EXTERNAL_BLOCKED_EXPECTED\` because the real external evidence env has not been filled.

Required external evidence still includes real GitHub Actions required checks, iOS real-device App E2E, complete App examples against a real backend, cross-machine DB/MQ deployment evidence, and real WebRTC/RingRTC media engine E2E.
EOF
            ;;
        "status_gate_failed")
            cat >> "$report_file" << EOF
❌ **EXTERNAL CLOSURE STATUS GATE FAILED**

The IM sync external closure status gate did not produce the expected pending-evidence result. Treat this report as insufficient for IM sync closure until the gate is fixed and rerun.
EOF
            ;;
        *)
            cat >> "$report_file" << EOF
ℹ️ **NOT CHECKED**

The IM sync external closure status gate was not evaluated in this report run.
EOF
            ;;
    esac
    
    cat >> "$report_file" << EOF

### Success Rate
- **Pass Rate**: $pass_rate
- **Critical Issues**: $FAILED_CHECKS
- **Non-Critical Issues**: $WARNING_CHECKS

## Recommendations

### If Validation Passed
1. ✅ Build artifacts are ready for testing
2. ✅ Proceed with integration testing
3. ✅ Consider running comprehensive test suite
4. ✅ Package artifacts for distribution

### If Validation Failed
1. ❌ Review failed checks above
2. ❌ Re-run builds for missing components
3. ❌ Check build logs for error details
4. ❌ Ensure all required tools are installed

### For Warnings
1. ⚠️ Review warnings to determine if action is needed
2. ⚠️ Some warnings may be expected (e.g., platform-specific skips)
3. ⚠️ Consider building missing optional components

## Next Steps

1. **Address Issues**: Fix any failed validations
2. **Test Integration**: Run platform-specific integration tests
3. **Performance Testing**: Validate performance characteristics
4. **Documentation**: Update documentation if needed

## Validation Command

To re-run this validation:

\`\`\`bash
$0
\`\`\`

EOF

    print_status "✅ Validation report generated: $report_file"
}

# Function to show usage
show_usage() {
    echo "Usage: $0 [OPTIONS]"
    echo
    echo "Validate Owl SDK build artifacts and verify functionality."
    echo
    echo "Options:"
    echo "  -h, --help           Show this help message"
    echo "  --core-only          Validate only core SDK and FFI bindings"
    echo "  --android-only       Validate only Android artifacts"
    echo "  --ios-only           Validate only iOS artifacts"
    echo "  --wasm-only          Validate only WASM artifacts"
    echo "  --dart-only          Validate only Dart artifacts"
    echo "  --skip-tests         Skip basic functionality tests"
    echo "  --report-only        Generate report without running validation"
    echo
    echo "Examples:"
    echo "  $0                   Validate all build artifacts"
    echo "  $0 --android-only    Validate only Android artifacts"
    echo "  $0 --skip-tests      Validate artifacts without functionality tests"
    echo
}

# Parse command line arguments
CORE_ONLY=false
ANDROID_ONLY=false
IOS_ONLY=false
WASM_ONLY=false
DART_ONLY=false
SKIP_TESTS=false
REPORT_ONLY=false

while [[ $# -gt 0 ]]; do
    case $1 in
        -h|--help)
            show_usage
            exit 0
            ;;
        --core-only)
            CORE_ONLY=true
            shift
            ;;
        --android-only)
            ANDROID_ONLY=true
            shift
            ;;
        --ios-only)
            IOS_ONLY=true
            shift
            ;;
        --wasm-only)
            WASM_ONLY=true
            shift
            ;;
        --dart-only)
            DART_ONLY=true
            shift
            ;;
        --skip-tests)
            SKIP_TESTS=true
            shift
            ;;
        --report-only)
            REPORT_ONLY=true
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
    
    if [ "$REPORT_ONLY" = true ]; then
        generate_validation_report
        exit 0
    fi
    
    # Run validations based on options
    validate_build_configuration

    if [ "$CORE_ONLY" = true ]; then
        validate_core_sdk
        validate_ffi_bindings
    elif [ "$ANDROID_ONLY" = true ]; then
        validate_android_artifacts
    elif [ "$IOS_ONLY" = true ]; then
        validate_ios_artifacts
    elif [ "$WASM_ONLY" = true ]; then
        validate_wasm_artifacts
    elif [ "$DART_ONLY" = true ]; then
        validate_dart_artifacts
    else
        validate_core_sdk
        validate_ffi_bindings
        validate_android_artifacts
        validate_ios_artifacts
        validate_wasm_artifacts
        validate_dart_artifacts
    fi
    
    # Run functionality tests unless skipped
    if [ "$SKIP_TESTS" != true ]; then
        run_basic_functionality_tests
    fi
    
    # Generate validation report
    generate_validation_report
    
    # Print final summary
    echo
    print_section "Validation Summary"
    
    echo -e "${CYAN}Results:${NC}"
    echo -e "  • Total Checks: ${BOLD}$TOTAL_CHECKS${NC}"
    echo -e "  • Passed: ${GREEN}$PASSED_CHECKS${NC}"
    echo -e "  • Failed: ${RED}$FAILED_CHECKS${NC}"
    echo -e "  • Warnings: ${YELLOW}$WARNING_CHECKS${NC}"
    
    local pass_rate=$(( (PASSED_CHECKS * 100) / TOTAL_CHECKS ))
    echo -e "  • Pass Rate: ${CYAN}${pass_rate}%${NC}"
    
    if [ $FAILED_CHECKS -eq 0 ]; then
        echo
        echo -e "${BOLD}${GREEN}🎉 Build validation passed!${NC}"
        echo -e "${CYAN}All critical checks completed successfully.${NC}"
        
        if [ $WARNING_CHECKS -gt 0 ]; then
            echo -e "${YELLOW}Note: $WARNING_CHECKS warnings found (see report for details).${NC}"
        fi

        if [ "$IM_SYNC_EXTERNAL_EVIDENCE_STATUS" = "external_blocked_expected" ] || [ "$IM_SYNC_EXTERNAL_EVIDENCE_STATUS" = "local_gates_skipped_external_blocked_expected" ]; then
            echo -e "${YELLOW}Note: IM sync external closure evidence is still pending; build validation pass is not final task closure.${NC}"
        fi
        
        exit 0
    else
        echo
        echo -e "${BOLD}${RED}❌ Build validation failed!${NC}"
        echo -e "${CYAN}$FAILED_CHECKS critical issues need to be addressed.${NC}"
        echo -e "${CYAN}Check the validation report for details.${NC}"
        exit 1
    fi
}

# Run main function
main "$@"
