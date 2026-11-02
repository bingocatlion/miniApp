#!/usr/bin/env bash
# Host (macOS / Linux) tests for f7 group 4: Rust C ABI tests + NAPI core C++ tests, optionally under ASan.
#   scripts/test-host.sh            debug run
#   scripts/test-host.sh --asan     C++ tests with -fsanitize=address (Rust side: see below)
# Rust ASan needs a nightly toolchain (-Zsanitizer=address); it runs only when `cargo +nightly` exists.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
asan=OFF; [[ "${1:-}" == "--asan" ]] && asan=ON
export CARGO_INCREMENTAL=0
target_dir="${CARGO_TARGET_DIR:-$root/target}"

echo "== cargo test (C ABI + staticlib crate)"
(cd "$root" && cargo test -p mp-sdk-c-abi-core -p mp-sdk-harmony)

echo "== host staticlib for the C++ integration test"
(cd "$root" && cargo build -p mp-sdk-harmony)
rust_lib="$target_dir/debug/libmp_sdk_harmony.a"

asan_rt=""
if [[ $asan == ON && "$(uname)" == Darwin ]]; then
  # Apple clang's ASan runtime hangs at startup on recent macOS; use the toolchain's compiler-rt build.
  asan_rt="$(ls "$(rustc --print sysroot)"/lib/rustlib/*/lib/librustc-*_rt.asan.dylib 2>/dev/null | head -1)"
fi
build="$target_dir/mp-napi-host-$([[ $asan == ON ]] && echo asan || echo plain)"
cmake -S "$here/napi" -B "$build" -DMP_NAPI_HOST_TESTS=ON -DMP_ASAN=$asan -DMP_ASAN_RUNTIME="$asan_rt" \
  -DMP_RUST_LIB="$rust_lib" >/dev/null
cmake --build "$build" -j >/dev/null
# LeakSanitizer is not available on macOS (detect_leaks is ignored there); it runs on Linux CI.
export ASAN_OPTIONS="${ASAN_OPTIONS:-halt_on_error=1:detect_stack_use_after_return=1}"
"$build/mp_napi_core_test"
"$build/mp_napi_integration_test"

if [[ $asan == ON ]]; then
  if rustup toolchain list | grep -q nightly; then
    echo "== Rust ASan (nightly)"
    host="$(rustc -vV | sed -n 's/^host: //p')"
    (cd "$root" && RUSTFLAGS="-Zsanitizer=address" cargo +nightly test -Zbuild-std --target "$host" -p mp-sdk-c-abi-core)
  else
    echo "== Rust ASan skipped: no nightly toolchain installed (pending)"
  fi
fi
