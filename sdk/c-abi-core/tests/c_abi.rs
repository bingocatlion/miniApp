//! Calls every `mp_sdk_ffi_*` function through its `extern "C"` signature (success and failure
//! paths), the way the NAPI and Dart layers do.

use mp_sdk_c_abi_core::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::c_char;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const CONFIG: &str = r#"{"base_url":"https://dist.example","host_key":"hk_test","modules":["MPAuth","MPUpdate","MPFile"]}"#;

// ---------- collectors passed as user data ----------

#[derive(Default)]
struct Results {
    map: Mutex<HashMap<u64, Vec<(i32, String)>>>,
    cv: Condvar,
}

impl Results {
    fn wait_for(&self, n: usize) -> HashMap<u64, Vec<(i32, String)>> {
        let mut g = self.map.lock().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while g.values().map(Vec::len).sum::<usize>() < n {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {n} results");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
        g.clone()
    }
    fn one(&self, req_id: u64) -> (i32, Value) {
        let m = self.wait_for(1);
        let (code, json) = m.get(&req_id).expect("req_id answered")[0].clone();
        (code, serde_json::from_str(&json).expect("callback json"))
    }
}

unsafe extern "C" fn on_result(req_id: u64, code: i32, json: *const c_char, user: *mut c_void) {
    let r = &*(user as *const Results);
    let s = CStr::from_ptr(json).to_str().expect("utf8").to_owned();
    r.map
        .lock()
        .unwrap()
        .entry(req_id)
        .or_default()
        .push((code, s));
    r.cv.notify_all();
}

#[derive(Default)]
struct Events(Mutex<Vec<(u64, String)>>);

unsafe extern "C" fn on_event(sub_id: u64, json: *const c_char, user: *mut c_void) {
    let e = &*(user as *const Events);
    e.0.lock()
        .unwrap()
        .push((sub_id, CStr::from_ptr(json).to_string_lossy().into_owned()));
}

// ---------- port callback ----------

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

#[derive(Default)]
struct PortLog {
    calls: Mutex<Vec<(String, String, String)>>, // (port, req, thread name)
    fail_with: AtomicUsize,
    bad_utf8: AtomicUsize,
}

unsafe fn malloc_str(bytes: &[u8]) -> *mut c_char {
    let p = malloc(bytes.len() + 1).cast::<u8>();
    ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    *p.add(bytes.len()) = 0;
    p.cast()
}

unsafe extern "C" fn on_port(
    port: *const c_char,
    req: *const c_char,
    resp: *mut *mut c_char,
    user: *mut c_void,
) -> i32 {
    let log = &*(user as *const PortLog);
    let port = CStr::from_ptr(port).to_string_lossy().into_owned();
    let req = CStr::from_ptr(req).to_string_lossy().into_owned();
    let thread = std::thread::current().name().unwrap_or("").to_owned();
    log.calls.lock().unwrap().push((port.clone(), req, thread));
    let fail = log.fail_with.load(Ordering::SeqCst);
    if fail != 0 {
        return fail as i32;
    }
    if log.bad_utf8.load(Ordering::SeqCst) != 0 {
        *resp = malloc_str(&[0xff, 0xfe]);
        return 0;
    }
    if port == "secure_storage.get" {
        *resp = ptr::null_mut(); // missing → SDK writes a new key
    }
    0
}

// ---------- helpers ----------

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

unsafe fn take_string(p: *mut c_char) -> String {
    assert!(!p.is_null());
    let s = CStr::from_ptr(p).to_str().unwrap().to_owned();
    mp_sdk_ffi_free_string(p);
    s
}

fn create(ports: Option<&PortLog>) -> *mut MpSdkHandle {
    let cfg = c(CONFIG);
    let mut err: *mut c_char = ptr::null_mut();
    let (cb, user): (mp_port_cb, *mut c_void) = match ports {
        Some(p) => (Some(on_port), p as *const PortLog as *mut c_void),
        None => (None, ptr::null_mut()),
    };
    let h = unsafe { mp_sdk_ffi_create(cfg.as_ptr(), cb, user, &mut err) };
    assert!(!h.is_null(), "create failed");
    assert!(err.is_null());
    h
}

fn launch(h: *mut MpSdkHandle, app_id: &str) -> String {
    let r = Results::default();
    let app = c(app_id);
    unsafe {
        mp_sdk_ffi_prepare_launch(
            h,
            7,
            app.as_ptr(),
            Some(on_result),
            &r as *const _ as *mut _,
        )
    };
    let (code, plan) = r.one(7);
    assert_eq!(code, 0, "{plan}");
    plan["ticket"].as_str().unwrap().to_owned()
}

fn data(app_id: &str, ticket: &str, extra: Value) -> String {
    let mut v = json!({ "__mp": { "v": 1, "appId": app_id, "ticket": ticket, "rid": "rid-1" } });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            o.insert(k.clone(), val.clone());
        }
    }
    v.to_string()
}

