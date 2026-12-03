#!/usr/bin/env bash
# Builds libmp_sdk_harmony.a (Rust, release) and libmp_sdk_napi.so for arm64-v8a and x86_64 (f7 task 4.3).
#   scripts/build-ohos.sh [out_dir]      default out_dir: <target>/ohos-napi/<abi>/libmp_sdk_napi.so
#   MP_HARMONY_KERNEL=real            build the platform SDK adapter (default: mock scaffold)
#   MP_HARMONY_KERNEL=real-im         build the platform SDK with application Wire2 support
# Needs the OpenHarmony native SDK (OHOS_NDK_HOME, exported by sdk/scripts/toolchain-env.sh) and the
# rustup targets aarch64-unknown-linux-ohos / x86_64-unknown-linux-ohos.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
# shellcheck source=/dev/null
source "$root/sdk/scripts/toolchain-env.sh"
: "${OHOS_NDK_HOME:?OpenHarmony native SDK not found (set OHOS_NDK_HOME)}"
# real-p2p-iroh adds the optional application P2P carrier to real-im.
case "${MP_HARMONY_KERNEL:-mock}" in
  mock) kernel_feature=mock-kernel ;;
  real) kernel_feature=real-kernel ;;
  real-im) kernel_feature=im ;;
  real-p2p-iroh) kernel_feature=p2p-iroh ;;
  *) echo "MP_HARMONY_KERNEL must be mock, real, real-im or real-p2p-iroh" >&2; exit 2 ;;
esac
export CARGO_INCREMENTAL=0
target_dir="${CARGO_TARGET_DIR:-$root/target}"
out="${1:-$target_dir/ohos-napi}"
cmake_bin="$OHOS_NDK_HOME/build-tools/cmake/bin/cmake"
ninja_bin="$OHOS_NDK_HOME/build-tools/cmake/bin/ninja"
nm_bin="$OHOS_NDK_HOME/llvm/bin/llvm-nm"

for pair in aarch64-unknown-linux-ohos:arm64-v8a x86_64-unknown-linux-ohos:x86_64; do
  rust_target="${pair%%:*}"; abi="${pair##*:}"
  echo "== $rust_target ($abi)"
  (cd "$root" && cargo build --release -p mp-sdk-harmony --target "$rust_target" \
    --no-default-features --features "$kernel_feature")
  lib="$target_dir/$rust_target/release/libmp_sdk_harmony.a"
  # llvm-nm exits non-zero on the archive's symbol-less members; only the listing matters.
  syms="$("$nm_bin" --defined-only "$lib" 2>/dev/null || true)"
  for sym in mp_sdk_ffi_create mp_sdk_ffi_free mp_sdk_ffi_bridge_invoke mp_sdk_ffi_bridge_subscribe \
             mp_sdk_ffi_unsubscribe mp_sdk_ffi_prepare_launch mp_sdk_ffi_verify_launch_ticket \
             mp_sdk_ffi_close_launch_ticket mp_sdk_ffi_bind_app mp_sdk_ffi_app_session_json \
             mp_sdk_ffi_unbind_app mp_sdk_ffi_on_host_logout mp_sdk_ffi_native_account_invoke \
             mp_sdk_ffi_update_host_user_token \
             mp_sdk_ffi_app_im_invoke mp_sdk_ffi_app_im_subscribe \
             mp_sdk_ffi_app_p2p_invoke mp_sdk_ffi_app_p2p_subscribe \
             mp_sdk_ffi_ticket_of mp_sdk_ffi_readiness_json mp_sdk_ffi_shutdown mp_sdk_ffi_free_string; do
    grep -q " T $sym$" <<<"$syms" || { echo "missing $sym in $lib" >&2; exit 1; }
  done
  build="$target_dir/ohos-napi-build/$abi"
  "$cmake_bin" -S "$here/napi" -B "$build" -G Ninja -DCMAKE_MAKE_PROGRAM="$ninja_bin" \
    -DCMAKE_TOOLCHAIN_FILE="$OHOS_NDK_HOME/build/cmake/ohos.toolchain.cmake" \
    -DOHOS_ARCH="$abi" -DOHOS_STL=c++_static -DCMAKE_BUILD_TYPE=Release -DMP_RUST_LIB="$lib" >/dev/null
  "$cmake_bin" --build "$build"
  mkdir -p "$out/$abi"
  # Ship a stripped copy (debug info stays in the build dir for symbolization).
  "$OHOS_NDK_HOME/llvm/bin/llvm-strip" --strip-unneeded -o "$out/$abi/libmp_sdk_napi.so" "$build/libmp_sdk_napi.so"
  echo "-> $out/$abi/libmp_sdk_napi.so"
done
