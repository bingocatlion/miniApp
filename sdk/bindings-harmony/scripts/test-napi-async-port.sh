#!/usr/bin/env bash
# Locally verify the same N-API glue and real Rust C ABI on macOS in Node.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
rust_lib="${1:?pass the host libmp_sdk_harmony.a built with real-kernel}"
if [[ -n "${MP_TEST_HARMONY_NATIVE_ACCOUNT_TEST:-}" && -z "${TSC:-}" ]]; then
  echo "set TSC to compile the Harmony host wrapper for the native account contract" >&2
  exit 2
fi
if [[ "${MP_TEST_HARMONY_DELISTED:-}" == 1 && ( -z "${TSC:-}" || -z "${DIMINA_HARMONY_ROOT:-}" ) ]]; then
  echo "set TSC and DIMINA_HARMONY_ROOT for the signed Harmony delisting contract" >&2
  exit 2
fi
if [[ "${MP_TEST_HARMONY_BR06:-}" == 1 && ( -z "${TSC:-}" || -z "${DIMINA_HARMONY_ROOT:-}" ) ]]; then
  echo "set TSC and DIMINA_HARMONY_ROOT for the Harmony BR-06 benchmark" >&2
  exit 2
fi
node_include="${NODE_INCLUDE_DIR:-$(node -p 'require("node:path").resolve(process.execPath, "../../include/node")')}"
[[ -f "$rust_lib" && -f "$node_include/node_api.h" ]] || {
  echo "need the real host static library and Node headers (NODE_INCLUDE_DIR)" >&2
  exit 2
}

stage="$(mktemp -d "${TMPDIR:-/tmp}/mp-napi-async-port.XXXXXX")"
trap 'rm -r "$stage"' EXIT
mkdir -p "$stage/include/napi"
printf '#include <node_api.h>\n' > "$stage/include/napi/native_api.h"
"${CXX:-clang++}" -std=c++17 -Wall -Wextra -Werror -Wno-deprecated-declarations \
  -bundle -undefined dynamic_lookup -I"$stage/include" -I"$node_include" \
  -I"$here/include" -I"$here/napi" "$here/napi/mp_sdk_napi.cpp" \
  "$here/napi/core/mp_napi_core.cpp" "$here/napi/c_abi_real.cpp" "$rust_lib" \
  -framework CoreFoundation -framework Security -framework SystemConfiguration -o "$stage/mp_sdk_napi.node"

export MP_TEST_HARMONY_NAPI_MODULE="$stage/mp_sdk_napi.node"
MP_TEST_HARMONY_SDK_MODULE= node --test "$here/napi/tests/async-port.mjs"

