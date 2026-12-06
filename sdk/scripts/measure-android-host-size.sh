#!/usr/bin/env bash
# Build and measure the Android ARM64 host library and its optional features.
set -euo pipefail
export LC_ALL=C CARGO_INCREMENTAL=0

if [[ $# -lt 2 || $# -gt 4 || ! "${3:-21}" =~ ^[2-9][0-9]$ || "${3:-21}" -lt 21 ]]; then
    echo "Usage: bash sdk/scripts/measure-android-host-size.sh <ndk-directory> <new-output-directory> [api>=21] [animation|im|im-group|p2p|p2p-iroh]" >&2
    exit 2
fi
api="${3:-21}"
case "${4:-}" in
    '') features=android,host ;;
    animation) features=android,host,animation ;;
    im) features=android,host,im ;;
    im-group) features=android,host,im-group ;;
    p2p) features=android,host,im-group,p2p ;;
    p2p-iroh) features=android,host,im-group,p2p,p2p-iroh ;;
    *) echo "Unknown Android size variant: $4" >&2; exit 2 ;;
esac
ndk="$(cd "$1" && pwd)"
case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) echo "The Android size build requires macOS or Linux" >&2; exit 2 ;;
esac
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
clang="$bin/aarch64-linux-android${api}-clang"
if [[ ! -x "$clang" ]]; then
    echo "Missing Android API $api compiler: $clang" >&2
    exit 2
fi
mkdir -- "$2"
output="$(cd "$2" && pwd)"
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang"
export CC_aarch64_linux_android="$clang"
export CXX_aarch64_linux_android="${clang}++"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
# Use the same SQLite defaults as the ARM64 release AAR.
LIBSQLITE3_FLAGS=${LIBSQLITE3_FLAGS-$(<sdk/scripts/android-sqlite.flags)}
export LIBSQLITE3_FLAGS
# Small outlined functions save instructions but still carry exception-unwind entries.
outliner_benefit_bytes=32
flags=("-z,max-page-size=16384" --icf=safe -O2)
if (( api >= 23 )); then
    flags+=(--pack-dyn-relocs=android)
else
    flags+=(--pack-dyn-relocs=none)
fi
link_args=()
for flag in "${flags[@]}"; do
    link_args+=("-Clink-arg=-Wl,$flag")
done

package="$(cargo pkgid --locked -p mp-sdk-ffi)"
cargo rustc --locked -p mp-sdk-ffi --lib --crate-type cdylib --target aarch64-linux-android \
    --release --no-default-features --features "$features" --message-format=json-render-diagnostics -- \
    "-Cllvm-args=-outliner-benefit-threshold=$outliner_benefit_bytes" \
    "${link_args[@]}" "-Clink-arg=-Wl,-Map=$output/link.map" > "$output/cargo.jsonl"
library="$(jq -er --arg package "$package" '
    select(.reason == "compiler-artifact" and .package_id == $package and .target.name == "mp_sdk_ffi")
    | .filenames[] | select(endswith(".so"))
' "$output/cargo.jsonl")"
udl="$(jq -er --arg package "$package" '
    select(.reason == "build-script-executed" and .package_id == $package) | .out_dir
' "$output/cargo.jsonl")/api.udl"
cp "$udl" "$output/api.udl"
artifact="$output/libmp_sdk_ffi.so"
"$bin/llvm-strip" --strip-all -o "$artifact" "$library"
"$bin/llvm-nm" --dynamic --defined-only --format=just-symbols "$artifact" | sort -u > "$output/exports.txt"
"$bin/llvm-readelf" --program-headers --dynamic --wide "$artifact" > "$output/elf.txt"
"$bin/llvm-size" -A "$artifact" > "$output/sections.txt"
python3 scripts/ci/verify_native_sdk_surface.py "$artifact"

PYTHONPATH=scripts/ci python3 - "$output" "$ndk" "$api" "$features" "$outliner_benefit_bytes" "${flags[@]}" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from verify_android_aar import verify_elf_header

output, ndk = map(Path, sys.argv[1:3])
api = int(sys.argv[3])
features = sys.argv[4].split(",")
outliner_benefit_bytes = int(sys.argv[5])
library = (output / "libmp_sdk_ffi.so").read_bytes()
verify_elf_header(library[:20], "arm64-v8a")
exports_file = (output / "exports.txt").read_bytes()
exports = exports_file.decode().splitlines()
if "uniffi_mp_sdk_ffi_fn_method_mpsdk_bind_app" not in exports:
    raise SystemExit("Android library is missing the host bind entry point")
