# Shared Dart platform artifacts. Sourced by build-dart.sh after parsing its arguments.

platform_host_source() {
    local target="$1" platform extension prefix=lib
    platform="$(get_platform_name "$target")"
    extension="$(get_lib_extension "$platform")"
    if [[ "$target" == *-windows-* ]]; then prefix=; fi
    printf '%s/%s/release/%smp_sdk_dart_platform.%s\n' "$CARGO_TARGET_DIR" "$target" "$prefix" "$extension"
}

platform_host_build_target() {
    local target="$1"
    if ! rustup target list --installed | grep -qxF "$target"; then
        rustup target add "$target"
    fi
    local args=(--locked --release -p mp-sdk-dart-platform --lib)
    print_status "Building the shared Dart platform library for $target"
    case "$target" in
        *android*) cargo ndk --target "$target" --platform 21 build "${args[@]}" ;;
        *apple-ios*)
            IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-12.0}" \
                cargo rustc --target "$target" "${args[@]}" --crate-type staticlib
            ;;
        *apple-darwin)
            cargo rustc --target "$target" "${args[@]}" -- -C strip=none -C link-arg=-Wl,-S \
                -C link-arg=-Wl,-install_name,@rpath/libmp_sdk_dart_platform.dylib
            ;;
        *) cargo build --target "$target" "${args[@]}" ;;
    esac
}

platform_host_copy_dynamic() {
    local target="$1" source="$2" destination abi
    case "$target" in
        aarch64-linux-android) abi=arm64-v8a ;;
        armv7-linux-androideabi) abi=armeabi-v7a ;;
        x86_64-linux-android) abi=x86_64 ;;
        i686-linux-android) abi=x86 ;;
    esac
    if [[ "$target" == *-android* ]]; then
        destination="$DART_DIR/android/src/main/jniLibs/$abi"
    else
        destination="$DART_DIR/lib/native/$(get_platform_name "$target")"
    fi
    mkdir -p "$destination"
    cp "$source" "$destination/"
    print_status "Staged $destination/$(basename "$source")"
}

# Apple packages consume a single Mach-O dylib or XCFramework at a fixed CocoaPods path.
platform_host_copy_apple() (
    local output="$1"; shift
    local temporary
    temporary="$(mktemp -d "${TMPDIR:-/tmp}/mp-dart-apple.XXXXXX")"
    trap 'rm -rf "$temporary"' EXIT
    mkdir -p "$(dirname "$output")"
    if [[ "$output" == *.dylib ]]; then
        if [[ $# -eq 1 ]]; then
            cp "$1" "$temporary/$(basename "$output")"
        else
            xcrun lipo -create "$@" -output "$temporary/$(basename "$output")"
        fi
        mv -f "$temporary/$(basename "$output")" "$output"
    else
        local device=() simulator=() args=() source
        for source in "$@"; do
            if [[ "$source" == */aarch64-apple-ios/release/* ]]; then
                device+=("$source")
            else
                simulator+=("$source")
            fi
        done
        if [[ ${#device[@]} -gt 0 ]]; then args+=(-library "${device[0]}"); fi
        if [[ ${#simulator[@]} -gt 1 ]]; then
            xcrun lipo -create "${simulator[@]}" -output "$temporary/libmp_sdk_dart_platform.a"
            args+=(-library "$temporary/libmp_sdk_dart_platform.a")
        elif [[ ${#simulator[@]} -eq 1 ]]; then
            args+=(-library "${simulator[0]}")
        fi
        xcodebuild -create-xcframework "${args[@]}" -output "$temporary/$(basename "$output")"
        python3 "$REPO_DIR/scripts/ci/verify_native_sdk_surface.py" "$temporary/$(basename "$output")"
        if [[ -d "$output" ]]; then rm -rf "$output"; fi
        mv "$temporary/$(basename "$output")" "$output"
    fi
    print_status "Staged $output"
)

build_platform_host() {
    if [[ "$FFMPEG_LINKED" == true || "$GENERATE_HEADER" == true || "$RUN_FFIGEN" == true || "$CREATE_FLUTTER_PLUGIN" == true ]]; then
        print_error "The shared platform host uses its checked-in bindings and the existing Flutter plugin"
        return 1
    fi
    local targets=("${PLATFORM_TARGETS[@]}")
    if [[ ${#targets[@]} -eq 0 ]]; then
        if [[ "$BUILD_CURRENT_ONLY" == true ]]; then
            targets=("$(detect_platform)")
        else
            if [[ "$BUILD_DESKTOP" == true ]]; then
                targets+=(x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin)
            fi
            if [[ "$BUILD_MOBILE" == true ]]; then
                targets+=(aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios)
            fi
        fi
    fi
    local target source
    for target in "${targets[@]}"; do
        if [[ -z "$(get_platform_name "$target")" ]]; then
            print_error "Unsupported Dart platform target: $target"
            return 1
        fi
    done
    cd "$REPO_DIR"
    if [[ "$CLEAN_BUILD" == true && "$VERIFY_ONLY" != true ]]; then
        cargo clean -p mp-sdk-dart-platform
    fi
    local macos=() ios=()
    for target in "${targets[@]}"; do
        if [[ "$VERIFY_ONLY" != true ]]; then platform_host_build_target "$target"; fi
        source="$(platform_host_source "$target")"
        if [[ ! -s "$source" ]]; then
            print_error "Missing shared Dart platform library: $source"
            return 1
        fi
        python3 "$REPO_DIR/scripts/ci/verify_native_sdk_surface.py" --dart-platform "$source"
        if [[ "$VERIFY_ONLY" != true && "$NO_COPY" != true ]]; then
            case "$target" in
                *apple-ios*) ios+=("$source") ;;
                *apple-darwin) macos+=("$source"); platform_host_copy_dynamic "$target" "$source" ;;
                *) platform_host_copy_dynamic "$target" "$source" ;;
            esac
        fi
    done
    if [[ ${#macos[@]} -gt 0 ]]; then
        platform_host_copy_apple "$DART_DIR/macos/Libraries/libmp_sdk_dart_platform.dylib" "${macos[@]}"
    fi
    if [[ ${#ios[@]} -gt 0 ]]; then
        platform_host_copy_apple "$DART_DIR/ios/Frameworks/MpSdkDartPlatform.xcframework" "${ios[@]}"
    fi
    if [[ "$RUN_TESTS" == true ]]; then
        check_dart_flutter
        local host_library host_target
        host_target="$(detect_platform)"
        if [[ " ${targets[*]} " != *" $host_target "* ]]; then
            print_error "Select $host_target to test the shared Dart library on this host"
            return 1
        fi
        host_library="$(platform_host_source "$host_target")"
        if [[ ! -s "$host_library" ]]; then
            print_error "Dart VM tests require the shared library for this host: $host_library"
            return 1
        fi
        if [[ "$NO_COPY" == true || "$VERIFY_ONLY" == true ]]; then
            (cd "$DART_DIR" && MP_SDK_PLATFORM_LIB_PATH="$host_library" "$DART_BIN" test)
        else
            (cd "$DART_DIR" && unset MP_SDK_PLATFORM_LIB_PATH && MP_SDK_TEST_PLATFORM_PACKAGE=1 "$DART_BIN" test)
        fi
    fi
}