# TSC optionally checks the ETS wrapper's TypeScript subset and exercises the same
# wrapper through the addon. It does not replace the ArkTS/Hvigor build.
if [[ -n "${TSC:-}" ]]; then
  mkdir -p "$stage/ts/node_modules/libmp_sdk_napi.so"
  cp "$here/ets/MpSdk.ets" "$stage/ts/MpSdk.ts"
  cp "$here/ets/types/libmp_sdk_napi/index.d.ts" "$stage/ts/node_modules/libmp_sdk_napi.so/"
  printf 'export declare class HarmonySecureStorage { handlePort(port: string, req: string): string | null | undefined; }\n' \
    > "$stage/ts/HarmonySecureStorage.d.ts"
  printf 'module.exports = require(process.env.MP_TEST_HARMONY_NAPI_MODULE)\n' \
    > "$stage/ts/node_modules/libmp_sdk_napi.so/index.js"
  "$TSC" --strict --target ES2022 --module commonjs --esModuleInterop \
    --outDir "$stage/ts/build" "$stage/ts/MpSdk.ts"
  MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" node --test "$here/napi/tests/async-port.mjs"
  if [[ "${MP_TEST_HARMONY_APPS:-}" == 1 ]]; then
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" node --test "$here/napi/tests/app-session.mjs"
  fi
  if [[ -n "${MP_TEST_HARMONY_NATIVE_ACCOUNT_TEST:-}" ]]; then
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" \
      "$MP_TEST_HARMONY_NATIVE_ACCOUNT_TEST" --include-ignored --exact \
      native_account_live::wire2::should_exchange_wire2_messages_after_harmony_native_account_login --nocapture
  fi
  if [[ -n "${MP_TEST_HARMONY_WSS_TEST:-}" ]]; then
    wire2_case=should_reconnect_bound_harmony_im_over_wss
    if [[ -n "${MP_TEST_F7_IM_WEB_DEMO:-}" ]]; then
      wire2_case=should_exchange_bound_harmony_and_web_host_im_through_standalone_gateway
    fi
    if [[ "${MP_TEST_HARMONY_DEMO:-}" == 1 || -n "${MP_TEST_F7_IM_WEB_DEMO:-}" ]]; then
      mkdir -p "$stage/ts/node_modules/@mp/sdk"
      printf "export * from '../../../MpSdk'\n" > "$stage/ts/node_modules/@mp/sdk/index.d.ts"
      cp "$here/../../examples/host-demo/harmony/entry/src/main/ets/host/HostImController.ets" "$stage/ts/HostImController.ts"
      "$TSC" --strict --target ES2022 --module commonjs --esModuleInterop \
        --outDir "$stage/ts/build" "$stage/ts/HostImController.ts"
      export MP_TEST_HARMONY_DEMO_MODULE="$stage/ts/build/HostImController.js"
    fi
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" \
      MP_TEST_F7_IM_HARMONY="$here/napi/tests/bound-im.mjs" \
      "$MP_TEST_HARMONY_WSS_TEST" --ignored --exact "$wire2_case" --nocapture
  fi
  if [[ -n "${MP_TEST_HARMONY_P2P_TEST:-}" ]]; then
    if [[ "${MP_TEST_HARMONY_P2P_DEMO:-}" == 1 || "${MP_TEST_HARMONY_P2P_PANEL:-}" == 1 ]]; then
      mkdir -p "$stage/ts/node_modules/@mp/sdk"
      printf "export * from '../../../MpSdk'\n" > "$stage/ts/node_modules/@mp/sdk/index.d.ts"
      demo_host="$here/../../examples/host-demo/harmony/entry/src/main/ets/host"
      cp "$demo_host/HostP2pSession.ets" "$stage/ts/HostP2pSession.ts"
      cp "$demo_host/HostP2pPayload.ets" "$stage/ts/HostP2pPayload.ts"
      demo_module="HostP2pSession.ts"
      if [[ "${MP_TEST_HARMONY_P2P_PANEL:-}" == 1 ]]; then
        cp "$demo_host/HostP2pController.ets" "$stage/ts/HostP2pController.ts"
        demo_module="HostP2pController.ts"
        export MP_TEST_HARMONY_P2P_PANEL_MODULE="$stage/ts/build/HostP2pController.js"
      fi
      "$TSC" --strict --target ES2022 --module commonjs --esModuleInterop \
        --outDir "$stage/ts/build" "$stage/ts/$demo_module"
      export MP_TEST_HARMONY_P2P_DEMO_MODULE="$stage/ts/build/HostP2pSession.js"
    fi
    cat > "$stage/loopback.sb" <<'POLICY'
(version 1)
(allow default)
(deny network-outbound (require-not (remote ip "localhost:*")))
POLICY
    cat > "$stage/p2p-probe" <<'PROBE'
#!/usr/bin/env bash
set -euo pipefail
exec /usr/bin/sandbox-exec -f "$MP_TEST_HARMONY_P2P_SANDBOX" "$MP_TEST_HARMONY_P2P_PROBE" "$@"
PROBE
    chmod +x "$stage/p2p-probe"
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" \
      MP_TEST_HARMONY_P2P_SANDBOX="$stage/loopback.sb" \
      MP_TEST_HARMONY_P2P_PROBE="$here/napi/tests/bound-p2p.mjs" \
      MP_TEST_F7_HARMONY_P2P_PANEL="${MP_TEST_HARMONY_P2P_PANEL:-0}" \
      MP_TEST_F6_P2P_LISTENER="$stage/p2p-probe" \
      "$MP_TEST_HARMONY_P2P_TEST" --exact should_register_a_certified_p2p_endpoint_from_the_bound_sdk --nocapture
  fi
  if [[ "${MP_TEST_HARMONY_PUBLISHED:-}" == 1 ]]; then
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" node --test "$here/napi/tests/published-launch.mjs"
  fi
  if [[ "${MP_TEST_HARMONY_DELISTED:-}" == 1 ]]; then
    MP_TEST_HARMONY_SDK_MODULE="$stage/ts/build/MpSdk.js" node --test "$here/napi/tests/mini-program-launch.mjs"
  fi
  if [[ -n "${DIMINA_HARMONY_ROOT:-}" ]]; then
    MP_TEST_HARMONY_STAGE="$stage/ts" node --test "$here/napi/tests/ext-modules.mjs"
  fi
fi
