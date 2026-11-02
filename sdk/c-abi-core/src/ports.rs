//! Host Ports reached through `mp_port_cb` (SecureStorage, VirtualPathResolver).
//!
//! Port names and request / response JSON (all UTF-8):
//!
//! | port | request | response (`*resp_json`) |
//! |---|---|---|
//! | `secure_storage.get` | `{ns, key}` | `{value_b64}` or null when missing |
//! | `secure_storage.put` | `{ns, key, value_b64}` | null |
//! | `secure_storage.delete` | `{ns, key}` | null |
//! | `path.resolve` | `{app_id, virtual_path}` | `{path}` |
//! | `path.to_virtual` | `{app_id, path}` | `{virtual_path}` |

use crate::callbacks::{mp_port_cb, UserData};
use crate::error::{codes, FfiError};
use crate::strings::{read_str, to_cstring};
use crate::threading::{check_blocking_wait, ThreadPolicy};
use std::ffi::c_void;
use std::os::raw::c_char;

/// SecureStorage read.
pub const PORT_SECURE_STORAGE_GET: &str = "secure_storage.get";
/// SecureStorage write.
pub const PORT_SECURE_STORAGE_PUT: &str = "secure_storage.put";
/// SecureStorage delete.
pub const PORT_SECURE_STORAGE_DELETE: &str = "secure_storage.delete";
/// Virtual path → real path.
pub const PORT_PATH_RESOLVE: &str = "path.resolve";
/// Real path → virtual path.
pub const PORT_PATH_TO_VIRTUAL: &str = "path.to_virtual";

/// Synchronous access to host Ports. Implementations may block; callers must be on the blocking
/// pool (enforced by [`CPortBridge`]).
pub trait HostPorts: Send + Sync {
    /// Calls `port` with `req_json`. Output: `Ok(Some(json))`, `Ok(None)` (no value) or an error.
    fn call(&self, port: &str, req_json: &str) -> Result<Option<String>, FfiError>;
}

/// No host Ports were supplied to `create`; every call answers 9012 `port_unavailable`.
pub struct NoPorts;

impl HostPorts for NoPorts {
    fn call(&self, _port: &str, _req_json: &str) -> Result<Option<String>, FfiError> {
        Err(FfiError::surface_disabled("port_unavailable"))
    }
}

extern "C" {
    fn free(ptr: *mut c_void);
}

/// [`HostPorts`] backed by the C `mp_port_cb` passed to `mp_sdk_ffi_create`.
pub struct CPortBridge {
    cb: unsafe extern "C" fn(*const c_char, *const c_char, *mut *mut c_char, *mut c_void) -> i32,
    user: UserData,
    policy: ThreadPolicy,
}

impl CPortBridge {
    /// Wraps the C callback; `None` yields `None` (use [`NoPorts`]).
    pub fn from_c(cb: mp_port_cb, user: UserData, policy: ThreadPolicy) -> Option<Self> {
        cb.map(|cb| Self { cb, user, policy })
    }
}

impl HostPorts for CPortBridge {
    fn call(&self, port: &str, req_json: &str) -> Result<Option<String>, FfiError> {
        check_blocking_wait(self.policy, port)?;
        tracing::debug!(target: "mp_sdk_c_abi", port, "port call");
        let c_port = to_cstring(port);
        let c_req = to_cstring(req_json);
        let mut out: *mut c_char = std::ptr::null_mut();
        // SAFETY: caller-supplied callback with the declared signature; arguments outlive the call.
        let rc = unsafe { (self.cb)(c_port.as_ptr(), c_req.as_ptr(), &mut out, self.user.0) };
        let resp = if out.is_null() {
            Ok(None)
        } else {
            // SAFETY: the host promised a NUL-terminated malloc'ed string.
            let read = unsafe { read_str(out, "resp_json") };
            // SAFETY: allocated by the host with malloc, released exactly once here.
            unsafe { free(out.cast()) };
            read.map(Some)
        };
        tracing::debug!(target: "mp_sdk_c_abi", port, rc, "port result");
        if rc != codes::OK {
            return Err(
                FfiError::new(rc, "port failed").with_details(serde_json::json!({ "port": port }))
            );
        }
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::threading::spawn_blocking;
    use std::sync::mpsc;

    extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }

    unsafe extern "C" fn echo_port(
        _port: *const c_char,
        req: *const c_char,
        resp: *mut *mut c_char,
        _u: *mut c_void,
    ) -> i32 {
        let bytes = std::ffi::CStr::from_ptr(req).to_bytes_with_nul();
        let p = malloc(bytes.len()).cast::<u8>();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        *resp = p.cast();
        0
    }

    unsafe extern "C" fn failing_port(
        _p: *const c_char,
        _r: *const c_char,
        _o: *mut *mut c_char,
        _u: *mut c_void,
    ) -> i32 {
        9020
    }

    fn bridge(cb: mp_port_cb, policy: ThreadPolicy) -> CPortBridge {
        CPortBridge::from_c(cb, UserData(std::ptr::null_mut()), policy).expect("callback")
    }

    #[test]
    fn report_policy_returns_9030_off_pool() {
        let b = bridge(Some(echo_port), ThreadPolicy::Report);
        let err = b.call(PORT_SECURE_STORAGE_GET, "{}").expect_err("off pool");
        assert_eq!(err.code, 9030);
    }

    #[test]
    #[should_panic(expected = "BD-04")]
    fn panic_policy_asserts_off_pool() {
        let b = bridge(Some(echo_port), ThreadPolicy::Panic);
        let _ = b.call(PORT_SECURE_STORAGE_GET, "{}");
    }

    #[test]
    fn on_pool_call_returns_and_frees_response() {
        let (tx, rx) = mpsc::channel();
        spawn_blocking(move || {
            let b = bridge(Some(echo_port), ThreadPolicy::Panic);
            tx.send(b.call(PORT_SECURE_STORAGE_GET, r#"{"ns":"device"}"#))
                .expect("send");
        })
        .expect("spawn");
        assert_eq!(
            rx.recv().expect("recv"),
            Ok(Some(r#"{"ns":"device"}"#.into()))
        );
    }

    #[test]
    fn non_zero_rc_is_an_error() {
        let (tx, rx) = mpsc::channel();
        spawn_blocking(move || {
            let b = bridge(Some(failing_port), ThreadPolicy::Panic);
            tx.send(b.call(PORT_SECURE_STORAGE_PUT, "{}"))
                .expect("send");
        })
        .expect("spawn");
        assert_eq!(rx.recv().expect("recv").expect_err("rc").code, 9020);
    }

    #[test]
    fn missing_callback_yields_none_and_no_ports_is_9012() {
        assert!(
            CPortBridge::from_c(None, UserData(std::ptr::null_mut()), ThreadPolicy::Report)
                .is_none()
        );
        assert_eq!(NoPorts.call("x", "{}").expect_err("none").code, 9012);
    }
}
