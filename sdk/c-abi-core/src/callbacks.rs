//! C callback types and the exactly-once [`Completion`].

#![allow(non_camel_case_types)]

use crate::error::{codes, FfiError};
use crate::strings::to_cstring;
use std::ffi::c_void;
use std::os::raw::c_char;

/// Result callback: `code = 0` success (`json` = result), otherwise `json` = fail body.
/// `json` is borrowed for the duration of the call.
pub type mp_result_cb =
    Option<unsafe extern "C" fn(req_id: u64, code: i32, json: *const c_char, user: *mut c_void)>;

/// Event callback for a subscription; `json` is borrowed for the duration of the call.
pub type mp_event_cb =
    Option<unsafe extern "C" fn(sub_id: u64, json: *const c_char, user: *mut c_void)>;

/// Host Port callback (SecureStorage / VirtualPathResolver), called synchronously on the SDK
/// blocking pool. Returns 0 on success and may set `*resp_json` to a `malloc`-allocated UTF-8 JSON
/// string (the SDK frees it with `free`); leaving it null means "no value". A non-zero return is an
/// error code.
pub type mp_port_cb = Option<
    unsafe extern "C" fn(
        port: *const c_char,
        req_json: *const c_char,
        resp_json: *mut *mut c_char,
        user: *mut c_void,
    ) -> i32,
>;

/// Opaque caller pointer carried back to callbacks. The caller guarantees it stays valid and is
/// usable from any thread until its callbacks are done.
#[derive(Debug, Clone, Copy)]
pub struct UserData(pub *mut c_void);

// SAFETY: the pointer is never dereferenced by Rust; the C caller owns its thread-safety contract
// (documented in mp_sdk.h).
unsafe impl Send for UserData {}
// SAFETY: see above.
unsafe impl Sync for UserData {}

/// Result outcome handed to a [`Completion`]: `Ok(json)` or `Err((code, fail_json))`.
pub type Outcome = Result<String, (i32, String)>;

/// One pending `mp_result_cb` invocation that fires exactly once.
///
/// Consuming methods fire the callback; dropping an unfired completion (including during a panic
/// unwind) fires `1000` so the caller's `req_id` table never leaks an entry.
pub struct Completion {
    req_id: u64,
    cb: unsafe extern "C" fn(u64, i32, *const c_char, *mut c_void),
    user: UserData,
    fired: bool,
}

impl Completion {
    /// Wraps a non-null result callback.
    pub fn new(
        req_id: u64,
        cb: unsafe extern "C" fn(u64, i32, *const c_char, *mut c_void),
        user: UserData,
    ) -> Self {
        Self {
            req_id,
            cb,
            user,
            fired: false,
        }
    }

    /// The request id this completion answers.
    pub fn req_id(&self) -> u64 {
        self.req_id
    }

    /// Fires `code = 0` with `json`.
    pub fn resolve(mut self, json: &str) {
        self.fire(codes::OK, json);
    }

    /// Fires a failure with an already-formatted fail body.
    pub fn reject(mut self, code: i32, fail_json: &str) {
        let code = if code == codes::OK {
            codes::GENERAL
        } else {
            code
        };
        self.fire(code, fail_json);
    }

    /// Fires a plain (non-bridge) failure body for `err`.
    pub fn reject_err(self, err: &FfiError) {
        let body = err.to_json();
        self.reject(err.code, &body);
    }

    /// Fires according to `outcome`.
    pub fn complete(self, outcome: Outcome) {
        match outcome {
            Ok(json) => self.resolve(&json),
            Err((code, json)) => self.reject(code, &json),
        }
    }

    fn fire(&mut self, code: i32, json: &str) {
        if self.fired {
            return;
        }
        self.fired = true;
        tracing::debug!(target: "mp_sdk_c_abi", req_id = self.req_id, code, "result callback");
        let c = to_cstring(json);
        // SAFETY: `cb` is a non-null C function pointer supplied by the caller with this signature;
        // `c` outlives the call.
        unsafe { (self.cb)(self.req_id, code, c.as_ptr(), self.user.0) };
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if !self.fired {
            let err = FfiError::general("completion_dropped");
            self.fire(err.code, &err.to_json());
        }
    }
}

/// Destination of subscription events (`mp_event_cb` + user data).
#[derive(Clone, Copy)]
pub struct EventSink {
    cb: unsafe extern "C" fn(u64, *const c_char, *mut c_void),
    user: UserData,
}

impl EventSink {
    /// Wraps a non-null event callback.
    pub fn new(cb: unsafe extern "C" fn(u64, *const c_char, *mut c_void), user: UserData) -> Self {
        Self { cb, user }
    }

    /// Delivers one event JSON for `sub_id`.
    pub fn emit(&self, sub_id: u64, json: &str) {
        let c = to_cstring(json);
        // SAFETY: non-null caller-supplied callback; `c` outlives the call.
        unsafe { (self.cb)(sub_id, c.as_ptr(), self.user.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<(u64, i32, String)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn record(req_id: u64, code: i32, json: *const c_char, _u: *mut c_void) {
        let s = CStr::from_ptr(json).to_string_lossy().into_owned();
        SEEN.lock().expect("lock").push((req_id, code, s));
    }

    fn take(req_id: u64) -> Vec<(u64, i32, String)> {
        let mut seen = SEEN.lock().expect("lock");
        let (mine, rest): (Vec<_>, Vec<_>) = seen.drain(..).partition(|e| e.0 == req_id);
        *seen = rest;
        mine
    }

    #[test]
    fn resolve_fires_once_with_code_zero() {
        Completion::new(101, record, UserData(std::ptr::null_mut())).resolve("{}");
        let got = take(101);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, 0);
    }

    #[test]
    fn drop_without_fire_reports_general_error() {
        drop(Completion::new(102, record, UserData(std::ptr::null_mut())));
        let got = take(102);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, 1000);
        assert!(got[0].2.contains("completion_dropped"));
    }

    #[test]
    fn reject_with_zero_code_is_coerced_to_general() {
        Completion::new(103, record, UserData(std::ptr::null_mut())).reject(0, "{}");
        assert_eq!(take(103)[0].1, 1000);
    }

    #[test]
    fn panic_unwind_still_fires_once() {
        let r = std::panic::catch_unwind(|| {
            let _c = Completion::new(104, record, UserData(std::ptr::null_mut()));
            panic!("boom");
        });
        assert!(r.is_err());
        let got = take(104);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, 1000);
    }
}
