#![cfg(all(feature = "real-kernel", not(feature = "mock-kernel")))]

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier};
use mp_sdk_harmony::*;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ffi::{c_char, c_void, CStr, CString},
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    ptr,
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};

const APP: &str = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
const OTHER_APP: &str = "mp_app_00000000000000000000000001";
const RID: &str = "0193fc00-0000-7000-8000-000000000001";
const DEVICE_REF: &str = "mp_dk_0000000000000000000000000V";
const TEST_SIGNING_SEED: [u8; 32] = [54; 32];

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

/// Provides the fixture's Ed25519 operation without passing its seed through the C configuration.
unsafe extern "C" fn sign_device(
    port: *const c_char,
    request: *const c_char,
    response: *mut *mut c_char,
    _user: *mut c_void,
) -> i32 {
    if CStr::from_ptr(port).to_bytes() != b"device.sign" {
        return 9012;
    }
    let Ok(body) = serde_json::from_slice::<Value>(CStr::from_ptr(request).to_bytes()) else {
        return 1001;
    };
    let Some(message) = body["message_b64"]
        .as_str()
        .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
    else {
        return 1001;
    };
    let signature = SigningKey::from_bytes(&TEST_SIGNING_SEED).sign(&message);
    let output = json!({"signature_b64": URL_SAFE_NO_PAD.encode(signature.to_bytes())}).to_string();
    let Ok(output) = CString::new(output) else {
        return 1000;
    };
    let bytes = output.as_bytes_with_nul();
    let pointer = malloc(bytes.len()).cast::<u8>();
    if pointer.is_null() {
        return 1000;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
    *response = pointer.cast();
    0
}

/// Captures C results by request ID and preserves the complete bridge response body.
unsafe extern "C" fn reply(id: u64, code: i32, json: *const c_char, user: *mut c_void) {
    let body = CStr::from_ptr(json).to_string_lossy().into_owned();
    let sender = &*user.cast::<Sender<(u64, i32, String)>>();
    let _ = sender.send((id, code, body));
}

/// Captures a native bridge stream callback using the same reply collector.
unsafe extern "C" fn event(id: u64, json: *const c_char, user: *mut c_void) {
    reply(id, 0, json, user);
}

/// Reads and validates a real SDK HTTP request before giving back the selected distribution response.
fn exchange(
    listener: &TcpListener,
    path: &str,
    response: Value,
) -> (Value, HashMap<String, String>) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    assert_eq!(request.trim_end(), format!("POST {path} HTTP/1.1"));
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim_end().is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    assert!(!headers["x-host-sign"].is_empty());
    let mut body = vec![0; headers["content-length"].parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    let response = json!({"code": 0, "data": response}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response.len(),
        response
    )
    .unwrap();
    (serde_json::from_slice(&body).unwrap(), headers)
}

/// Real C ABI creates a foundation, obtains distribution authority and cross-checks the container.
#[test]
fn should_route_launch_and_hello_through_real_platform_foundation() {
    let dist = TcpListener::bind("127.0.0.1:0").unwrap();
    let storage = tempfile::tempdir().unwrap();
    let base_url = format!("http://{}", dist.local_addr().unwrap());
    let verifying_key = SigningKey::from_bytes(&TEST_SIGNING_SEED).verifying_key();
    let config = CString::new(
        json!({
            "base_url": base_url,
            "host_key": format!("hk_{}", "A".repeat(24)),
            "host_secret": "A".repeat(43),
            "storage_root": storage.path(),
            "device_id": "harmony-native-fixture",
            "device_public_key_b64": URL_SAFE_NO_PAD.encode(verifying_key.as_bytes()),
        })
        .to_string(),
    )
    .unwrap();
    let mut error = ptr::null_mut();
    let handle = unsafe {
        mp_sdk_ffi_create(
            config.as_ptr(),
            Some(sign_device),
            ptr::null_mut(),
            &mut error,
        )
    };
    let error_body = if error.is_null() {
        String::new()
    } else {
        let text = unsafe { CStr::from_ptr(error).to_string_lossy().into_owned() };
        unsafe { mp_sdk_ffi_free_string(error) };
        text
    };
    assert!(!handle.is_null(), "C ABI create refused: {error_body}");

    let ticket = format!("mplt_{}", "A".repeat(43));
    let expected_ticket = ticket.clone();
    let service = thread::spawn(move || {
        let (registration, _) = exchange(
            &dist,
            "/v1/dist/device:register",
            json!({
                "device_key_ref": DEVICE_REF,
                "manifest_token": format!("mpmt_{}", "A".repeat(43)),
                "manifest_token_expires_at": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339()
            }),
        );
        assert_eq!(registration["platform"], "harmony");
        assert_eq!(
            registration["public_key"],
            URL_SAFE_NO_PAD.encode(verifying_key.as_bytes())
        );
        let (launch, _) = exchange(
            &dist,
            "/v1/dist/launch:check",
            json!({
                "allowed": true, "app_id": APP, "path": "pages/index",
                "launch_ticket": expected_ticket, "ticket_expires_at": "2040-01-01T00:00:00Z",
                "capabilities": [], "scopes": [],
                "allowed_domains": {"request": [], "upload": [], "download": [], "socket": []}
            }),
        );
        assert_eq!(launch["app_id"], "demo_harmony");
        let (rotation, headers) = exchange(
            &dist,
            "/v1/dist/manifest-token:rotate",
            json!({
                "manifest_token": format!("mpmt_{}", "B".repeat(42) + "A"),
                "expires_at": (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339()
            }),
        );
        assert_eq!(rotation["device_key_ref"], DEVICE_REF);
        let proof = format!("mp-mt-rotate\n{DEVICE_REF}\n{}", headers["x-device-ts"]);
        let signature =
            Signature::from_slice(&URL_SAFE_NO_PAD.decode(&headers["x-device-sign"]).unwrap())
                .unwrap();
        verifying_key.verify(proof.as_bytes(), &signature).unwrap();
    });

    let (sender, results) = mpsc::channel::<(u64, i32, String)>();
    let user = ptr::from_ref(&sender).cast_mut().cast::<c_void>();
    let selector = CString::new("demo_harmony").unwrap();
    unsafe { mp_sdk_ffi_prepare_launch(handle, 1, selector.as_ptr(), Some(reply), user) };
    let (id, code, body) = results.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!((id, code), (1, 0), "launch response: {body}");
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["app_id"], APP);
    assert_eq!(plan["ticket"], ticket);
    service.join().unwrap();
    let canonical = CString::new(APP).unwrap();
    let ticket_str = CString::new(ticket.clone()).unwrap();
    assert_eq!(
        unsafe { mp_sdk_ffi_verify_launch_ticket(handle, ticket_str.as_ptr(), canonical.as_ptr()) },
        0
    );
    let current = unsafe { mp_sdk_ffi_ticket_of(handle, canonical.as_ptr()) };
    assert!(!current.is_null());
    assert_eq!(unsafe { CStr::from_ptr(current) }.to_str().unwrap(), ticket);
    unsafe { mp_sdk_ffi_free_string(current) };

    let module = CString::new("MPAuth").unwrap();
    let hello = CString::new("MPAuth.__hello").unwrap();
    let data =
        CString::new(json!({"__mp":{"v":1,"appId":APP,"ticket":ticket,"rid":RID}}).to_string())
            .unwrap();
    let other = CString::new(OTHER_APP).unwrap();
    for (req_id, app_id, expected) in [(2, &canonical, 0), (3, &other, 1302)] {
        unsafe {
            mp_sdk_ffi_bridge_invoke(
                handle,
                req_id,
                module.as_ptr(),
                hello.as_ptr(),
                data.as_ptr(),
                app_id.as_ptr(),
                Some(reply),
                user,
            );
        }
        let (id, code, body) = results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((id, code), (req_id, expected), "bridge response: {body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        if expected == 0 {
            assert_eq!(body["platform"], "harmony");
            assert_eq!(body["bridge_version"], 1);
            assert_ne!(body["contract_release_id"], Value::Null);
        } else {
            assert_eq!(body["request_id"], RID);
            assert_eq!(body["details"]["reason"], "ticket_mismatch");
        }
    }
    let watch = CString::new("MPAuth.watch").unwrap();
    unsafe {
        mp_sdk_ffi_bridge_invoke(
            handle,
            4,
            module.as_ptr(),
            watch.as_ptr(),
            data.as_ptr(),
            canonical.as_ptr(),
            Some(reply),
            user,
        );
    }
    let (id, code, body) = results.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((id, code), (4, 0));
    let logical: Value = serde_json::from_str(&body).unwrap();
    let physical = unsafe {
        mp_sdk_ffi_bridge_subscribe(
            handle,
            module.as_ptr(),
            ticket_str.as_ptr(),
            Some(event),
            user,
        )
    };
    assert_ne!(physical, 0);
    let (id, code, body) = results.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((id, code), (physical, 0));
    let payload: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        payload,
        json!({
            "type": "event", "sub": logical["sub"], "seq": 1,
            "payload": {"kind": "auth_changed", "account_state": "unbound", "scopes": []}
        })
    );
    unsafe { mp_sdk_ffi_unsubscribe(handle, physical) };
    unsafe { mp_sdk_ffi_shutdown(handle, Some(reply), user) };
    assert_eq!(
        results.recv_timeout(Duration::from_secs(5)).unwrap(),
        (0, 0, "{}".into())
    );
    assert!(unsafe { mp_sdk_ffi_ticket_of(handle, canonical.as_ptr()) }.is_null());
    unsafe {
        mp_sdk_ffi_bridge_invoke(
            handle,
            5,
            module.as_ptr(),
            hello.as_ptr(),
            data.as_ptr(),
            canonical.as_ptr(),
            Some(reply),
            user,
        );
    }
    let (id, code, body) = results.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        (id, code),
        (5, 9010),
        "bridge response after shutdown: {body}"
    );
    unsafe { mp_sdk_ffi_shutdown(handle, Some(reply), user) };
    assert_eq!(
        results.recv_timeout(Duration::from_secs(5)).unwrap(),
        (0, 0, "{}".into())
    );
    unsafe { mp_sdk_ffi_free(handle) };
}
