#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bindings="$(dirname "$script_dir")/bindings-wasm"
package_root="${1:-$bindings}"
failed=0

for target in pkg-web pkg-nodejs pkg-bundler pkg-no-modules pkg; do
    output="$package_root/$target"
    generated="$output/mp_sdk_wasm.d.ts"
    if ! cmp -s "$bindings/README.md" "$output/README.md" ||
        [ ! -s "$output/mp_sdk_wasm.js" ] || [ ! -s "$output/mp_sdk_wasm_bg.wasm" ]; then
        printf 'Missing or stale WASM package files in %s\n' "$target" >&2
        failed=1
    fi
    if ! grep -Eq 'get_message_history\(limit: number, peer_user_id\??: string' "$generated" ||
        grep -Eq 'get_message_history\(limit: number\)' "$generated" ||
        ! grep -Fq 'set_raw_history_diagnostic_enabled' "$generated"; then
        printf 'Invalid generated scoped history or diagnostic declarations in %s\n' "$target" >&2
        failed=1
    fi
    for declaration in "$bindings"/types/*.d.ts; do
        if ! cmp -s "$declaration" "$output/${declaration##*/}"; then
            printf 'Missing or stale public declaration in %s: %s\n' "$target" "${declaration##*/}" >&2
            failed=1
        fi
    done
done

if [ "$failed" -ne 0 ]; then exit 1; fi
bash "$script_dir/check-wasm-gzip-size.sh" "$package_root"
echo 'check-wasm-release-gates: passed'
