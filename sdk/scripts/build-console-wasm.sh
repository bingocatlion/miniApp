#!/usr/bin/env bash
# Build the three catalogued management packages and scan the final browser artifacts.
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo 'Usage: bash sdk/scripts/build-console-wasm.sh <output-directory>' >&2
    exit 2
fi
mkdir -p "$1"
output="$(cd "$1" && pwd)"
sdk_scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$sdk_scripts/../.."
source "$sdk_scripts/setup-wasm-toolchain.sh"
setup_wasm_toolchain

profile="${MP_CONSOLE_WASM_PROFILE:-release}"
case "$profile" in
    dev) artifact_profile=debug ;;
    release) artifact_profile=release ;;
    *) echo 'MP_CONSOLE_WASM_PROFILE must be dev or release' >&2; exit 2 ;;
esac
target_dir="$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')"

for name in dev tenant ops; do
    cargo build --locked -p mp-sdk-wasm --target wasm32-unknown-unknown --profile "$profile" \
        --no-default-features --features "console-$name"
    wasm-bindgen --target web --out-dir "$output/$name" --out-name "mp_console_$name" \
        "$target_dir/wasm32-unknown-unknown/$artifact_profile/mp_sdk_wasm.wasm"
    binary="$output/$name/mp_console_${name}_bg.wasm"
    routes="$(LC_ALL=C strings "$binary" | grep -Eo '/api/v1/(admin|dev|tenant|public)' | sort -u)"
    surface="$name"
    [[ "$name" != ops ]] || surface=admin
    expected="$(printf '/api/v1/%s\n/api/v1/public\n' "$surface" | sort)"
    if [[ "$routes" != "$expected" ]]; then
        printf 'Unexpected management routes in %s\n%s\n' "$binary" "$routes" >&2
        exit 1
    fi
    printf 'PASS mp_console_%s route isolation\n' "$name"
done
