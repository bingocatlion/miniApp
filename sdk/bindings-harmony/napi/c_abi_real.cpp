// Binds mp_napi::CAbi to the real Rust C ABI (libmp_sdk_harmony.a, see include/mp_sdk.h).
#include "core/mp_napi_core.h"

namespace mp_napi {

CAbi RealCAbi() {
  return CAbi{
      &mp_sdk_ffi_create,       &mp_sdk_ffi_free,          &mp_sdk_ffi_bridge_invoke,
      &mp_sdk_ffi_bridge_subscribe, &mp_sdk_ffi_unsubscribe, &mp_sdk_ffi_prepare_launch,
      &mp_sdk_ffi_verify_launch_ticket, &mp_sdk_ffi_ticket_of, &mp_sdk_ffi_readiness_json,
      &mp_sdk_ffi_shutdown,     &mp_sdk_ffi_free_string,
      &mp_sdk_ffi_close_launch_ticket, &mp_sdk_ffi_bind_app, &mp_sdk_ffi_app_session_json,
      &mp_sdk_ffi_unbind_app, &mp_sdk_ffi_on_host_logout,
      &mp_sdk_ffi_app_im_invoke, &mp_sdk_ffi_app_im_subscribe,
      &mp_sdk_ffi_app_p2p_invoke, &mp_sdk_ffi_app_p2p_subscribe,
      &mp_sdk_ffi_native_account_invoke,
      &mp_sdk_ffi_update_host_user_token,
  };
}

}  // namespace mp_napi
