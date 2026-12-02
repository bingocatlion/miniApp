#!/usr/bin/env bash
# Prepare real browser fixtures for the loopback developer OAuth contract.
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo 'Usage: bash sdk/scripts/prepare-web-auth-test.sh <output-directory>' >&2
    exit 2
fi
mkdir -p "$1"
output="$(cd "$1" && pwd)"
scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$scripts/../.."

source "$scripts/setup-wasm-toolchain.sh"
setup_wasm_toolchain
target_dir="$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')"
cargo build --locked -p mp-sdk-wasm --target wasm32-unknown-unknown \
    --no-default-features --features host,js,single-threaded
wasm-bindgen --target web --out-dir "$output/wasm" \
    "$target_dir/wasm32-unknown-unknown/debug/mp_sdk_wasm.wasm"

pnpm --filter @mp/miniapp-sdk build
pnpm --filter @mp/host-web build

# Dimina v1.8.0 uses separate tooling and does not commit a pnpm lockfile.
dimina_revision=b61ace74ae15555e981c31b910d899d0b281ddeb
mkdir -p "$output/dimina"
curl --fail --silent --show-error --location --retry 2 \
    "https://codeload.github.com/didi/dimina/tar.gz/$dimina_revision" \
    | tar -xz -C "$output/dimina" --strip-components=1 "dimina-$dimina_revision/fe"
dimina_pnpm=(pnpm dlx --allow-build=pnpm pnpm@12.2.0 --dir "$output/dimina/fe")
"${dimina_pnpm[@]}" --filter '@dimina/fe-container-sdk...' install --no-frozen-lockfile
"${dimina_pnpm[@]}" --filter '@dimina/fe-container-sdk...' build
mkdir -p "$output/miniapp"
npm exec --yes --package @dimina/compiler@1.3.3 -- dmcc build \
    -c sdk/platforms/web/browser/fixture -s "$output/miniapp"

container="$output/dimina/fe/packages/container-sdk"
for asset in index.js index.css service.js pageFrame.js pageFrame.css; do
    test -s "$container/dist/$asset"
done
test -s "$container/node_modules/mitt/dist/mitt.mjs"
test -s "$output/wasm/mp_sdk_wasm_bg.wasm"
test -s "$output/miniapp/mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ/main/logic.js"
