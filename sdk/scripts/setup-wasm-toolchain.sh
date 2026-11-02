#!/bin/bash

# Shared helper for configuring clang toolchain required by wasm C dependencies
# (for example sqlite-wasm-rs) via CC_wasm32_unknown_unknown.

wasm_compiler_supports_target() {
    local compiler="$1"

    if [ -z "$compiler" ] || [ ! -x "$compiler" ]; then
        return 1
    fi

    local tmp_src
    local tmp_obj
    tmp_src=$(mktemp "${TMPDIR:-/tmp}/mp-wasm-clang-test-XXXXXX.c" 2>/dev/null || true)
    tmp_obj=$(mktemp "${TMPDIR:-/tmp}/mp-wasm-clang-test-XXXXXX.o" 2>/dev/null || true)

    if [ -z "$tmp_src" ] || [ -z "$tmp_obj" ]; then
        [ -n "$tmp_src" ] && rm -f "$tmp_src"
        [ -n "$tmp_obj" ] && rm -f "$tmp_obj"
        return 1
    fi

    cat > "$tmp_src" <<'EOF'
int mp_wasm_clang_probe = 0;
EOF

    if "$compiler" --target=wasm32-unknown-unknown -c "$tmp_src" -o "$tmp_obj" >/dev/null 2>&1; then
        rm -f "$tmp_src" "$tmp_obj"
        return 0
    fi

    rm -f "$tmp_src" "$tmp_obj"
    return 1
}

setup_wasm_toolchain() {
    if [ -n "${CC_wasm32_unknown_unknown:-}" ]; then
        if wasm_compiler_supports_target "$CC_wasm32_unknown_unknown"; then
            export TARGET_CC="${TARGET_CC:-$CC_wasm32_unknown_unknown}"
            if [ -n "${CXX_wasm32_unknown_unknown:-}" ]; then
                export TARGET_CXX="${TARGET_CXX:-$CXX_wasm32_unknown_unknown}"
            fi
            if [ -z "${AR_wasm32_unknown_unknown:-}" ]; then
                local companion_llvm_ar="${CC_wasm32_unknown_unknown%/clang}/llvm-ar"
                if [ -x "$companion_llvm_ar" ]; then
                    export AR_wasm32_unknown_unknown="$companion_llvm_ar"
                elif command -v llvm-ar >/dev/null 2>&1; then
                    export AR_wasm32_unknown_unknown="$(command -v llvm-ar)"
                fi
            fi
            if [ -n "${AR_wasm32_unknown_unknown:-}" ]; then
                export TARGET_AR="${TARGET_AR:-$AR_wasm32_unknown_unknown}"
            fi
            echo "[INFO] Using existing wasm C compiler: $CC_wasm32_unknown_unknown"
            if [ -n "${AR_wasm32_unknown_unknown:-}" ]; then
                echo "[INFO] Using wasm archiver: $AR_wasm32_unknown_unknown"
            fi
            return 0
        fi
        echo "[WARN] CC_wasm32_unknown_unknown is set but does not support wasm32: $CC_wasm32_unknown_unknown" >&2
    fi

    local clang_candidates=(
        "/opt/homebrew/opt/llvm/bin/clang"
        "/usr/local/opt/llvm/bin/clang"
    )

    if command -v clang >/dev/null 2>&1; then
        clang_candidates+=("$(command -v clang)")
    fi

    # Some CI images expose versioned clang binaries (for example clang-18)
    # without an unversioned `clang` shim.
    local clang_version
    for clang_version in 20 19 18 17 16 15 14 13 12 11 10; do
        local versioned_clang="clang-$clang_version"
        if command -v "$versioned_clang" >/dev/null 2>&1; then
            clang_candidates+=("$(command -v "$versioned_clang")")
        fi
    done

    local clang_path=""
    for candidate in "${clang_candidates[@]}"; do
        if wasm_compiler_supports_target "$candidate"; then
            clang_path="$candidate"
            break
        fi
    done

    if [ -z "$clang_path" ]; then
        echo "[ERROR] No clang with wasm32-unknown-unknown target support found" >&2
        echo "[ERROR] Please install LLVM clang (for example: brew install llvm)" >&2
        return 1
    fi

    local clangxx_path="${clang_path%/clang}/clang++"

    export CC_wasm32_unknown_unknown="$clang_path"
    export TARGET_CC="$clang_path"

    if [ -x "$clangxx_path" ]; then
        export CXX_wasm32_unknown_unknown="$clangxx_path"
        export TARGET_CXX="$clangxx_path"
    fi

    local llvm_ar_path="${clang_path%/clang}/llvm-ar"
    if [ -x "$llvm_ar_path" ]; then
        export AR_wasm32_unknown_unknown="$llvm_ar_path"
    elif [ -z "${AR_wasm32_unknown_unknown:-}" ] && command -v llvm-ar >/dev/null 2>&1; then
        export AR_wasm32_unknown_unknown="$(command -v llvm-ar)"
    fi
    if [ -n "${AR_wasm32_unknown_unknown:-}" ]; then
        export TARGET_AR="$AR_wasm32_unknown_unknown"
    fi

    echo "[INFO] Using wasm C compiler: $CC_wasm32_unknown_unknown"
    if [ -n "${CXX_wasm32_unknown_unknown:-}" ]; then
        echo "[INFO] Using wasm C++ compiler: $CXX_wasm32_unknown_unknown"
    fi
    if [ -n "${AR_wasm32_unknown_unknown:-}" ]; then
        echo "[INFO] Using wasm archiver: $AR_wasm32_unknown_unknown"
    fi

    return 0
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    setup_wasm_toolchain
fi
