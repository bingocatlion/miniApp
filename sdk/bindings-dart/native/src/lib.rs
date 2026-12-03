//! Dart isolate transport for the common platform C ABI.

use std::{
    ffi::{c_char, c_void, CStr},
    panic::{catch_unwind, AssertUnwindSafe},
    ptr,
    sync::Arc,
};

use mp_sdk_c_abi_core::{
    error::{codes, FfiError},
    ffi::*,
    strings::{into_c_string, read_str},
};
use zeroize::Zeroizing;

mod ports;
use ports::{DartPorts, Notice};

type ResultNotice = unsafe extern "C" fn(u64, i32, *mut c_char);

/// Dart owns this wrapper until all accepted result callbacks have been delivered.
pub struct DartHost {
    sdk: *mut MpSdkHandle,
    ports: Arc<DartPorts>,
}

/// Creates a real platform SDK using a Dart listener for host ports.
///
/// # Safety
/// Config must be NUL-terminated, error writable if non-null and the listener live through free.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_dart_create(
    config: *const c_char,
    listener: Option<Notice>,
    error: *mut *mut c_char,
) -> *mut DartHost {
    let created = catch_unwind(AssertUnwindSafe(|| {
        let config = Zeroizing::new(read_str(config, "config_json")?);
        let listener = listener.ok_or_else(|| FfiError::invalid_params(&["port_listener"]))?;
        let ports = Arc::new(DartPorts::new(listener));
        let sdk = create_with_host_ports(&config, ports.clone())?;
        Ok::<_, FfiError>(DartHost { sdk, ports })
    }))
    .unwrap_or_else(|_| Err(FfiError::general("create_panic")));
    match created {
        Ok(handle) => {
            if !error.is_null() {
                *error = ptr::null_mut();
            }
            Box::into_raw(Box::new(handle))
        }
        Err(reason) => {
            if !error.is_null() {
                *error = into_c_string(reason.to_json());
            }
            ptr::null_mut()
        }
    }
}

/// Takes a copy of a posted port request. A non-null string belongs to the caller.
///
/// # Safety
/// The handle must be live or null.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_dart_port_request(
    handle: *mut DartHost,
    id: u64,
) -> *mut c_char {
    handle
        .as_ref()
        .and_then(|h| h.ports.request(id))
        .map_or(ptr::null_mut(), into_c_string)
}

/// Answers an outstanding port call, returning 9010 for a late or duplicate answer.
///
/// # Safety
/// The handle must be live or null and a non-null response NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_dart_port_complete(
    handle: *mut DartHost,
    id: u64,
    code: i32,
    response: *const c_char,
) -> i32 {
    let Some(handle) = handle.as_ref() else {
        return codes::NOT_INITIALIZED;
    };
    let answer = if code != codes::OK {
        Err(FfiError::new(code, "Dart host port rejected"))
    } else if response.is_null() {
        Ok(None)
    } else {
        read_str(response, "port_response").map(Some)
    };
    if handle.ports.complete(id, answer) {
        codes::OK
    } else {
        codes::NOT_INITIALIZED
    }
}

/// Releases the SDK after Dart has drained accepted requests and fenced new port calls.
///
/// # Safety
/// A non-null handle must be owned by the caller and freed once.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_dart_free(handle: *mut DartHost) {
    if !handle.is_null() {
        let handle = Box::from_raw(handle);
        handle.ports.close();
        mp_sdk_ffi_free(handle.sdk);
    }
}

struct PostedResult {
    id: u64,
    listener: ResultNotice,
}

/// Transfers one result string so the Dart listener can read it after this call returns.
unsafe extern "C" fn post_result(_id: u64, code: i32, json: *const c_char, context: *mut c_void) {
    let result = Box::from_raw(context.cast::<PostedResult>());
    let owned = if json.is_null() {
        ptr::null_mut()
    } else {
        CStr::from_ptr(json).to_owned().into_raw()
    };
    (result.listener)(result.id, code, owned);
}

/// Routes trusted host commands through the shared C ABI. Dart owns every result string.
///
/// # Safety
/// Handle and string arguments follow the shared C ABI contract. The listener must remain valid
/// until exactly one result is delivered. Ports are closed when shutdown begins.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_dart_invoke(
    handle: *mut DartHost,
    id: u64,
    operation: *const c_char,
    argument: *const c_char,
    request: *const c_char,
    listener: Option<ResultNotice>,
) {
    let Some(listener) = listener else {
        return;
    };
    let fail = |error: FfiError| listener(id, error.code, into_c_string(error.to_json()));
    let Some(handle) = handle.as_ref() else {
        return fail(FfiError::not_initialized());
    };
    let Ok(operation) = read_str(operation, "operation") else {
        return fail(FfiError::invalid_params(&["operation"]));
    };
    if operation == "app_session" {
        let mut json = ptr::null_mut();
        let code = mp_sdk_ffi_app_session_json(handle.sdk, argument, &mut json);
        listener(id, code, json);
        return;
    }
    let result = Box::into_raw(Box::new(PostedResult { id, listener })).cast();
    let cb = Some(post_result as unsafe extern "C" fn(_, _, _, _));
    let sdk = handle.sdk;
    match operation.as_str() {
        "prepare_launch" => mp_sdk_ffi_prepare_launch(sdk, id, argument, cb, result),
        "bind_app" => mp_sdk_ffi_bind_app(sdk, id, argument, request, cb, result),
        "native_account" => mp_sdk_ffi_native_account_invoke(sdk, id, request, cb, result),
        "update_host_user_token" => {
            mp_sdk_ffi_update_host_user_token(sdk, id, argument, cb, result)
        }
        "app_im" => mp_sdk_ffi_app_im_invoke(sdk, id, argument, request, cb, result),
        "unbind_app" => {
            let keep_data = read_str(request, "unbind_options")
                .ok()
                .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
                .and_then(|body| body.get("keep_data").and_then(serde_json::Value::as_bool));
            if let Some(keep_data) = keep_data {
                mp_sdk_ffi_unbind_app(sdk, id, argument, keep_data, cb, result);
            } else {
                drop(Box::from_raw(result.cast::<PostedResult>()));
                fail(FfiError::invalid_params(&["keep_data"]));
            }
        }
        "logout" => mp_sdk_ffi_on_host_logout(sdk, id, cb, result),
        "shutdown" => {
            handle.ports.close();
            mp_sdk_ffi_shutdown(sdk, cb, result);
        }
        _ => {
            drop(Box::from_raw(result.cast::<PostedResult>()));
            fail(FfiError::invalid_params(&["operation"]));
        }
    }
}
