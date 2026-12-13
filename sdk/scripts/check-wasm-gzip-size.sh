#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_DIR="$(dirname "$SCRIPT_DIR")"
BINDINGS_DIR="${1:-$WORKSPACE_DIR/bindings-wasm}"

WASM_GZIP_MAX_BYTES="${WASM_GZIP_MAX_BYTES:-2097152}"
WASM_RAW_MAX_BYTES="${WASM_RAW_MAX_BYTES:-16777216}"
WASM_SIZE_STRICT="${WASM_SIZE_STRICT:-false}"

TARGET_DIRS=(
  "pkg-web"
  "pkg-nodejs"
  "pkg-bundler"
  "pkg-no-modules"
  "pkg"
)

format_bytes() {
  local bytes="$1"
  local kib=$((bytes / 1024))
  local mib=$((bytes / 1024 / 1024))

  if [[ "$mib" -gt 0 ]]; then
    echo "${bytes} bytes (${mib} MiB, ${kib} KiB)"
  else
    echo "${bytes} bytes (${kib} KiB)"
  fi
}

echo "[INFO] check-wasm-gzip-size: start"
echo "[INFO] wasm gzip max bytes: ${WASM_GZIP_MAX_BYTES}"
echo "[INFO] wasm raw max bytes: ${WASM_RAW_MAX_BYTES}"
echo "[INFO] wasm size strict: ${WASM_SIZE_STRICT}"

if ! command -v gzip >/dev/null 2>&1; then
  if [[ "$WASM_SIZE_STRICT" == "true" ]]; then
    echo "[ERROR] gzip is required for strict WASM size validation" >&2
    exit 1
  fi
  echo "[WARN] gzip not found; skipping WASM gzipped size validation" >&2
  exit 0
fi

failed=0
checked=0

for target_dir in "${TARGET_DIRS[@]}"; do
  wasm_file="$BINDINGS_DIR/$target_dir/mp_sdk_wasm_bg.wasm"
  if [[ ! -f "$wasm_file" ]]; then
    echo "[ERROR] missing WASM binary for ${target_dir}: ${wasm_file}" >&2
    failed=1
    continue
  fi

  checked=$((checked + 1))
  raw_size="$(wc -c < "$wasm_file" | tr -d '[:space:]')"
  if [[ "$raw_size" -le "$WASM_RAW_MAX_BYTES" ]]; then
    echo "[INFO] ${target_dir}: raw size within limit: $(format_bytes "$raw_size") <= ${WASM_RAW_MAX_BYTES} bytes"
  else
    echo "[ERROR] ${target_dir}: raw size exceeds limit: $(format_bytes "$raw_size") > ${WASM_RAW_MAX_BYTES} bytes" >&2
    failed=1
  fi

  gzip_size="$(gzip -c "$wasm_file" | wc -c | tr -d '[:space:]')"
  if [[ "$gzip_size" -le "$WASM_GZIP_MAX_BYTES" ]]; then
    echo "[INFO] ${target_dir}: gzipped size within limit: $(format_bytes "$gzip_size") <= ${WASM_GZIP_MAX_BYTES} bytes"
  else
    echo "[WARN] ${target_dir}: gzipped size exceeds limit: $(format_bytes "$gzip_size") > ${WASM_GZIP_MAX_BYTES} bytes" >&2
    if [[ "$WASM_SIZE_STRICT" == "true" ]]; then
      failed=1
    fi
  fi
done

if [[ "$checked" -eq 0 ]]; then
  echo "[ERROR] no WASM binaries were checked" >&2
  exit 1
fi

if [[ "$failed" -ne 0 ]]; then
  if [[ "$WASM_SIZE_STRICT" == "true" ]]; then
    echo "[ERROR] check-wasm-gzip-size: failed in strict mode" >&2
  else
    echo "[ERROR] check-wasm-gzip-size: missing required WASM release artifacts" >&2
  fi
  exit 1
fi

echo "[INFO] check-wasm-gzip-size: passed"