im = "im" in features or "im-group" in features
if not im and any("_appsession_im" in name or "_messagingclient_" in name for name in exports):
    raise SystemExit("The Android host size artifact exposes an IM entry point")
feature_exports = {
    "animation": {
        "uniffi_mp_sdk_ffi_fn_method_mediaclient_animation",
        "uniffi_mp_sdk_ffi_fn_method_animationmanager_load_animation_json",
    },
    "im": {
        "uniffi_mp_sdk_ffi_fn_method_appsession_im",
    },
    # create_conversation only creates local compatibility state in either IM build.
    "im-group": {
        "uniffi_mp_sdk_ffi_fn_method_messagingclient_add_participant",
        "uniffi_mp_sdk_ffi_fn_method_messagingclient_report_channel_spam",
    },
    "p2p": {
        "uniffi_mp_sdk_ffi_fn_method_appsession_p2p",
        "uniffi_mp_sdk_ffi_fn_method_p2pclient_listen",
        "uniffi_mp_sdk_ffi_fn_method_p2pclient_mailbox_sync",
    },
}
for feature, required_exports in feature_exports.items():
    enabled = im if feature == "im" else feature in features
    expected = required_exports if enabled else set()
    if required_exports.intersection(exports) != expected:
        raise SystemExit(f"The Android host exports do not match the selected {feature} feature")
elf = (output / "elf.txt").read_text()
load_alignment = [int(line.split()[-1], 16) for line in elf.splitlines() if line.strip().startswith("LOAD ")]
if not load_alignment or min(load_alignment) < 16384:
    raise SystemExit("The Android SDK LOAD segments require 16 KiB alignment")
packed_relocations = "(ANDROID_RELA)" in elf
if packed_relocations != (api >= 23):
    raise SystemExit("ELF relocation encoding does not match the Android API level")
sections = {
    fields[0]: int(fields[1]) for line in (output / "sections.txt").read_text().splitlines()
    if (fields := line.split()) and fields[0].startswith(".")
}
budget = 6 * 1024 * 1024 if features == ["android", "host"] else None
# cc-rs merges all four CFLAGS/CXXFLAGS scopes for a cross build.
target = "aarch64-linux-android"
compiler_flag_keys = [
    key
    for flags in ("CFLAGS", "CXXFLAGS")
    for key in (flags, f"TARGET_{flags}", f"{flags}_{target.replace('-', '_')}", f"{flags}_{target}")
]
compiler_flag_keys += ["CC_SHELL_ESCAPED_FLAGS", "CRATE_CC_NO_DEFAULTS"]
compiler_flags = {key: os.getenv(key) for key in compiler_flag_keys}
result = {
    "source_revision": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
    "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
    "android_api_level": api,
    "android_ndk": re.search(r"^Pkg\.Revision\s*=\s*(.+)$", (ndk / "source.properties").read_text(), re.M)[1],
    "target": target,
    "features": features,
    "default_features": False,
    "profile_overrides": {
        "opt_level": "z",
        "lto": "fat",
        "codegen_units": 1,
        "outliner_benefit_bytes": outliner_benefit_bytes,
    },
    "linker_flags": sys.argv[6:],
    "sqlite_cflags": os.getenv("LIBSQLITE3_FLAGS", ""),
    "native_compiler_flags_sha256": hashlib.sha256(json.dumps(compiler_flags, sort_keys=True).encode()).hexdigest(),
    "bytes": len(library),
    "budget_bytes": budget,
    "within_budget": len(library) <= budget if budget is not None else None,
    "sha256": hashlib.sha256(library).hexdigest(),
    "udl_sha256": hashlib.sha256((output / "api.udl").read_bytes()).hexdigest(),
    "dynamic_export_count": len(exports),
    "dynamic_exports_sha256": hashlib.sha256(exports_file).hexdigest(),
    "needed": sorted(re.findall(r"\(NEEDED\).*\[([^\]]+)\]", elf)),
    "packed_relocations": packed_relocations,
    "minimum_load_alignment": min(load_alignment),
    "sections": sections,
}
report = json.dumps(result, indent=2) + "\n"
(output / "size-report.json").write_text(report)
print(report, end="")
PY
