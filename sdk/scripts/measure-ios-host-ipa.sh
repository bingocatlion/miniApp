#!/usr/bin/env bash
# Measure a paired iPhoneOS Release build with and without the full non-IM Rust SDK export surface.
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "Usage: bash sdk/scripts/measure-ios-host-ipa.sh <new-output-directory>" >&2
    exit 2
fi
mkdir -- "$1"
output="$(cd "$1" && pwd)"
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
# shellcheck source=sdk/scripts/toolchain-env.sh
source sdk/scripts/toolchain-env.sh

target=aarch64-apple-ios
features=host,native-tls,bundled-sqlite
export IPHONEOS_DEPLOYMENT_TARGET=16.0 CARGO_INCREMENTAL=0 LC_ALL=C
device_sdk="$(xcrun --sdk iphoneos --show-sdk-path)"
host_sdk="$(xcrun --sdk macosx --show-sdk-path)"
ffi_package="$(cargo pkgid --locked -p mp-sdk-ffi)"
rust_libdir="$(rustc --print target-libdir)"
llvm_nm="$(dirname "$rust_libdir")/bin/llvm-nm"
if [[ ! -x "$llvm_nm" ]]; then
    echo "Install the llvm-tools component for the active Rust toolchain." >&2
    exit 2
fi

SDKROOT="$device_sdk" cargo rustc --locked -p mp-sdk-ffi --lib --crate-type staticlib \
    --target "$target" --release --no-default-features --features "$features" \
    --message-format=json-render-diagnostics > "$output/cargo.jsonl"
archive="$(jq -er --arg package "$ffi_package" '
    select(.reason == "compiler-artifact" and .package_id == $package and .target.name == "mp_sdk_ffi")
    | .filenames[] | select(endswith(".a"))
' "$output/cargo.jsonl")"
udl="$(jq -er --arg package "$ffi_package" '
    select(.reason == "build-script-executed" and .package_id == $package) | .out_dir
' "$output/cargo.jsonl")/api.udl"
cp "$udl" "$output/api.udl"
if grep -Eq '^interface (ImClient|P2pClient|MessagingClient)[[:space:]]*\{' "$output/api.udl"; then
    echo "IM or P2P found in the non-IM SDK binding" >&2
    exit 1
fi

SDKROOT="$host_sdk" cargo run --quiet --locked -p mp-sdk-ffi --bin uniffi-bindgen \
    --no-default-features --features "$features" -- \
    generate "$output/api.udl" --language swift --config sdk/bindings-ffi/uniffi.toml --out-dir "$output/swift"
cp "$output/swift/MpSdkFFI.modulemap" "$output/swift/module.modulemap"

# Root the full public Rust FFI while letting the linker strip unreachable code.
# Xcode's LLVM can be older than the Rust bitcode embedded in the static archive.
"$llvm_nm" --extern-only --defined-only --format=just-symbols "$archive" \
    > "$output/archive-symbols.txt" 2> "$output/archive-nm.log"
grep -E '^_(ffi_|uniffi_)?mp_sdk_ffi_' "$output/archive-symbols.txt" | sort -u > "$output/sdk-exports.txt"
grep -qx '_uniffi_mp_sdk_ffi_fn_func_sdk_version' "$output/sdk-exports.txt"
grep -qx '_uniffi_mp_sdk_ffi_fn_method_mpsdk_bind_app' "$output/sdk-exports.txt"
retain_exports=()
while IFS= read -r symbol; do
    retain_exports+=(-Xlinker -u -Xlinker "$symbol")
done < "$output/sdk-exports.txt"

cat > "$output/Host.swift" <<'SWIFT'
import UIKit

@main
final class Delegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?

    // Display the native SDK version when the app is built with the SDK.
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let label = UILabel()
        #if MP_SDK_SIZE
        label.text = sdkVersion()
        #else
        label.text = "SDK size example"
        #endif
        label.textAlignment = .center
        let controller = UIViewController()
        controller.view = label
        controller.view.backgroundColor = .systemBackground
        let appWindow = UIWindow(frame: UIScreen.main.bounds)
        appWindow.rootViewController = controller
        appWindow.makeKeyAndVisible()
        window = appWindow
        return true
    }
}
SWIFT

cat > "$output/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>SizeHost</string>
  <key>CFBundleIdentifier</key><string>co.mp.sdk.size-host</string>
  <key>CFBundleName</key><string>SizeHost</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleSupportedPlatforms</key><array><string>iPhoneOS</string></array>
  <key>MinimumOSVersion</key><string>16.0</string>
  <key>UIDeviceFamily</key><array><integer>1</integer></array>
  <key>UILaunchScreen</key><dict/>
