#!/usr/bin/env bash
# Build the three catalogued management packages and scan the final browser artifacts.
set -euo pipefail

if [[ $# -gt 1 ]]; then
    echo 'Usage: bash sdk/scripts/build-console-wasm.sh [diagnostic-output-directory]' >&2
    exit 2
fi
sdk_scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
destination="${1:-$sdk_scripts/../console-sdk/wasm}"
mkdir -p "$destination"
output="$(cd "$destination" && pwd)"
diagnostic_layout=$#
cd "$sdk_scripts/../.."
source "$sdk_scripts/setup-wasm-toolchain.sh"
setup_wasm_toolchain

profile="${MP_CONSOLE_WASM_PROFILE:-release}"
case "$profile" in
    dev) artifact_profile=debug ;;
    release)
        artifact_profile=release
        if ! command -v wasm-opt >/dev/null 2>&1; then
            echo 'Install Binaryen wasm-opt for optimized console release builds.' >&2
            exit 2
        fi
        if [[ -z "${MP_CONTRACT_RELEASE_ID:-}" ]]; then
            MP_CONTRACT_RELEASE_ID="$(node scripts/contract/release-id.mjs)"
            export MP_CONTRACT_RELEASE_ID
        fi
        ;;
    *) echo 'MP_CONSOLE_WASM_PROFILE must be dev or release' >&2; exit 2 ;;
esac
target_dir="$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')"
bindgen_version="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/"/, "", $3); print $3 }' Cargo.lock)"
if [[ "$(wasm-bindgen --version)" != "wasm-bindgen $bindgen_version" ]]; then
    printf 'Install wasm-bindgen-cli %s to match Cargo.lock.\n' "$bindgen_version" >&2
    exit 2
fi

staging="$(mktemp -d "${TMPDIR:-/tmp}/mp-console-wasm.XXXXXX")"
trap 'rm -rf -- "$staging"' EXIT

for name in dev tenant ops; do
    console_target="$target_dir/console-wasm/$name"
    cargo build --locked -p mp-sdk-wasm --target wasm32-unknown-unknown --target-dir "$console_target" --profile "$profile" \
        --no-default-features --features "console-$name"
    base="mp_console_$name"
    wasm-bindgen --target web --out-dir "$staging/$name" --out-name "$base" \
        "$console_target/wasm32-unknown-unknown/$artifact_profile/mp_sdk_wasm.wasm"
    binary="$staging/$name/${base}_bg.wasm"
    if [[ "$profile" == release ]]; then
        wasm-opt -Oz "$binary" -o "$binary"
    fi
    routes="$(LC_ALL=C strings "$binary" | grep -Eo '/api/v1/(admin|dev|tenant|public)' | sort -u)"
    surface="$name"
    [[ "$name" != ops ]] || surface='admin'
    expected="$(printf '/api/v1/%s\n/api/v1/public\n' "$surface" | sort)"
    if [[ "$routes" != "$expected" ]]; then
        printf 'Unexpected management routes in %s\n%s\n' "$binary" "$routes" >&2
        exit 1
    fi
    for suffix in .js .d.ts _bg.wasm _bg.wasm.d.ts; do
        if [[ ! -s "$staging/$name/$base$suffix" ]]; then
            printf 'Missing or empty console asset: %s%s\n' "$base" "$suffix" >&2
            exit 1
        fi
    done
    gzip_bytes="$(gzip -nc "$binary" | wc -c | awk '{print $1}')"
    printf 'PASS %s route isolation (%s gzip bytes)\n' "$base" "$gzip_bytes"
done

for name in dev tenant ops; do
    destination="$output"
    if [[ "$diagnostic_layout" == 1 ]]; then
        destination="$output/$name"
        mkdir -p "$destination"
    fi
    mv -f "$staging/$name/"* "$destination/"
    printf 'Generated %s/mp_console_%s_bg.wasm\n' "$destination" "$name"
done
