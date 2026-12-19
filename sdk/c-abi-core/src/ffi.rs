//! The `extern "C"` surface (`mp_sdk_ffi_*`, `bindings.md` §6 / §7).
//!
//! Every function: checks pointers and UTF-8 (1001 / 9010 instead of UB), never lets a panic cross
//! the boundary (`catch_unwind`), and logs inputs / outputs at debug level with tokens scrubbed.
//! Callback-taking functions with a null callback do nothing (there is nowhere to report to).

pub use crate::callbacks::{mp_event_cb, mp_port_cb, mp_result_cb};
use crate::callbacks::{Completion, EventSink, UserData};
use crate::error::{codes, FfiError};
use crate::kernel::{kernel_factory, BridgeCall, SdkKernel};
use crate::ports::{CPortBridge, HostPorts, NoPorts};
use crate::strings::{into_c_string, read_opt_str, read_str, scrub};
use crate::threading::ThreadPolicy;
use std::ffi::{c_void, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::Arc;

const LOG: &str = "mp_sdk_c_abi";

/// Opaque SDK instance handle (`typedef struct MpSdkHandle MpSdkHandle;`).
pub struct MpSdkHandle {
    kernel: Arc<dyn SdkKernel>,
}

/// Runs `f`, converting a panic into `default` (panics must never unwind into C).
fn guard<R>(name: &str, default: R, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            tracing::error!(target: LOG, function = name, "panic caught at the C ABI boundary");
            default
        }
    }
}

/// Borrows the kernel behind a handle (null → `None`).
///
/// # Safety
/// `handle` must be null or a live pointer returned by `mp_sdk_ffi_create`.
unsafe fn kernel<'a>(handle: *mut MpSdkHandle) -> Option<&'a Arc<dyn SdkKernel>> {
    handle.as_ref().map(|h| &h.kernel)
}

/// Writes `value` to the optional out pointer `out` (caller frees with `mp_sdk_ffi_free_string`).
///
/// # Safety
/// `out` must be null or valid for one pointer write.
unsafe fn write_out(out: *mut *mut c_char, value: Option<String>) {
    if !out.is_null() {
        *out = value.map_or(ptr::null_mut(), into_c_string);
    }
}

/// Creates an SDK instance from `config_json`.
///
/// `ports` / `user` are the host Port callback (may be null: Ports then answer 9012). On failure
/// returns null and, when `err_json` is non-null, stores `{code, error_key, message, details}` there
/// (free with `mp_sdk_ffi_free_string`); on success `*err_json` is set to null.
///
/// # Safety
/// `config_json` must be null or a NUL-terminated string; `err_json` null or writable; `user`
/// must stay valid (and usable from any thread) until the handle is freed and any accepted
/// asynchronous operations using its Port callback have finished.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_create(
    config_json: *const c_char,
    ports: mp_port_cb,
    user: *mut c_void,
    err_json: *mut *mut c_char,
) -> *mut MpSdkHandle {
    let result = guard(
        "create",
        Err(FfiError::general("panic")),
        || -> Result<*mut MpSdkHandle, FfiError> {
            let config = read_str(config_json, "config_json")?;
            tracing::debug!(target: LOG, has_ports = ports.is_some(), "create");
            let host_ports: Arc<dyn HostPorts> =
                match CPortBridge::from_c(ports, UserData(user), ThreadPolicy::for_build()) {
                    Some(bridge) => Arc::new(bridge),
                    None => Arc::new(NoPorts),
                };
            create_with_host_ports(&config, host_ports)
        },
    );
    match result {
        Ok(handle) => {
            write_out(err_json, None);
            tracing::info!(target: LOG, "sdk instance created");
            handle
        }
        Err(e) => {
            tracing::info!(target: LOG, code = e.code, "sdk instance creation failed");
            write_out(err_json, Some(e.to_json()));
            ptr::null_mut()
        }
    }
}

/// Creates the shared opaque handle for bindings that marshal ports themselves.
/// The binding releases the returned handle with [`mp_sdk_ffi_free`].
pub fn create_with_host_ports(
    config: &str,
    ports: Arc<dyn HostPorts>,
) -> Result<*mut MpSdkHandle, FfiError> {
    let kernel = kernel_factory()(config, ports)?;
    Ok(Box::into_raw(Box::new(MpSdkHandle { kernel })))
}

