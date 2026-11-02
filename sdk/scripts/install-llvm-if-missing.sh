#!/bin/bash
set -euo pipefail

# Installs clang/lld only when either tool is missing.
# This is intended for Linux CI jobs that compile wasm C dependencies.

if command -v clang >/dev/null 2>&1 && command -v ld.lld >/dev/null 2>&1; then
    echo "[INFO] LLVM toolchain already available (clang + ld.lld)"
    exit 0
fi

if [ "$(uname -s)" != "Linux" ]; then
    echo "[WARN] Missing clang/lld and automatic installation is only supported on Linux; skipping auto install on this platform"
    exit 0
fi

if ! command -v apt-get >/dev/null 2>&1; then
    echo "[ERROR] Missing clang/lld and apt-get is not available for auto installation" >&2
    exit 1
fi

APT_PREFIX=()
if command -v sudo >/dev/null 2>&1; then
    APT_PREFIX=(sudo)
fi

echo "[INFO] Installing LLVM toolchain (clang + lld)"
"${APT_PREFIX[@]}" apt-get update
"${APT_PREFIX[@]}" apt-get install -y --no-install-recommends clang lld

if ! command -v clang >/dev/null 2>&1 || ! command -v ld.lld >/dev/null 2>&1; then
    echo "[ERROR] LLVM toolchain installation finished but clang/ld.lld is still unavailable" >&2
    exit 1
fi

echo "[INFO] LLVM toolchain installation completed"