</dict></plist>
PLIST

swift_flags=(
    -parse-as-library -Osize -whole-module-optimization -sdk "$device_sdk" -target arm64-apple-ios16.0
    -module-name SizeHost -Xlinker -dead_strip -framework UIKit
)
sdk_flags=(
    -D MP_SDK_SIZE -I "$output/swift" "$output/swift/MpSdk.swift" "$archive"
    -framework AudioToolbox -framework VideoToolbox -framework CoreMedia -framework CoreVideo
    -framework CoreFoundation -framework AVFoundation -framework Security -framework SystemConfiguration
    -lz -lbz2 -lc++ -liconv
)

for variant in control sdk; do
    app="$output/$variant/Payload/SizeHost.app"
    mkdir -p "$app"
    cp "$output/Info.plist" "$app/"
    if [[ "$variant" == sdk ]]; then
        SDKROOT="$device_sdk" xcrun swiftc "${swift_flags[@]}" "${sdk_flags[@]}" "${retain_exports[@]}" \
            "$output/Host.swift" -o "$app/SizeHost"
    else
        SDKROOT="$device_sdk" xcrun swiftc "${swift_flags[@]}" "$output/Host.swift" -o "$app/SizeHost"
    fi
    xcrun strip -S -x "$app/SizeHost"
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    test "$(xcrun lipo -archs "$app/SizeHost")" = arm64
    xcrun vtool -show-build "$app/SizeHost" > "$output/$variant/macho.txt"
    grep -E -q 'platform +IOS$' "$output/$variant/macho.txt"
    xcrun nm -gUj "$app/SizeHost" | sort -u > "$output/$variant/symbols.txt"
    (cd "$output/$variant" && ditto -c -k --keepParent Payload "$output/$variant.ipa")
    unzip -tq "$output/$variant.ipa"
done

comm -23 "$output/sdk-exports.txt" "$output/sdk/symbols.txt" > "$output/missing-sdk-exports.txt"
comm -12 "$output/sdk-exports.txt" "$output/control/symbols.txt" > "$output/control-sdk-exports.txt"
if [[ -s "$output/missing-sdk-exports.txt" || -s "$output/control-sdk-exports.txt" ]]; then
    echo "SDK export checks failed. See $output/*-sdk-exports.txt" >&2
    exit 1
fi

python3 - "$output" "$features" "$archive" <<'PY'
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import zipfile

output = pathlib.Path(sys.argv[1])


def package_size(name):
    """Read archive and uncompressed file sizes from the same IPA."""
    package = output / f"{name}.ipa"
    with zipfile.ZipFile(package) as ipa:
        payload_bytes = sum(entry.file_size for entry in ipa.infolist() if not entry.is_dir())
    return {
        "ipa_bytes": package.stat().st_size,
        "uncompressed_payload_bytes": payload_bytes,
        "sha256": hashlib.sha256(package.read_bytes()).hexdigest(),
    }


control = package_size("control")
sdk = package_size("sdk")
ipa_delta = sdk["ipa_bytes"] - control["ipa_bytes"]
if ipa_delta <= 0:
    raise SystemExit("The SDK IPA must be larger than the control")
budget = 8 * 1024 * 1024
result = {
    "source_revision": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
    "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
    "xcode": subprocess.check_output(["xcodebuild", "-version"], text=True).strip(),
    "target": "aarch64-apple-ios",
    "minimum_ios": "16.0",
    "features": sys.argv[2].split(","),
    "default_features": False,
    "rust_profile": "release",
    "rust_profile_overrides": {
        name: os.environ[f"CARGO_PROFILE_RELEASE_{name}"]
        for name in ("OPT_LEVEL", "LTO", "CODEGEN_UNITS")
        if f"CARGO_PROFILE_RELEASE_{name}" in os.environ
    },
    "swift_optimization": "-Osize -whole-module-optimization",
    "strip_flags": "-S -x",
    "packaging": "local single-architecture IPA with ad hoc signature",
    "archive_bytes": pathlib.Path(sys.argv[3]).stat().st_size,
    "udl_sha256": hashlib.sha256((output / "api.udl").read_bytes()).hexdigest(),
    "retained_ffi_exports": len((output / "sdk-exports.txt").read_text().splitlines()),
    "control": control,
    "sdk": sdk,
    "ipa_delta_bytes": ipa_delta,
    "uncompressed_payload_delta_bytes": sdk["uncompressed_payload_bytes"] - control["uncompressed_payload_bytes"],
    "budget_bytes": budget,
    "within_budget": ipa_delta <= budget,
}
report = json.dumps(result, ensure_ascii=False, indent=2) + "\n"
(output / "size-report.json").write_text(report)
print(report, end="")
PY
