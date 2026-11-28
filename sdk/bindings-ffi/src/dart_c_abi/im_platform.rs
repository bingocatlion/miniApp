//! Asynchronous Dart constructor and device-proof signer for platform IM.

use super::{
    clear_last_error, cstr_to_optional_string, cstr_to_string, map_error, ImClient, SdkError,
    SDK_ERROR_INVALID_INPUT, SDK_ERROR_NONE, SDK_ERROR_OPERATION_CANCELLED,
};
use crate::error::FfiResult;
use crate::im_client::PlatformImDeviceSigner;
use std::{
    ffi::{c_char, CString},
    ptr,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

type ProofCallback = unsafe extern "C" fn(request_id: u64, proof_size: usize);
type OpenCallback = unsafe extern "C" fn(code: i32, client: *mut ImClient, error: *mut c_char);

struct Proof {
    id: u64,
    bytes: Vec<u8>,
    signature: mpsc::SyncSender<Option<[u8; 64]>>,
}

struct SignerState {
    notify: Option<ProofCallback>,
    next_id: u64,
    proof: Option<Proof>,
}

/// Owns the registration with a Dart isolate until it explicitly closes the listener.
pub struct DartPlatformImSigner(Mutex<SignerState>);

impl PlatformImDeviceSigner for DartPlatformImSigner {
    /// Waits for the Dart keystore on the blocking worker used by the platform signer.
    fn sign_im_device_proof(&self, input: Vec<u8>) -> FfiResult<Vec<u8>> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let id = {
            let mut state = self.0.lock().map_err(|_| SdkError::Internal)?;
            let notify = state.notify.ok_or(SdkError::OperationCancelled)?;
            if state.proof.is_some() {
                return Err(SdkError::AlreadyExists);
            }
            let id = state.next_id.checked_add(1).ok_or(SdkError::Internal)?;
            state.next_id = id;
            let size = input.len();
            state.proof = Some(Proof {
                id,
                bytes: input,
                signature: sender,
            });
            // Hold the lock until the nonblocking listener has enqueued the notice.
            unsafe { notify(id, size) };
            id
        };
        match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(Some(signature)) => Ok(signature.to_vec()),
            Ok(None) => Err(SdkError::AuthenticationError),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(SdkError::OperationCancelled),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut state = self.0.lock().map_err(|_| SdkError::Internal)?;
                if state.proof.as_ref().is_some_and(|proof| proof.id == id) {
                    state.proof.take();
                }
                Err(SdkError::Timeout)
            }
        }
    }
}

/// Registers a nonblocking listener and returns one owned signer reference.
#[no_mangle]
pub extern "C" fn mp_sdk_ffi_im_platform_signer_new(
    callback: Option<ProofCallback>,
) -> *mut DartPlatformImSigner {
    if callback.is_none() {
        return ptr::null_mut();
    }
    Arc::into_raw(Arc::new(DartPlatformImSigner(Mutex::new(SignerState {
        notify: callback,
        next_id: 0,
        proof: None,
    }))))
    .cast_mut()
}

/// Invalidates the listener and releases its owned signer reference.
///
/// # Safety
/// A non-null pointer must be the one owned reference returned by signer_new.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_platform_signer_close(signer: *mut DartPlatformImSigner) {
    if !signer.is_null() {
        let signer = Arc::from_raw(signer);
        let mut state = signer.0.lock().unwrap_or_else(|error| error.into_inner());
        state.notify = None;
        state.proof.take();
    }
}

/// Copies the exact pending proof into the host's buffer.
///
/// # Safety
/// The signer must be live and the output buffer writable for the indicated length.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_platform_signer_read(
    signer: *const DartPlatformImSigner,
    id: u64,
    output: *mut u8,
    length: usize,
) -> i32 {
    let Some(signer) = signer.as_ref().filter(|_| !output.is_null()) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let Ok(state) = signer.0.lock() else {
        return SDK_ERROR_OPERATION_CANCELLED;
    };
    let Some(proof) = state.proof.as_ref().filter(|proof| proof.id == id) else {
        return SDK_ERROR_OPERATION_CANCELLED;
    };
    if length != proof.bytes.len() {
        return SDK_ERROR_INVALID_INPUT;
    }
    ptr::copy_nonoverlapping(proof.bytes.as_ptr(), output, length);
    SDK_ERROR_NONE
}

