#!/bin/bash
set -e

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
bindings="$WORKSPACE_DIR/bindings-wasm"
targets=(web nodejs bundler no-modules)
packages=(pkg-web pkg-nodejs pkg-bundler pkg-no-modules pkg)
release_gates=(
    "$SCRIPT_DIR/check-wasm-history-api-docs.sh"
    "$SCRIPT_DIR/check-wasm-release-gates.sh"
    "$SCRIPT_DIR/check-wasm-gzip-size.sh"
)

missing_gate=0
for gate in "${release_gates[@]}"; do
    if [ ! -f "$gate" ] || [ ! -r "$gate" ]; then
        printf 'Required WASM release check is missing or unreadable: %s\n' "$gate" >&2
        missing_gate=1
    fi
done
if [ "$missing_gate" -eq 1 ]; then
    exit 1
fi
bash "$SCRIPT_DIR/check-wasm-history-api-docs.sh"

# Serialize full package builds while leaving the current packages available for readers.
lock="$bindings/.wasm-package.lock"
if ! mkdir "$lock"; then
    if [ -d "$lock" ]; then printf 'Another WASM package build holds %s\n' "$lock" >&2; fi
    exit 1
fi
staging=
promoting=0

# Include symbolic links so a previously installed package can be moved as-is.
path_exists() {
    [ -e "$1" ] || [ -L "$1" ]
}

# Move every prior package back, including those promoted before a later move failed.
restore_packages() {
    local target failed=0
    for target in "${packages[@]}"; do
        if path_exists "$staging/previous/$target"; then
            if path_exists "$bindings/$target" && ! mv "$bindings/$target" "$staging/rejected-$target"; then
                failed=1
                continue
            fi
            mv "$staging/previous/$target" "$bindings/$target" || failed=1
        elif ! path_exists "$staging/$target" && path_exists "$bindings/$target"; then
            mv "$bindings/$target" "$staging/rejected-$target" || failed=1
        fi
    done
    return "$failed"
}

# Keep recovery material available if the filesystem cannot restore the previous packages.
finish() {
    local status=$?
    trap - EXIT
    trap '' HUP INT TERM
    if [ "$promoting" -eq 1 ] && ! restore_packages; then
        printf 'Could not restore the previous WASM packages. Recovery files are in %s\n' "$staging" >&2
        exit 1
    fi
    if [ -n "$staging" ]; then rm -rf "$staging"; fi
    rmdir "$lock"
    exit "$status"
}
trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
staging="$(mktemp -d "$bindings/.wasm-build.XXXXXX")"
staging_name="${staging##*/}"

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

cd "$bindings"
for target in "${targets[@]}"; do
    echo -e "${GREEN}Building WASM package for ${target}...${NC}"
    wasm-pack build --target "$target" --out-dir "$staging_name/pkg-$target" --release --scope mp \
        -- --locked "${cargo_features[@]}"
done

if command -v wasm-opt &> /dev/null; then
    echo -e "${GREEN}Optimizing WASM binaries with wasm-opt -Oz...${NC}"
    for target in "${targets[@]}"; do
        wasm_file="$staging/pkg-${target}/mp_sdk_wasm_bg.wasm"
        if [ -f "$wasm_file" ]; then
            wasm-opt -Oz "$wasm_file" -o "$wasm_file"
        fi
    done
else
    echo -e "${YELLOW}wasm-opt not found; skipping optional post-build WASM optimization${NC}"
fi

# Copy comprehensive TypeScript definitions to all targets
echo -e "${GREEN}Copying TypeScript definitions...${NC}"
for target in "${targets[@]}"; do
    if [ -d "$staging/pkg-${target}" ]; then
        rm -f "$staging/pkg-${target}/.gitignore"
        cp README.md types/*.d.ts "$staging/pkg-${target}/"
    fi
done

# Copy the main build to pkg directory for default export
# Use the web target so Vite can load wasm without extra plugins.
mkdir "$staging/pkg"
cp -R "$staging/pkg-web/"* "$staging/pkg/"

# Copy the main package.json (already created with comprehensive configuration)
echo -e "${GREEN}Package configuration already set up in package.json${NC}"

# Check bundle sizes
echo -e "${GREEN}Bundle size analysis:${NC}"
for target in "${targets[@]}"; do
    if [ -f "$staging/pkg-${target}/mp_sdk_wasm_bg.wasm" ]; then
        size=$(wc -c < "$staging/pkg-${target}/mp_sdk_wasm_bg.wasm")
        size=$(echo "$size" | tr -d '[:space:]')
        echo -e "  ${target}: $(format_bytes "$size")"
    fi
done

echo -e "${GREEN}Running WASM release gates...${NC}"
bash "$SCRIPT_DIR/check-wasm-release-gates.sh" "$staging"

# Both the candidate and prior packages stay on the same filesystem for the moves.
mkdir "$staging/previous"
promoting=1
for target in "${packages[@]}"; do
    if path_exists "$bindings/$target"; then
        mv "$bindings/$target" "$staging/previous/$target"
    fi
    mv "$staging/$target" "$bindings/$target"
done
promoting=0

echo -e "${GREEN}WASM build complete!${NC}"
echo -e "${YELLOW}Built packages:${NC}"
echo -e "  - pkg-web/     (ES modules for web)"
echo -e "  - pkg-nodejs/  (CommonJS for Node.js)"
echo -e "  - pkg-bundler/ (For webpack/rollup)"
echo -e "  - pkg-no-modules/ (Script tag usage)"
echo -e "  - pkg/         (Default bundler target)"

cd "$WORKSPACE_DIR"
