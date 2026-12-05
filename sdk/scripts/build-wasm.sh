#!/bin/bash
set -eo pipefail

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m' # No Color

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"
variant=host
cargo_features=()
case "${1:-}" in
    '') ;;
    --im)
        variant=im
        cargo_features=(--features client-storage-indexeddb)
        export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
        export CARGO_PROFILE_RELEASE_LTO=true
        export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
        ;;
    *) echo 'Usage: build-wasm.sh [--im]' >&2; exit 2 ;;
esac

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

echo -e "${GREEN}Building WASM bindings...${NC}"

if [ -f "$SCRIPT_DIR/setup-wasm-toolchain.sh" ]; then
    # shellcheck source=/dev/null
    source "$SCRIPT_DIR/setup-wasm-toolchain.sh"
    if ! setup_wasm_toolchain; then
        echo -e "${RED}Failed to configure wasm C toolchain${NC}"
        exit 1
    fi
else
    echo -e "${YELLOW}setup-wasm-toolchain.sh not found, using current environment${NC}"
fi

# Check if wasm-pack is installed
if ! command -v wasm-pack &> /dev/null; then
    echo -e "${YELLOW}Installing wasm-pack...${NC}"
    curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh
fi

# Add WASM target
rustup target add wasm32-unknown-unknown

# Navigate to WASM bindings directory
cd "$WORKSPACE_DIR/bindings-wasm"

for target in web nodejs bundler no-modules; do
    echo -e "${GREEN}Building WASM package for $target...${NC}"
    wasm-pack build --target "$target" --out-dir "pkg-$target" --release --scope mp \
        --no-gitignore -- --locked "${cargo_features[@]}"
    rm -f "pkg-$target/.gitignore" "pkg-$target/index.d.ts"
done

if command -v wasm-opt &> /dev/null; then
    echo -e "${GREEN}Optimizing WASM binaries with wasm-opt -Oz...${NC}"
    for target in web nodejs bundler no-modules; do
        wasm_file="pkg-${target}/mp_sdk_wasm_bg.wasm"
        if [ -f "$wasm_file" ]; then
            wasm-opt -Oz "$wasm_file" -o "$wasm_file"
        fi
    done
else
    echo -e "${YELLOW}wasm-opt not found; skipping optional post-build WASM optimization${NC}"
fi

# Keep the local pkg path for examples that load generated Web files directly.
mkdir -p pkg
cp -r pkg-web/* pkg/
rm -f pkg/.gitignore pkg/index.d.ts

# Check bundle sizes
echo -e "${GREEN}Bundle size analysis:${NC}"
for target in web nodejs bundler no-modules; do
    if [ -f "pkg-${target}/mp_sdk_wasm_bg.wasm" ]; then
        size=$(wc -c < "pkg-${target}/mp_sdk_wasm_bg.wasm")
        size=$(echo "$size" | tr -d '[:space:]')
        echo -e "  ${target}: $(format_bytes "$size")"
    fi
done

echo -e "${GREEN}Running WASM release gates...${NC}"
node tests/host-surface.mjs pkg-web "$variant"
if [ "$variant" = host ]; then
    node scripts/check-bundle-size.js
else
    echo -e "${GREEN}Optional IM bundle sizes (JS and WASM, gzip):${NC}"
    for target in web nodejs bundler no-modules; do
        wasm_gzip=$(gzip -9 -n -c "pkg-${target}/mp_sdk_wasm_bg.wasm" | wc -c)
        js_gzip=$(gzip -9 -n -c "pkg-${target}/mp_sdk_wasm.js" | wc -c)
        echo "  ${target}: $((wasm_gzip + js_gzip)) bytes"
    done
fi

echo -e "${GREEN}WASM build complete!${NC}"
echo -e "${YELLOW}Built packages:${NC}"
echo -e "  - pkg-web/     (ES modules for web)"
echo -e "  - pkg-nodejs/  (CommonJS for Node.js)"
echo -e "  - pkg-bundler/ (For webpack/rollup)"
echo -e "  - pkg-no-modules/ (Script tag usage)"
echo -e "  - pkg/         (Local Web alias)"

cd "$WORKSPACE_DIR"