/// Finishes a proof with a 64-byte signature or a null pointer with length zero to reject it.
///
/// # Safety
/// The signer must be live and a non-null signature readable for the indicated length.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_platform_signer_complete(
    signer: *const DartPlatformImSigner,
    id: u64,
    signature: *const u8,
    length: usize,
) -> i32 {
    let Some(signer) = signer.as_ref() else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let signature = match (signature.is_null(), length) {
        (true, 0) => None,
        (false, 64) => Some(*signature.cast::<[u8; 64]>()),
        _ => return SDK_ERROR_INVALID_INPUT,
    };
    let Ok(mut state) = signer.0.lock() else {
        return SDK_ERROR_OPERATION_CANCELLED;
    };
    if state.proof.as_ref().is_none_or(|proof| proof.id != id) {
        return SDK_ERROR_OPERATION_CANCELLED;
    }
    let Some(proof) = state.proof.take() else {
        return SDK_ERROR_OPERATION_CANCELLED;
    };
    match proof.signature.send(signature) {
        Ok(()) => SDK_ERROR_NONE,
        Err(_) => SDK_ERROR_OPERATION_CANCELLED,
    }
}

/// Starts platform credential exchange on a worker and transfers an owned handle on success.
///
/// # Safety
/// String and key pointers must be valid through this call, the signer must be live, and the
/// completion callback must remain callable until invoked for an accepted request.
#[no_mangle]
pub unsafe extern "C" fn mp_sdk_ffi_im_client_from_platform(
    auth_origin: *const c_char,
    app_ref: *const c_char,
    device_session: *const c_char,
    app_access_token: *const c_char,
    noise_key: *const u8,
    noise_key_length: usize,
    signer: *const DartPlatformImSigner,
    callback: Option<OpenCallback>,
) -> i32 {
    clear_last_error();
    let Some(callback) =
        callback.filter(|_| !signer.is_null() && !noise_key.is_null() && noise_key_length == 32)
    else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let (Ok(origin), Ok(app_ref), Ok(device_session), Ok(app_access_token)) = (
        cstr_to_string(auth_origin),
        cstr_to_string(app_ref),
        cstr_to_string(device_session).map(Zeroizing::new),
        cstr_to_optional_string(app_access_token).map(|token| token.map(Zeroizing::new)),
    ) else {
        return SDK_ERROR_INVALID_INPUT;
    };
    let key = Zeroizing::new(*noise_key.cast::<[u8; 32]>());
    Arc::increment_strong_count(signer);
    let signer = Arc::from_raw(signer);
    let started = ImClient::start_platform_open(
        origin,
        app_ref,
        device_session,
        app_access_token,
        key,
        signer,
        move |result| {
            let (code, client, error) = match result {
                Ok(client) => (
                    SDK_ERROR_NONE,
                    Arc::into_raw(Arc::new(client)).cast_mut(),
                    ptr::null_mut(),
                ),
                Err(error) => {
                    let message =
                        CString::new(error.to_string()).map_or(ptr::null_mut(), CString::into_raw);
                    (map_error(error), ptr::null_mut(), message)
                }
            };
            callback(code, client, error);
        },
    );
    match started {
        Ok(()) => SDK_ERROR_NONE,
        Err(error) => map_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::OnceLock, thread};

    static NOTICES: OnceLock<mpsc::Sender<(u64, usize)>> = OnceLock::new();
    static OPEN_RESULTS: OnceLock<mpsc::Sender<(String, i32, bool)>> = OnceLock::new();

    /// Delivers the same nonblocking ID and length notification used by Dart.
    unsafe extern "C" fn notice(id: u64, length: usize) {
        let _ = NOTICES.get().expect("test is listening").send((id, length));
    }

    /// Accepts no proof because the test supplies an invalid origin.
    unsafe extern "C" fn ignore_proof(_id: u64, _length: usize) {}

    /// Receives the error and records the executor that invoked the Dart callback.
    unsafe extern "C" fn open_result(code: i32, client: *mut ImClient, error: *mut c_char) {
        if !client.is_null() {
            super::super::mp_sdk_ffi_im_client_free(client);
        }
        let has_error = if error.is_null() {
            false
        } else {
            !CString::from_raw(error).as_bytes().is_empty()
        };
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        let _ = OPEN_RESULTS.get().unwrap().send((thread, code, has_error));
    }

    /// An accepted open reports its error from the instance executor.
    #[test]
    fn should_report_dart_im_open_on_the_instance_executor() {
        let (results, receive) = mpsc::channel();
        OPEN_RESULTS.set(results).unwrap();
        let signer = mp_sdk_ffi_im_platform_signer_new(Some(ignore_proof));
        let key = [0x19; 32];
        let accepted = unsafe {
            mp_sdk_ffi_im_client_from_platform(
                c"invalid origin".as_ptr(),
                c"app_test".as_ptr(),
                c"mpdv_test".as_ptr(),
                ptr::null(),
                key.as_ptr(),
                key.len(),
                signer,
                Some(open_result),
            )
        };
        assert_eq!(accepted, SDK_ERROR_NONE);
        let (worker, code, has_error) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
        unsafe { mp_sdk_ffi_im_platform_signer_close(signer) };
        assert_ne!(code, SDK_ERROR_NONE);
        assert!(has_error);
        assert!(worker.starts_with("mp-sdk-"));
        assert_ne!(worker, "mp-sdk-ffi");
    }

    /// Closes a pending proof and discards late replies from previous requests.
    #[test]
    fn platform_signer_scopes_replies_and_cancels_on_close() {
        let (notices, receive) = mpsc::channel();
        NOTICES.set(notices).unwrap();
        let raw = mp_sdk_ffi_im_platform_signer_new(Some(notice));
        assert!(!raw.is_null());
        let signer = unsafe {
            Arc::increment_strong_count(raw);
            Arc::from_raw(raw)
        };

        let first = Arc::clone(&signer);
        let worker = thread::spawn(move || first.sign_im_device_proof(vec![4, 5, 6]));
        let (id, length) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(length, 3);
        let mut proof = [0u8; 3];
        let signature = [0x24u8; 64];
        unsafe {
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_read(raw, id, proof.as_mut_ptr(), 2),
                SDK_ERROR_INVALID_INPUT
            );
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_read(raw, id, proof.as_mut_ptr(), length),
                SDK_ERROR_NONE
            );
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_complete(raw, id, signature.as_ptr(), 63),
                SDK_ERROR_INVALID_INPUT
            );
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_complete(raw, id, signature.as_ptr(), 64),
                SDK_ERROR_NONE
            );
        }
        assert_eq!(proof, [4, 5, 6]);
        assert_eq!(worker.join().unwrap().unwrap(), signature);

        let next = Arc::clone(&signer);
        let worker = thread::spawn(move || next.sign_im_device_proof(vec![7]));
        let (next_id, _) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_ne!(next_id, id);
        unsafe {
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_complete(raw, id, signature.as_ptr(), 64),
                SDK_ERROR_OPERATION_CANCELLED
            );
            assert_eq!(
                mp_sdk_ffi_im_platform_signer_complete(raw, next_id, ptr::null(), 0),
                SDK_ERROR_NONE
            );
        }
        assert!(matches!(
            worker.join().unwrap(),
            Err(SdkError::AuthenticationError)
        ));

        let next = Arc::clone(&signer);
        let worker = thread::spawn(move || next.sign_im_device_proof(vec![8]));
        receive.recv_timeout(Duration::from_secs(2)).unwrap();
        unsafe { mp_sdk_ffi_im_platform_signer_close(raw) };
        assert!(matches!(
            worker.join().unwrap(),
            Err(SdkError::OperationCancelled)
        ));
        assert!(matches!(
            signer.sign_im_device_proof(vec![9]),
            Err(SdkError::OperationCancelled)
        ));
    }
}
