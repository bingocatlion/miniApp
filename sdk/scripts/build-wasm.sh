#!/bin/bash
set -e

# Colors for output
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m' # No Color

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"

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

echo -e "${GREEN}Building WASM package for web...${NC}"
# Build for web (ES modules)
wasm-pack build \
    --target web \
    --out-dir pkg-web \
    --release \
    --scope mp

echo -e "${GREEN}Building WASM package for Node.js...${NC}"
# Build for Node.js
wasm-pack build \
    --target nodejs \
    --out-dir pkg-nodejs \
    --release \
    --scope mp

echo -e "${GREEN}Building WASM package for bundlers...${NC}"
# Build for bundlers (webpack, rollup, etc.)
wasm-pack build \
    --target bundler \
    --out-dir pkg-bundler \
    --release \
    --scope mp

echo -e "${GREEN}Building WASM package for no-modules...${NC}"
# Build for no-modules (script tag)
wasm-pack build \
    --target no-modules \
    --out-dir pkg-no-modules \
    --release \
    --scope mp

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

# Copy comprehensive TypeScript definitions to all targets
echo -e "${GREEN}Copying TypeScript definitions...${NC}"
for target in web nodejs bundler no-modules; do
    if [ -d "pkg-${target}" ]; then
        rm -f "pkg-${target}/.gitignore"
        cp types/index.d.ts "pkg-${target}/"
    fi
done

# Copy the main build to pkg directory for default export
# Use the web target so Vite can load wasm without extra plugins.
rm -rf pkg/*
cp -r pkg-web/* pkg/
rm -f pkg/.gitignore
cp types/index.d.ts pkg/

# Copy the main package.json (already created with comprehensive configuration)
echo -e "${GREEN}Package configuration already set up in package.json${NC}"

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
bash "$SCRIPT_DIR/check-wasm-history-api-docs.sh"
bash "$SCRIPT_DIR/check-wasm-release-gates.sh"

echo -e "${GREEN}WASM build complete!${NC}"
echo -e "${YELLOW}Built packages:${NC}"
echo -e "  - pkg-web/     (ES modules for web)"
echo -e "  - pkg-nodejs/  (CommonJS for Node.js)"
echo -e "  - pkg-bundler/ (For webpack/rollup)"
echo -e "  - pkg-no-modules/ (Script tag usage)"
echo -e "  - pkg/         (Default bundler target)"

cd "$WORKSPACE_DIR"
