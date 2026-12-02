#!/usr/bin/env bash
# Build sdk/platforms/ios/MpSdk.xcframework and the Swift glue from source (f6 task 7.4; the prebuilt upstream
# xcframework was not migrated). Slices: macos-arm64, ios-arm64, ios-arm64_x86_64-simulator (lipo of the two
# simulator targets: xcodebuild rejects two separate simulator libraries).
#
# Usage: sdk/scripts/build-xcframework.sh [--profile release|dev] [--sync-swift] [--help]
#   --profile     cargo profile (default: release).
#   --sync-swift  copy the generated MpSdk.swift / MpSdkFFI.h / MpSdkFFI.modulemap into
#                 sdk/platforms/ios/Sources/MpSdk (keeps the Swift glue in lock-step with src/api.udl).
# Env:
#   MP_SDK_FFI_FEATURES  ffi features, built with --no-default-features (default: native-tls,im,animation — the ffi
#                        SdkClient wraps the IM client until the MpSdk facade, f6 groups 4 / 7).
#   CARGO_TARGET_DIR     cargo target dir (default: <repo>/target).
# Needs full Xcode (DEVELOPER_DIR, set by sdk/scripts/toolchain-env.sh) and the rustup targets
# aarch64-apple-darwin, aarch64-apple-ios, aarch64-apple-ios-sim, x86_64-apple-ios.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SDK_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$SDK_DIR")"
IOS_DIR="$SDK_DIR/platforms/ios"
FFI_DIR="$SDK_DIR/bindings-ffi"
OUT="$IOS_DIR/MpSdk.xcframework"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
FEATURES="${MP_SDK_FFI_FEATURES:-native-tls,im,animation}"
PROFILE=release
SYNC_SWIFT=false
LIB=libmp_sdk_ffi.a
TARGETS=(aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios)

log() { echo "[build-xcframework] $*" >&2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --profile) PROFILE="$2"; shift 2 ;;
    --sync-swift) SYNC_SWIFT=true; shift ;;
    -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
    *) log "unknown argument: $1"; exit 2 ;;
  esac
done

# shellcheck source=/dev/null
source "$SCRIPT_DIR/toolchain-env.sh"
xcodebuild -version >/dev/null 2>&1 || { log "full Xcode required (set DEVELOPER_DIR)"; exit 2; }
PROFILE_DIR=$([ "$PROFILE" = dev ] && echo debug || echo "$PROFILE")

# 1. Static libraries per target.
for t in "${TARGETS[@]}"; do
  case "$t" in
    aarch64-apple-darwin) sdk=macosx ;;
    aarch64-apple-ios) sdk=iphoneos ;;
    aarch64-apple-ios-sim|x86_64-apple-ios) sdk=iphonesimulator ;;
  esac
  sdk_root="$(xcrun --sdk "$sdk" --show-sdk-path)"
  log "cargo build mp-sdk-ffi --target $t --profile $PROFILE --features $FEATURES"
  (cd "$REPO_ROOT" && SDKROOT="$sdk_root" CARGO_TARGET_DIR="$TARGET_DIR" cargo build -p mp-sdk-ffi --lib --target "$t" \
    --profile "$PROFILE" --no-default-features --features "$FEATURES")
done

# 2. Swift glue from the feature-filtered UDL that build.rs wrote for this feature set (UDL mode needs the file
#    inside the crate; uniffi-bindgen defaults --config to the crate's uniffi.toml).
UDL_SRC="$(ls -t "$TARGET_DIR"/aarch64-apple-ios/"$PROFILE_DIR"/build/mp-sdk-ffi-*/out/api.udl | head -1)"
mkdir -p "$FFI_DIR/.bindgen"
cp "$UDL_SRC" "$FFI_DIR/.bindgen/api.udl"
GEN="$(mktemp -d)"; trap 'rm -rf "$GEN"' EXIT
host_sdk_root="$(xcrun --sdk macosx --show-sdk-path)"
(cd "$REPO_ROOT" && SDKROOT="$host_sdk_root" CARGO_TARGET_DIR="$TARGET_DIR" cargo run -q -p mp-sdk-ffi --bin uniffi-bindgen \
  --no-default-features --features "$FEATURES" -- \
  generate "$FFI_DIR/.bindgen/api.udl" --language swift --out-dir "$GEN")
[ -f "$GEN/MpSdk.swift" ] || { log "uniffi-bindgen produced no MpSdk.swift"; exit 1; }
mkdir -p "$GEN/Headers"
cp "$GEN/MpSdkFFI.h" "$GEN/Headers/"
cp "$GEN/MpSdkFFI.modulemap" "$GEN/Headers/module.modulemap"

# 3. Universal simulator library, then the xcframework.
SIM_DIR="$TARGET_DIR/ios-sim-universal/$PROFILE_DIR"
mkdir -p "$SIM_DIR"
lipo -create "$TARGET_DIR/aarch64-apple-ios-sim/$PROFILE_DIR/$LIB" "$TARGET_DIR/x86_64-apple-ios/$PROFILE_DIR/$LIB" \
  -output "$SIM_DIR/$LIB"
rm -rf "$OUT"
xcodebuild -create-xcframework \
  -library "$TARGET_DIR/aarch64-apple-darwin/$PROFILE_DIR/$LIB" -headers "$GEN/Headers" \
  -library "$TARGET_DIR/aarch64-apple-ios/$PROFILE_DIR/$LIB" -headers "$GEN/Headers" \
  -library "$SIM_DIR/$LIB" -headers "$GEN/Headers" \
  -output "$OUT"
log "xcframework: $OUT"

# 4. Optionally sync the generated Swift glue into the package sources.
if [ "$SYNC_SWIFT" = true ]; then
  cp "$GEN/MpSdk.swift" "$GEN/MpSdkFFI.h" "$GEN/MpSdkFFI.modulemap" "$IOS_DIR/Sources/MpSdk/"
  log "synced generated Swift glue into $IOS_DIR/Sources/MpSdk"
fi
