#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"
START_TS="$(date +%s)"
WASM_TOOLCHAIN_HELPER="$SCRIPT_DIR/setup-wasm-toolchain.sh"
WASM_TOOLCHAIN_READY=false

run_required() {
    local name="$1"
    shift
    echo "[FEATURE-MATRIX][REQUIRED] ${name}"
    echo "[FEATURE-MATRIX][CMD] $*"
    "$@"
}

run_optional() {
    local name="$1"
    shift
    echo "[FEATURE-MATRIX][OPTIONAL] ${name}"
    echo "[FEATURE-MATRIX][CMD] $*"
    if "$@"; then
        echo "[FEATURE-MATRIX][OPTIONAL] ${name} passed"
    else
        echo "[FEATURE-MATRIX][OPTIONAL] ${name} failed (kept non-blocking)"
    fi
}

# upstream layout: the SDK lives in sdk/ and the cargo workspace root is the repo root.
# Rows removed in the migration: core/native+e2ee, bindings-ffi ...+e2ee,
# uk-sdk-crypto/* and bindings-wasm ...+e2ee-runtime-sqlite-wasm (the e2ee and
# uk-sdk-crypto features were removed, UX-60).
echo "[FEATURE-MATRIX] workspace: ${WORKSPACE_DIR}"
cd "${WORKSPACE_DIR}"

if ! rustup target list --installed | grep -q '^wasm32-unknown-unknown$'; then
    echo "[FEATURE-MATRIX] installing target wasm32-unknown-unknown"
    rustup target add wasm32-unknown-unknown
fi

if [[ -f "$WASM_TOOLCHAIN_HELPER" ]]; then
    # shellcheck source=/dev/null
    source "$WASM_TOOLCHAIN_HELPER"
fi

if declare -f setup_wasm_toolchain >/dev/null 2>&1; then
    if setup_wasm_toolchain; then
        WASM_TOOLCHAIN_READY=true
    else
        echo "[FEATURE-MATRIX][WARN] wasm C toolchain auto-setup failed; sqlite-wasm optional checks may fail."
    fi
else
    if [[ -z "${CC_wasm32_unknown_unknown:-}" && -x "/opt/homebrew/opt/llvm/bin/clang" ]]; then
        export CC_wasm32_unknown_unknown="/opt/homebrew/opt/llvm/bin/clang"
    fi
    if [[ -z "${AR_wasm32_unknown_unknown:-}" && -x "/opt/homebrew/opt/llvm/bin/llvm-ar" ]]; then
        export AR_wasm32_unknown_unknown="/opt/homebrew/opt/llvm/bin/llvm-ar"
    fi
fi

if [[ -n "${CC_wasm32_unknown_unknown:-}" ]]; then
    echo "[FEATURE-MATRIX] wasm CC: ${CC_wasm32_unknown_unknown}"
fi

run_required \
    "updates/redb-require-inner-audit" \
    ./scripts/audit-redb-require-inner.sh

run_required \
    "core/default" \
    cargo check -p mp-sdk-core --lib

run_required \
    "core/native-tls/minimal" \
    cargo check -p mp-sdk-core --lib --no-default-features --features native-tls

run_required \
    "core/rustls-tls/minimal" \
    cargo check -p mp-sdk-core --lib --no-default-features --features rustls-tls

run_required \
    "core/native+client-storage-redb" \
    cargo check -p mp-sdk-core --lib --no-default-features --features native-tls,client-storage-redb

run_required \
    "core/native+client-storage-sqlite" \
    cargo check -p mp-sdk-core --lib --no-default-features --features native-tls,client-storage-sqlite

run_required \
    "core/native+client-storage-redb+client-storage-sqlite" \
    cargo check -p mp-sdk-core --lib --no-default-features --features native-tls,client-storage-redb,client-storage-sqlite

run_required \
    "core/wasm/js+client-storage-indexeddb" \
    cargo check -p mp-sdk-core --lib --target wasm32-unknown-unknown --no-default-features --features js,client-storage-indexeddb

run_optional \
    "core/wasm/js+sqlite+client-storage-indexeddb" \
    cargo check -p mp-sdk-core --lib --target wasm32-unknown-unknown --no-default-features --features js,sqlite,client-storage-indexeddb

run_optional \
    "core/wasm/js+client-storage-sqlite-wasm" \
    cargo check -p mp-sdk-core --lib --target wasm32-unknown-unknown --no-default-features --features js,client-storage-sqlite-wasm

run_required \
    "bindings-ffi/native+client-storage-redb" \
    cargo check -p mp-sdk-ffi --no-default-features --features native-tls,client-storage-redb

run_required \
    "bindings-ffi/native+client-storage-sqlite" \
    cargo check -p mp-sdk-ffi --no-default-features --features native-tls,client-storage-sqlite

run_required \
    "bindings-wasm/js+indexeddb+client-storage-indexeddb" \
    cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown --no-default-features --features js,indexeddb,client-storage-indexeddb,single-threaded

run_optional \
    "bindings-wasm/js+client-storage-sqlite-wasm" \
    cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown --no-default-features --features js,client-storage-sqlite-wasm,single-threaded

END_TS="$(date +%s)"
echo "[FEATURE-MATRIX] all required checks passed in $((END_TS - START_TS))s"
