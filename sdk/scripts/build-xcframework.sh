#!/usr/bin/env bash
# Rebuild sdk/platforms/ios/MpSdk.xcframework from source (the prebuilt Mp xcframework / *.a were not migrated).
#
# Usage: sdk/scripts/build-xcframework.sh [--targets t1,t2] [--profile release|dev] [--sync-swift] [--help]
#   --targets     Rust targets to slice (default: aarch64-apple-darwin plus every installed iOS target among
#                 aarch64-apple-ios, aarch64-apple-ios-sim, x86_64-apple-ios when an iOS SDK is available).
#   --profile     cargo profile (default: release).
#   --sync-swift  copy the freshly generated MpSdk.swift / MpSdkFFI.h / MpSdkFFI.modulemap into
#                 sdk/platforms/ios/Sources/MpSdk (keeps the Swift glue in lock-step with src/api.udl).
# Env:
#   CARGO_WORKSPACE_DIR  directory to run cargo from (default: repo root; mp-sdk-ffi must be a workspace member there).
#   CARGO_TARGET_DIR     cargo target dir (default: <repo>/target).
# Without full Xcode (`xcodebuild` unavailable) the xcframework is assembled by hand (Info.plist + slices), which
# SwiftPM accepts for `swift build` on macOS; iOS device/simulator slices still need Xcode's iOS SDKs.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SDK_DIR="$(dirname "$SCRIPT_DIR")"
REPO_ROOT="$(dirname "$SDK_DIR")"
IOS_DIR="$SDK_DIR/platforms/ios"
OUT="$IOS_DIR/MpSdk.xcframework"
CARGO_WORKSPACE_DIR="${CARGO_WORKSPACE_DIR:-$REPO_ROOT}"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
PROFILE=release
SYNC_SWIFT=false
TARGETS=""
LIB=libmp_sdk_ffi.a

log() { echo "[build-xcframework] $*" >&2; }
debug() { [ "${DEBUG:-}" = "build-xcframework" ] && echo "[debug build-xcframework] $*" >&2 || true; }

while [ $# -gt 0 ]; do
  case "$1" in
    --targets) TARGETS="$2"; shift 2 ;;
    --profile) PROFILE="$2"; shift 2 ;;
    --sync-swift) SYNC_SWIFT=true; shift ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) log "unknown argument: $1"; exit 2 ;;
  esac
done

# Pick default targets: host macOS slice plus installed iOS targets when an iOS SDK exists.
if [ -z "$TARGETS" ]; then
  TARGETS="aarch64-apple-darwin"
  if xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1; then
    for t in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
      rustup target list --installed 2>/dev/null | grep -qx "$t" && TARGETS="$TARGETS,$t"
    done
  else
    log "no iOS SDK (full Xcode not selected); building macOS slice only"
  fi
fi
IFS=',' read -r -a TARGET_LIST <<< "$TARGETS"
PROFILE_DIR=$([ "$PROFILE" = dev ] && echo debug || echo "$PROFILE")
debug "targets=${TARGET_LIST[*]} profile=$PROFILE workspace=$CARGO_WORKSPACE_DIR target_dir=$TARGET_DIR"

# 1. Build the static library per target (default features: native-tls; no ffmpeg-linked, see README-ffmpeg.md).
for t in "${TARGET_LIST[@]}"; do
  log "cargo build mp-sdk-ffi --target $t --profile $PROFILE"
  (cd "$CARGO_WORKSPACE_DIR" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build -p mp-sdk-ffi --lib --target "$t" --profile "$PROFILE")
done

# 2. Generate Swift glue + C header from the first slice (library mode reads the UniFFI metadata).
GEN="$(mktemp -d)"; trap 'rm -rf "$GEN"' EXIT
FIRST_LIB="$TARGET_DIR/${TARGET_LIST[0]}/$PROFILE_DIR/$LIB"
log "uniffi-bindgen generate --library $FIRST_LIB --language swift"
(cd "$CARGO_WORKSPACE_DIR" && CARGO_TARGET_DIR="$TARGET_DIR" cargo run -q -p mp-sdk-ffi --bin uniffi-bindgen -- \
  generate --library "$FIRST_LIB" --language swift --out-dir "$GEN")
mkdir -p "$GEN/Headers"
cp "$GEN/MpSdkFFI.h" "$GEN/Headers/"
cp "$GEN/MpSdkFFI.modulemap" "$GEN/Headers/module.modulemap"

# 3. Assemble the xcframework.
rm -rf "$OUT"
slice_id() {  # Rust target -> xcframework library identifier / platform / variant
  case "$1" in
    aarch64-apple-darwin) echo "macos-arm64 macos -" ;;
    x86_64-apple-darwin) echo "macos-x86_64 macos -" ;;
    aarch64-apple-ios) echo "ios-arm64 ios -" ;;
    aarch64-apple-ios-sim) echo "ios-arm64-simulator ios simulator" ;;
    x86_64-apple-ios) echo "ios-x86_64-simulator ios simulator" ;;
    *) log "unsupported target for xcframework: $1"; exit 2 ;;
  esac
}
if xcodebuild -version >/dev/null 2>&1; then
  args=()
  for t in "${TARGET_LIST[@]}"; do args+=(-library "$TARGET_DIR/$t/$PROFILE_DIR/$LIB" -headers "$GEN/Headers"); done
  xcodebuild -create-xcframework "${args[@]}" -output "$OUT"
else
  log "xcodebuild unavailable: assembling xcframework manually"
  entries=""
  for t in "${TARGET_LIST[@]}"; do
    read -r id platform variant <<< "$(slice_id "$t")"
    arch="${id#*-}"; arch="${arch%-simulator}"
    mkdir -p "$OUT/$id"
    cp "$TARGET_DIR/$t/$PROFILE_DIR/$LIB" "$OUT/$id/$LIB"
    cp -R "$GEN/Headers" "$OUT/$id/Headers"
    variant_xml=""
    [ "$variant" != "-" ] && variant_xml="<key>SupportedPlatformVariant</key><string>$variant</string>"
    entries="$entries<dict><key>BinaryPath</key><string>$LIB</string><key>HeadersPath</key><string>Headers</string><key>LibraryIdentifier</key><string>$id</string><key>LibraryPath</key><string>$LIB</string><key>SupportedArchitectures</key><array><string>$arch</string></array><key>SupportedPlatform</key><string>$platform</string>$variant_xml</dict>"
  done
  cat > "$OUT/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>AvailableLibraries</key><array>$entries</array><key>CFBundlePackageType</key><string>XFWK</string><key>XCFrameworkFormatVersion</key><string>1.0</string></dict></plist>
PLIST
fi
log "xcframework: $OUT"

# 4. Optionally sync the generated Swift glue into the package sources.
if [ "$SYNC_SWIFT" = true ]; then
  cp "$GEN/MpSdk.swift" "$GEN/MpSdkFFI.h" "$GEN/MpSdkFFI.modulemap" "$IOS_DIR/Sources/MpSdk/"
  log "synced generated Swift glue into $IOS_DIR/Sources/MpSdk"
fi
