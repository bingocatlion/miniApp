//! Owl SDK HarmonyOS binding (`bindings.md` §6).
//!
//! This crate is the Rust half of `C ABI → NAPI → ArkTS`: it re-exports the shared
//! `mp_sdk_ffi_*` C ABI from `mp-sdk-c-abi-core` and is built as a staticlib for
//! `aarch64-unknown-linux-ohos` / `x86_64-unknown-linux-ohos`; `napi/CMakeLists.txt` links it into
//! `libmp_sdk_napi.so`. The C header is `include/mp_sdk.h` (cbindgen, drift-checked by
//! `scripts/check-header.sh`). Blocking executor waits are banned under this directory (CI grep gate, bindings.md §10).

pub use mp_sdk_c_abi_core::*;

/// Names of the C ABI symbols `libmp_sdk_napi.so` links against (checked by `scripts/build-ohos.sh`
/// with `llvm-nm` on the staticlib). `#[no_mangle]` exports of `mp-sdk-c-abi-core` are kept in the
/// staticlib because they are reachable through the `pub use` above.
pub const C_ABI_SYMBOLS: [&str; 22] = [
    "mp_sdk_ffi_create",
    "mp_sdk_ffi_free",
    "mp_sdk_ffi_bridge_invoke",
    "mp_sdk_ffi_bridge_subscribe",
    "mp_sdk_ffi_unsubscribe",
    "mp_sdk_ffi_prepare_launch",
    "mp_sdk_ffi_verify_launch_ticket",
    "mp_sdk_ffi_close_launch_ticket",
    "mp_sdk_ffi_bind_app",
    "mp_sdk_ffi_app_session_json",
    "mp_sdk_ffi_unbind_app",
    "mp_sdk_ffi_on_host_logout",
    "mp_sdk_ffi_native_account_invoke",
    "mp_sdk_ffi_update_host_user_token",
    "mp_sdk_ffi_app_im_invoke",
    "mp_sdk_ffi_app_im_subscribe",
    "mp_sdk_ffi_app_p2p_invoke",
    "mp_sdk_ffi_app_p2p_subscribe",
    "mp_sdk_ffi_ticket_of",
    "mp_sdk_ffi_readiness_json",
    "mp_sdk_ffi_shutdown",
    "mp_sdk_ffi_free_string",
];

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = include_str!("../include/mp_sdk.h");

    #[test]
    fn header_declares_every_c_abi_symbol() {
        for name in C_ABI_SYMBOLS {
            assert!(
                HEADER.contains(&format!("{name}(")),
                "{name} missing from mp_sdk.h"
            );
        }
    }

    #[test]
    fn header_declares_the_callback_typedefs_and_opaque_handle() {
        for decl in [
            "typedef struct MpSdkHandle MpSdkHandle;",
            "typedef void (*mp_result_cb)(uint64_t req_id, int32_t code, const char *json, void *user);",
            "typedef void (*mp_event_cb)(uint64_t sub_id, const char *json, void *user);",
            "typedef int32_t (*mp_port_cb)(const char *port, const char *req_json, char **resp_json, void *user);",
        ] {
            assert!(HEADER.contains(decl), "{decl}");
        }
    }
}