/// Frees a handle (null is ignored). Pending callbacks may still fire afterwards; the caller keeps
/// their `user` pointers alive until then.
///
/// # Safety
/// `handle` must be null or returned by `mp_sdk_ffi_create` and not freed before.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_free(handle: *mut MpSdkHandle) {
    guard("free", (), || {
        if !handle.is_null() {
            tracing::debug!(target: LOG, "free");
            drop(Box::from_raw(handle));
        }
    });
}

/// Routes one bridge call. Returns immediately; `cb(req_id, code, json, user)` fires exactly once
/// (code 0 → result JSON, otherwise the bridge fail body). `platform_app_id` (nullable) is the appId
/// known to the platform shell and is cross-checked with `__mp.appId` / the ticket (1302).
///
/// # Safety
/// String arguments must be null or NUL-terminated; `handle` null or live; `user` valid until the
/// callback fired.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn mp_sdk_ffi_bridge_invoke(
    handle: *mut MpSdkHandle,
    req_id: u64,
    module: *const c_char,
    event: *const c_char,
    data_json: *const c_char,
    platform_app_id: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    let Some(cb) = cb else {
        tracing::warn!(target: LOG, req_id, "bridge_invoke without callback ignored");
        return;
    };
    guard("bridge_invoke", (), || {
        let done = Completion::new(req_id, cb, UserData(user));
        let event_name = read_opt_str(event, "event")
            .ok()
            .flatten()
            .unwrap_or_default();
        let fail = |done: Completion, e: FfiError| {
            let body = e.to_bridge_fail_json(&event_name, None);
            done.reject(e.code, &body);
        };
        let Some(kernel) = kernel(handle) else {
            return fail(done, FfiError::not_initialized());
        };
        let parsed = (|| -> Result<BridgeCall, FfiError> {
            Ok(BridgeCall {
                module: read_str(module, "module")?,
                event: read_str(event, "event")?,
                data_json: read_str(data_json, "data_json")?,
                platform_app_id: read_opt_str(platform_app_id, "platform_app_id")?,
            })
        })();
        match parsed {
            Ok(call) => {
                tracing::debug!(target: LOG, req_id, event = %call.event, "bridge_invoke");
                kernel.bridge_invoke(call, done);
            }
            Err(e) => fail(done, e),
        }
    });
}