fn invoke(
    h: *mut MpSdkHandle,
    module: &str,
    event: &str,
    data_json: &str,
    platform_app_id: Option<&str>,
) -> (i32, Value) {
    let r = Results::default();
    let (m, e, d) = (c(module), c(event), c(data_json));
    let p = platform_app_id.map(c);
    unsafe {
        mp_sdk_ffi_bridge_invoke(
            h,
            42,
            m.as_ptr(),
            e.as_ptr(),
            d.as_ptr(),
            p.as_ref().map_or(ptr::null(), |p| p.as_ptr()),
            Some(on_result),
            &r as *const _ as *mut _,
        )
    };
    r.one(42)
}

// ---------- create / free / free_string ----------

#[test]
fn create_and_free_succeed() {
    let h = create(None);
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn create_without_base_url_fails_with_1001() {
    let cfg = c(r#"{"host_key":"hk_x"}"#);
    let mut err: *mut c_char = ptr::null_mut();
    let h = unsafe { mp_sdk_ffi_create(cfg.as_ptr(), None, ptr::null_mut(), &mut err) };
    assert!(h.is_null());
    let v: Value = serde_json::from_str(&unsafe { take_string(err) }).unwrap();
    assert_eq!(v["code"], 1001);
    assert_eq!(v["details"]["fields"][0], "base_url");
}

#[test]
fn create_rejects_null_invalid_utf8_and_bad_json() {
    let mut err: *mut c_char = ptr::null_mut();
    let h = unsafe { mp_sdk_ffi_create(ptr::null(), None, ptr::null_mut(), &mut err) };
    assert!(h.is_null());
    assert!(unsafe { take_string(err) }.contains("1001"));

    let bad = [0xffu8, 0];
    let mut err: *mut c_char = ptr::null_mut();
    let h = unsafe { mp_sdk_ffi_create(bad.as_ptr().cast(), None, ptr::null_mut(), &mut err) };
    assert!(h.is_null());
    assert!(unsafe { take_string(err) }.contains("config_json"));

    let cfg = c("{not json");
    let h = unsafe { mp_sdk_ffi_create(cfg.as_ptr(), None, ptr::null_mut(), ptr::null_mut()) };
    assert!(h.is_null(), "err_json may be null");
}

#[test]
fn free_and_free_string_accept_null() {
    unsafe {
        mp_sdk_ffi_free(ptr::null_mut());
        mp_sdk_ffi_free_string(ptr::null_mut());
    }
}

// ---------- readiness_json ----------

#[test]
fn readiness_json_is_owned_json() {
    let h = create(None);
    let v: Value =
        serde_json::from_str(&unsafe { take_string(mp_sdk_ffi_readiness_json(h)) }).unwrap();
    assert_eq!(v["foundation"], "ready");
    assert_eq!(v["modules"], json!(["MPAuth", "MPUpdate", "MPFile"]));
    assert!(unsafe { mp_sdk_ffi_readiness_json(ptr::null_mut()) }.is_null());
    unsafe { mp_sdk_ffi_free(h) };
}

// ---------- prepare_launch / verify / ticket_of ----------

#[test]
fn prepare_launch_issues_ticket_and_uses_port_on_blocking_pool() {
    let log = PortLog::default();
    let h = create(Some(&log));
    let ticket = launch(h, "mp_app_a");
    assert!(ticket.starts_with("mplt_"));
    let calls = log.calls.lock().unwrap().clone();
    assert_eq!(calls[0].0, "secure_storage.get");
    assert_eq!(calls[1].0, "secure_storage.put");
    assert!(
        calls.iter().all(|c| c.2.starts_with("mp-sdk-blocking-")),
        "{calls:?}"
    );
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn prepare_launch_failure_paths() {
    let h = create(None);
    let r = Arc::new(Results::default());
    let user = Arc::as_ptr(&r) as *mut c_void;
    let empty = c("");
    let bad = c("../evil");
    unsafe {
        mp_sdk_ffi_prepare_launch(h, 1, ptr::null(), Some(on_result), user);
        mp_sdk_ffi_prepare_launch(h, 2, empty.as_ptr(), Some(on_result), user);
        mp_sdk_ffi_prepare_launch(h, 3, bad.as_ptr(), Some(on_result), user);
        mp_sdk_ffi_prepare_launch(ptr::null_mut(), 4, bad.as_ptr(), Some(on_result), user);
        mp_sdk_ffi_prepare_launch(h, 5, bad.as_ptr(), None, user); // no callback: ignored, no crash
    }
    let m = r.wait_for(4);
    assert_eq!(m[&1][0].0, 1001);
    assert_eq!(m[&2][0].0, 1001);
    assert_eq!(m[&3][0].0, 1001);
    assert_eq!(m[&4][0].0, 9010);
    assert!(!m.contains_key(&5));
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn prepare_launch_propagates_port_errors() {
    let log = PortLog::default();
    log.fail_with.store(9020, Ordering::SeqCst);
    let h = create(Some(&log));
    let r = Results::default();
    let app = c("mp_app_a");
    unsafe {
        mp_sdk_ffi_prepare_launch(
            h,
            9,
            app.as_ptr(),
            Some(on_result),
            &r as *const _ as *mut _,
        )
    };
    assert_eq!(r.one(9).0, 9020);

    log.fail_with.store(0, Ordering::SeqCst);
    log.bad_utf8.store(1, Ordering::SeqCst);
    let r = Results::default();
    unsafe {
        mp_sdk_ffi_prepare_launch(
            h,
            10,
            app.as_ptr(),
            Some(on_result),
            &r as *const _ as *mut _,
        )
    };
    assert_eq!(r.one(10).0, 1001);
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn verify_launch_ticket_paths() {
    let h = create(None);
    let ticket = launch(h, "mp_app_a");
    let (t, a, b) = (c(&ticket), c("mp_app_a"), c("mp_app_b"));
    unsafe {
        assert_eq!(
            mp_sdk_ffi_verify_launch_ticket(h, t.as_ptr(), a.as_ptr()),
            0
        );
        assert_eq!(
            mp_sdk_ffi_verify_launch_ticket(h, t.as_ptr(), b.as_ptr()),
            1302
        );
        assert_eq!(
            mp_sdk_ffi_verify_launch_ticket(h, ptr::null(), a.as_ptr()),
            1001
        );
        assert_eq!(
            mp_sdk_ffi_verify_launch_ticket(ptr::null_mut(), t.as_ptr(), a.as_ptr()),
            9010
        );
        mp_sdk_ffi_free(h);
    }
}

#[test]
fn relaunch_replaces_ticket_and_ticket_of_tracks_it() {
    let h = create(None);
    let first = launch(h, "mp_app_a");
    let second = launch(h, "mp_app_a");
    assert_ne!(first, second);
    let (a, t1) = (c("mp_app_a"), c(&first));
    unsafe {
        assert_eq!(take_string(mp_sdk_ffi_ticket_of(h, a.as_ptr())), second);
        assert_eq!(
            mp_sdk_ffi_verify_launch_ticket(h, t1.as_ptr(), a.as_ptr()),
            1302
        );
        let unknown = c("mp_app_zz");
        assert!(mp_sdk_ffi_ticket_of(h, unknown.as_ptr()).is_null());
        assert!(mp_sdk_ffi_ticket_of(h, ptr::null()).is_null());
        assert!(mp_sdk_ffi_ticket_of(ptr::null_mut(), a.as_ptr()).is_null());
        mp_sdk_ffi_free(h);
    }
}

// ---------- bridge_invoke ----------

#[test]
fn hello_succeeds_with_bridge_version_1() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let (code, v) = invoke(
        h,
        "MPAuth",
        "MPAuth.__hello",
        &data("mp_app_a", &t, json!({})),
        Some("mp_app_a"),
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["bridge_version"], 1);
    assert_eq!(v["platform"], "harmony");
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn bridge_failure_codes() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let ok = data("mp_app_a", &t, json!({}));

    let (code, v) = invoke(
        h,
        "MPAuth",
        "MPAuth.__hello",
        &data("mp_app_a", "mplt_forged", json!({})),
        None,
    );
    assert_eq!(
        (code, v["details"]["reason"].as_str()),
        (1302, Some("ticket_mismatch"))
    );
    assert_eq!(v["errMsg"], "MPAuth.__hello:fail ticket mismatch");
    assert_eq!(v["request_id"], "rid-1");

    // claimed appId B with A's ticket
    assert_eq!(
        invoke(
            h,
            "MPAuth",
            "MPAuth.__hello",
            &data("mp_app_b", &t, json!({})),
            None
        )
        .0,
        1302
    );
    // platform (closure) appId differs from __mp.appId (R28, BD-03)
    assert_eq!(
        invoke(h, "MPAuth", "MPAuth.__hello", &ok, Some("mp_app_b")).0,
        1302
    );
    // envelope problems
    assert_eq!(invoke(h, "MPAuth", "MPAuth.__hello", "{}", None).0, 1001);
    assert_eq!(invoke(h, "MPAuth", "MPAuth.__hello", "nope", None).0, 1001);
    let big = data("mp_app_a", &t, json!({ "blob": "x".repeat(512 * 1024) }));
    let (code, v) = invoke(h, "MPAuth", "MPAuth.__hello", &big, None);
    assert_eq!(
        (code, v["details"]["reason"].as_str()),
        (1001, Some("payload_too_large"))
    );
    let old = json!({ "__mp": { "v": 0, "appId": "mp_app_a", "ticket": t } }).to_string();
    assert_eq!(invoke(h, "MPAuth", "MPAuth.__hello", &old, None).0, 9014);
    // event / module problems
    assert_eq!(invoke(h, "MPAuth", "MPFile.upload", &ok, None).0, 1001);
    let (code, v) = invoke(h, "MPIM", "MPIM.open", &ok, None);
    assert_eq!(
        (code, v["details"]["reason"].as_str()),
        (9012, Some("module_not_compiled"))
    );
    let (code, v) = invoke(h, "MPFile", "MPFile.upload", &ok, None);
    assert_eq!(
        (code, v["details"]["reason"].as_str()),
        (9012, Some("not_implemented"))
    );
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn bridge_invoke_null_arguments() {
    let h = create(None);
    let r = Arc::new(Results::default());
    let user = Arc::as_ptr(&r) as *mut c_void;
    let (m, e, d) = (c("MPAuth"), c("MPAuth.__hello"), c("{}"));
    let bad = [0xffu8, 0];
    unsafe {
        mp_sdk_ffi_bridge_invoke(
            h,
            1,
            ptr::null(),
            e.as_ptr(),
            d.as_ptr(),
            ptr::null(),
            Some(on_result),
            user,
        );
        mp_sdk_ffi_bridge_invoke(
            h,
            2,
            m.as_ptr(),
            ptr::null(),
            d.as_ptr(),
            ptr::null(),
            Some(on_result),
            user,
        );
        mp_sdk_ffi_bridge_invoke(
            h,
            3,
            m.as_ptr(),
            e.as_ptr(),
            ptr::null(),
            ptr::null(),
            Some(on_result),
            user,
        );
        mp_sdk_ffi_bridge_invoke(
            h,
            4,
            m.as_ptr(),
            e.as_ptr(),
            d.as_ptr(),
            bad.as_ptr().cast(),
            Some(on_result),
            user,
        );
        mp_sdk_ffi_bridge_invoke(
            ptr::null_mut(),
            5,
            m.as_ptr(),
            e.as_ptr(),
            d.as_ptr(),
            ptr::null(),
            Some(on_result),
            user,
        );
        mp_sdk_ffi_bridge_invoke(
            h,
            6,
            m.as_ptr(),
            e.as_ptr(),
            d.as_ptr(),
            ptr::null(),
            None,
            user,
        );
    }
    let got = r.wait_for(5);
    for id in 1..=4 {
        assert_eq!(got[&id][0].0, 1001, "req {id}");
    }
    assert_eq!(got[&5][0].0, 9010);
    let v: Value = serde_json::from_str(&got[&1][0].1).unwrap();
    assert_eq!(v["details"]["fields"][0], "module");
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn hundred_concurrent_invokes_each_answered_exactly_once() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let r = Arc::new(Results::default());
    let d = c(&data("mp_app_a", &t, json!({})));
    let (m, e) = (c("MPAuth"), c("MPAuth.__hello"));
    let hp = h as usize;
    std::thread::scope(|s| {
        for id in 1..=100u64 {
            let (r, d, m, e) = (&r, &d, &m, &e);
            s.spawn(move || unsafe {
                mp_sdk_ffi_bridge_invoke(
                    hp as *mut MpSdkHandle,
                    id,
                    m.as_ptr(),
                    e.as_ptr(),
                    d.as_ptr(),
                    ptr::null(),
                    Some(on_result),
                    Arc::as_ptr(r) as *mut c_void,
                )
            });
        }
    });
    let got = r.wait_for(100);
    std::thread::sleep(Duration::from_millis(50));
    let got_after = r.map.lock().unwrap().clone();
    assert_eq!(got.len(), 100);
    assert_eq!(got_after.values().map(Vec::len).sum::<usize>(), 100);
    assert!(got_after.values().all(|v| v.len() == 1 && v[0].0 == 0));
    unsafe { mp_sdk_ffi_free(h) };
}

// ---------- subscribe / unsubscribe ----------

#[test]
fn subscribe_delivers_until_unsubscribe_and_unsubscribe_is_idempotent() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let ev = Events::default();
    let (m, tk) = (c("MPUpdate"), c(&t));
    let sub = unsafe {
        mp_sdk_ffi_bridge_subscribe(
            h,
            m.as_ptr(),
            tk.as_ptr(),
            Some(on_event),
            &ev as *const _ as *mut _,
        )
    };
    assert_ne!(sub, 0);
    let (code, w) = invoke(
        h,
        "MPUpdate",
        "MPUpdate.watch",
        &data("mp_app_a", &t, json!({})),
        None,
    );
    assert_eq!(code, 0);
    let track = data(
        "mp_app_a",
        &t,
        json!({ "events": [{ "type": "x", "ts": 1 }] }),
    );
    let (code, v) = invoke(h, "MPUpdate", "MPUpdate.track", &track, None);
    assert_eq!((code, v["queued"].as_u64()), (0, Some(1)));
    {
        let got = ev.0.lock().unwrap();
        assert_eq!(got.len(), 1);
        let e: Value = serde_json::from_str(&got[0].1).unwrap();
        assert_eq!(
            (got[0].0, &e["sub"], &e["type"]),
            (sub, &w["sub"], &json!("event"))
        );
    }
    unsafe {
        mp_sdk_ffi_unsubscribe(h, sub);
        mp_sdk_ffi_unsubscribe(h, sub);
        mp_sdk_ffi_unsubscribe(h, 0);
        mp_sdk_ffi_unsubscribe(ptr::null_mut(), sub);
    }
    invoke(h, "MPUpdate", "MPUpdate.track", &track, None);
    assert_eq!(ev.0.lock().unwrap().len(), 1, "no events after unsubscribe");
    let unwatch = data("mp_app_a", &t, json!({ "sub": w["sub"] }));
    assert_eq!(
        invoke(h, "MPUpdate", "MPUpdate.unwatch", &unwatch, None).0,
        0
    );
    assert_eq!(
        invoke(h, "MPUpdate", "MPUpdate.unwatch", &unwatch, None).0,
        0
    );
    unsafe { mp_sdk_ffi_free(h) };
}

#[test]
fn subscribe_failure_paths_return_zero() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let ev = Events::default();
    let user = &ev as *const _ as *mut c_void;
    let (m, tk, bad, im) = (c("MPUpdate"), c(&t), c("mplt_forged"), c("MPIM"));
    unsafe {
        assert_eq!(
            mp_sdk_ffi_bridge_subscribe(h, m.as_ptr(), bad.as_ptr(), Some(on_event), user),
            0
        );
        assert_eq!(
            mp_sdk_ffi_bridge_subscribe(h, im.as_ptr(), tk.as_ptr(), Some(on_event), user),
            0
        );
        assert_eq!(
            mp_sdk_ffi_bridge_subscribe(h, ptr::null(), tk.as_ptr(), Some(on_event), user),
            0
        );
        assert_eq!(
            mp_sdk_ffi_bridge_subscribe(h, m.as_ptr(), tk.as_ptr(), None, user),
            0
        );
        assert_eq!(
            mp_sdk_ffi_bridge_subscribe(
                ptr::null_mut(),
                m.as_ptr(),
                tk.as_ptr(),
                Some(on_event),
                user
            ),
            0
        );
        mp_sdk_ffi_free(h);
    }
}

// ---------- shutdown ----------

#[test]
fn shutdown_is_idempotent_and_stops_the_instance() {
    let h = create(None);
    let t = launch(h, "mp_app_a");
    let r = Arc::new(Results::default());
    let user = Arc::as_ptr(&r) as *mut c_void;
    unsafe {
        mp_sdk_ffi_shutdown(h, Some(on_result), user);
        mp_sdk_ffi_shutdown(h, Some(on_result), user);
        mp_sdk_ffi_shutdown(ptr::null_mut(), Some(on_result), user);
        mp_sdk_ffi_shutdown(h, None, user);
    }
    let got = r.wait_for(3);
    let codes: Vec<i32> = got[&0].iter().map(|x| x.0).collect();
    assert_eq!(codes.iter().filter(|c| **c == 0).count(), 2);
    assert!(codes.contains(&9010));
    assert_eq!(
        invoke(
            h,
            "MPAuth",
            "MPAuth.__hello",
            &data("mp_app_a", &t, json!({})),
            None
        )
        .0,
        9010
    );
    let r2 = Results::default();
    let app = c("mp_app_a");
    unsafe {
        mp_sdk_ffi_prepare_launch(
            h,
            3,
            app.as_ptr(),
            Some(on_result),
            &r2 as *const _ as *mut _,
        )
    };
    assert_eq!(r2.one(3).0, 9010);
    let v: Value =
        serde_json::from_str(&unsafe { take_string(mp_sdk_ffi_readiness_json(h)) }).unwrap();
    assert_eq!(v["foundation"], "stopped");
    unsafe { mp_sdk_ffi_free(h) };
}