/// Subscribes to `module` events for `ticket`. Output: a non-zero `sub_id`, or 0 on failure
/// (null / invalid arguments, unknown ticket, module not compiled, stopped instance).
///
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`]; `user` must stay valid until `mp_sdk_ffi_unsubscribe` returns.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_bridge_subscribe(
    handle: *mut MpSdkHandle,
    module: *const c_char,
    ticket: *const c_char,
    cb: mp_event_cb,
    user: *mut c_void,
) -> u64 {
    guard("bridge_subscribe", 0, || {
        let (Some(kernel), Some(cb)) = (kernel(handle), cb) else {
            return 0;
        };
        let (Ok(module), Ok(ticket)) = (read_str(module, "module"), read_str(ticket, "ticket"))
        else {
            return 0;
        };
        match kernel.bridge_subscribe(&module, &ticket, EventSink::new(cb, UserData(user))) {
            Ok(sub_id) => {
                tracing::debug!(target: LOG, module = %module, sub_id, "subscribed");
                sub_id
            }
            Err(e) => {
                tracing::debug!(target: LOG, module = %module, code = e.code, "subscribe refused");
                0
            }
        }
    })
}

/// Cancels a subscription. Idempotent, any thread; after it returns no event is delivered for
/// `sub_id`.
///
/// # Safety
/// `handle` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_unsubscribe(handle: *mut MpSdkHandle, sub_id: u64) {
    guard("unsubscribe", (), || {
        if let Some(kernel) = kernel(handle) {
            tracing::debug!(target: LOG, sub_id, "unsubscribe");
            kernel.unsubscribe(sub_id);
        }
    });
}

/// Launch preparation for `app_id`; `cb` fires once with `LaunchPlan` JSON or an error body.
///
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_prepare_launch(
    handle: *mut MpSdkHandle,
    req_id: u64,
    app_id: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    let Some(cb) = cb else {
        tracing::warn!(target: LOG, req_id, "prepare_launch without callback ignored");
        return;
    };
    guard("prepare_launch", (), || {
        let done = Completion::new(req_id, cb, UserData(user));
        let Some(kernel) = kernel(handle) else {
            return done.reject_err(&FfiError::not_initialized());
        };
        match read_str(app_id, "app_id") {
            Ok(app_id) => {
                tracing::debug!(target: LOG, req_id, app_id = %app_id, "prepare_launch");
                kernel.prepare_launch(&app_id, done);
            }
            Err(e) => done.reject_err(
                &FfiError::invalid_params(&["app_id"]).with_details(e.details.unwrap_or_default()),
            ),
        }
    });
}

/// Checks a launch ticket. Output: 0, 1302 (mismatch), 1001 (bad arguments) or 9010 (no handle /
/// stopped).
///
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_verify_launch_ticket(
    handle: *mut MpSdkHandle,
    ticket: *const c_char,
    app_id: *const c_char,
) -> i32 {
    guard("verify_launch_ticket", codes::GENERAL, || {
        let Some(kernel) = kernel(handle) else {
            return codes::NOT_INITIALIZED;
        };
        let (Ok(ticket), Ok(app_id)) = (read_str(ticket, "ticket"), read_str(app_id, "app_id"))
        else {
            return codes::INVALID_PARAMS;
        };
        let code = kernel
            .verify_launch_ticket(&ticket, &app_id)
            .map_or_else(|e| e.code, |()| codes::OK);
        tracing::debug!(target: LOG, ticket = %scrub(&ticket), code, "verify_launch_ticket");
        code
    })
}

/// Revokes one exact, canonical launch ticket and its application session. Returns the SDK code.
/// # Safety
/// `handle` must be null or live and strings null or NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_close_launch_ticket(
    handle: *mut MpSdkHandle,
    ticket: *const c_char,
    app_id: *const c_char,
) -> i32 {
    guard("close_launch_ticket", codes::GENERAL, || {
        let Some(kernel) = kernel(handle) else {
            return codes::NOT_INITIALIZED;
        };
        let (Ok(ticket), Ok(app_id)) = (read_str(ticket, "ticket"), read_str(app_id, "app_id"))
        else {
            return codes::INVALID_PARAMS;
        };
        let code = kernel
            .close_launch_ticket(&ticket, &app_id)
            .map_or_else(|error| error.code, |()| codes::OK);
        tracing::debug!(target: LOG, code, "close_launch_ticket");
        code
    })
}

/// Binds the admitted app using options JSON with `launch_ticket` and `host_user_token`.
/// Completes with `{"session_id":"…"}`. The native SDK instance owns the returned handle.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_bind_app(
    handle: *mut MpSdkHandle,
    req_id: u64,
    app_id: *const c_char,
    options_json: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request("bind_app", handle, req_id, cb, user, |kernel, done| match (
        read_str(app_id, "app_id"),
        read_str(options_json, "options_json"),
    ) {
        (Ok(app_id), Ok(options)) => kernel.bind_app(app_id, options, done),
        (Err(error), _) | (_, Err(error)) => done.reject_err(&error),
    });
}

/// Dispatches native account JSON from the trusted host and returns its result asynchronously.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_native_account_invoke(
    handle: *mut MpSdkHandle,
    req_id: u64,
    request_json: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "native_account_invoke",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| match read_str(request_json, "request_json") {
            Ok(request) => kernel.native_account_invoke(request, done),
            Err(error) => done.reject_err(&error),
        },
    );
}

/// Exchanges the trusted host's refreshed mapped token and returns an asynchronous result.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_update_host_user_token(
    handle: *mut MpSdkHandle,
    req_id: u64,
    token: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "update_host_user_token",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| match read_str(token, "host_user_token") {
            Ok(token) => kernel.update_host_user_token(token, done),
            Err(error) => done.reject_err(&error),
        },
    );
}

/// Reads the bound session without network work. Returns the SDK code and writes the
/// `app_id`, `user_ref` and `readiness` JSON on success, or an error JSON on rejection.
/// Frees the output with `mp_sdk_ffi_free_string`.
/// # Safety
/// `handle` must be null or live, `session_id` null or NUL-terminated, and `out_json` null or writable.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_app_session_json(
    handle: *mut MpSdkHandle,
    session_id: *const c_char,
    out_json: *mut *mut c_char,
) -> i32 {
    let result = guard("app_session_json", Err(FfiError::general("panic")), || {
        let kernel = kernel(handle).ok_or_else(FfiError::not_initialized)?;
        kernel.app_session_json(&read_str(session_id, "session_id")?)
    });
    match result {
        Ok(body) => {
            write_out(out_json, Some(body));
            codes::OK
        }
        Err(error) => {
            write_out(out_json, Some(error.to_json()));
            error.code
        }
    }
}

/// Runs a host-only IM command for the opaque bound app handle and completes with JSON.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_app_im_invoke(
    handle: *mut MpSdkHandle,
    req_id: u64,
    session_id: *const c_char,
    request_json: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "app_im_invoke",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| match (
            read_str(session_id, "session_id"),
            read_str(request_json, "request_json"),
        ) {
            (Ok(id), Ok(request)) => kernel.app_im_invoke(id, request, done),
            (Err(error), _) | (_, Err(error)) => done.reject_err(&error),
        },
    );
}

/// Subscribes to committed IM messages and writes the nonzero subscription ID on success.
/// Cancel through `mp_sdk_ffi_unsubscribe`.
/// # Safety
/// As [`mp_sdk_ffi_bridge_subscribe`]. `sub_id` must be null or writable.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_app_im_subscribe(
    handle: *mut MpSdkHandle,
    session_id: *const c_char,
    cb: mp_event_cb,
    user: *mut c_void,
    sub_id: *mut u64,
) -> i32 {
    guard("app_im_subscribe", codes::GENERAL, || {
        let (Some(cb), Some(sub_id)) = (cb, sub_id.as_mut()) else {
            return codes::INVALID_PARAMS;
        };
        *sub_id = 0;
        let Some(kernel) = kernel(handle) else {
            return codes::NOT_INITIALIZED;
        };
        let Ok(session_id) = read_str(session_id, "session_id") else {
            return codes::INVALID_PARAMS;
        };
        match kernel.app_im_subscribe(&session_id, EventSink::new(cb, UserData(user))) {
            Ok(id) => {
                *sub_id = id;
                codes::OK
            }
            Err(error) => error.code,
        }
    })
}

/// Runs a host-only P2P command for the opaque bound app handle and completes with JSON.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_app_p2p_invoke(
    handle: *mut MpSdkHandle,
    req_id: u64,
    session_id: *const c_char,
    request_json: *const c_char,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "app_p2p_invoke",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| match (
            read_str(session_id, "session_id"),
            read_str(request_json, "request_json"),
        ) {
            (Ok(id), Ok(request)) => kernel.app_p2p_invoke(id, request, done),
            (Err(error), _) | (_, Err(error)) => done.reject_err(&error),
        },
    );
}

/// Subscribes to application peer directory changes and writes the nonzero subscription ID on success.
/// Cancel through `mp_sdk_ffi_unsubscribe`.
/// # Safety
/// As [`mp_sdk_ffi_bridge_subscribe`]. `sub_id` must be null or writable.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_app_p2p_subscribe(
    handle: *mut MpSdkHandle,
    session_id: *const c_char,
    cb: mp_event_cb,
    user: *mut c_void,
    sub_id: *mut u64,
) -> i32 {
    guard("app_p2p_subscribe", codes::GENERAL, || {
        let (Some(cb), Some(sub_id)) = (cb, sub_id.as_mut()) else {
            return codes::INVALID_PARAMS;
        };
        *sub_id = 0;
        let Some(kernel) = kernel(handle) else {
            return codes::NOT_INITIALIZED;
        };
        let Ok(session_id) = read_str(session_id, "session_id") else {
            return codes::INVALID_PARAMS;
        };
        match kernel.app_p2p_subscribe(&session_id, EventSink::new(cb, UserData(user))) {
            Ok(id) => {
                *sub_id = id;
                codes::OK
            }
            Err(error) => error.code,
        }
    })
}

/// Ends all bindings for the canonical app. Completes with an empty JSON object on success.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_unbind_app(
    handle: *mut MpSdkHandle,
    req_id: u64,
    app_id: *const c_char,
    keep_data: bool,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "unbind_app",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| match read_str(app_id, "app_id") {
            Ok(app_id) => kernel.unbind_app(app_id, keep_data, done),
            Err(error) => done.reject_err(&error),
        },
    );
}

/// Clears the host account and revokes its application handles and tickets.
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_on_host_logout(
    handle: *mut MpSdkHandle,
    req_id: u64,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    host_request(
        "on_host_logout",
        handle,
        req_id,
        cb,
        user,
        |kernel, done| {
            kernel.on_host_logout(done);
        },
    );
}

/// Validates the common callback and handle before dispatching trusted host work.
unsafe fn host_request(
    name: &str,
    handle: *mut MpSdkHandle,
    req_id: u64,
    cb: mp_result_cb,
    user: *mut c_void,
    action: impl FnOnce(&dyn SdkKernel, Completion),
) {
    let Some(cb) = cb else {
        tracing::warn!(target: LOG, req_id, operation = name, "host request without callback ignored");
        return;
    };
    guard(name, (), || {
        let done = Completion::new(req_id, cb, UserData(user));
        let Some(kernel) = kernel(handle) else {
            return done.reject_err(&FfiError::not_initialized());
        };
        tracing::debug!(target: LOG, req_id, operation = name, "host request");
        action(kernel.as_ref(), done);
    });
}

/// Current launch ticket of `app_id` (caller frees), or null when none / bad arguments.
///
/// Addition to the `bindings.md` §6 header: the ArkTS `registerMpExtModules` sample calls
/// `sdk.ticketOf(appId)` to bind `onEvent` subscriptions to the container's ticket.
///
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_ticket_of(
    handle: *mut MpSdkHandle,
    app_id: *const c_char,
) -> *mut c_char {
    guard("ticket_of", ptr::null_mut(), || {
        let (Some(kernel), Ok(app_id)) = (kernel(handle), read_str(app_id, "app_id")) else {
            return ptr::null_mut();
        };
        kernel
            .ticket_of(&app_id)
            .map_or(ptr::null_mut(), into_c_string)
    })
}

/// Readiness vector JSON (caller frees), or null for a null handle.
///
/// # Safety
/// `handle` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_readiness_json(handle: *mut MpSdkHandle) -> *mut c_char {
    guard("readiness_json", ptr::null_mut(), || {
        kernel(handle).map_or(ptr::null_mut(), |k| into_c_string(k.readiness_json()))
    })
}

/// Stops the instance (idempotent). `cb` fires once with `req_id = 0`: `{}` on success, 9010 for a
/// null handle. The handle stays valid until `mp_sdk_ffi_free`.
///
/// # Safety
/// As [`mp_sdk_ffi_bridge_invoke`].
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_shutdown(
    handle: *mut MpSdkHandle,
    cb: mp_result_cb,
    user: *mut c_void,
) {
    let Some(cb) = cb else {
        if let Some(k) = kernel(handle) {
            guard("shutdown", (), || {
                k.shutdown(Completion::new(0, noop_result, UserData(user)))
            });
        }
        return;
    };
    guard("shutdown", (), || {
        let done = Completion::new(0, cb, UserData(user));
        match kernel(handle) {
            Some(k) => {
                tracing::info!(target: LOG, "shutdown");
                k.shutdown(done);
            }
            None => done.reject_err(&FfiError::not_initialized()),
        }
    });
}

unsafe extern "C" fn noop_result(
    _req_id: u64,
    _code: i32,
    _json: *const c_char,
    _user: *mut c_void,
) {
}

/// Frees a string returned by this library (null is ignored).
///
/// # Safety
/// `s` must be null or a pointer returned by an `mp_sdk_ffi_*` function, freed at most once.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_free_string(s: *mut c_char) {
    guard("free_string", (), || {
        if !s.is_null() {
            drop(CString::from_raw(s));
        }
    });
}
