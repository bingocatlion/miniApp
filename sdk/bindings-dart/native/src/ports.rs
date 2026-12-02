//! Presents SDK ports to a Dart isolate without borrowing memory across the message queue.

use std::{
    collections::HashMap,
    sync::{mpsc, Mutex},
    time::Duration,
};

use mp_sdk_c_abi_core::{
    error::{codes, FfiError},
    ports::HostPorts,
    threading::{check_blocking_wait, ThreadPolicy},
};
use serde_json::{json, Value};

pub type Notice = unsafe extern "C" fn(u64);
type Response = Result<Option<String>, FfiError>;

struct Request {
    payload: String,
    reply: mpsc::Sender<Response>,
}

struct State {
    listener: Option<Notice>,
    next: u64,
    requests: HashMap<u64, Request>,
}

pub struct DartPorts(Mutex<State>);

impl DartPorts {
    /// Registers a Dart NativeCallable.listener that posts an integer request ID.
    pub fn new(listener: Notice) -> Self {
        Self(Mutex::new(State {
            listener: Some(listener),
            next: 0,
            requests: HashMap::new(),
        }))
    }

    /// Snapshots a pending request. Late notices from timed-out requests have no payload.
    pub fn request(&self, id: u64) -> Option<String> {
        self.0
            .lock()
            .ok()?
            .requests
            .get(&id)
            .map(|r| r.payload.clone())
    }

    /// Resolves at most one live request. Duplicate and late completions are ignored.
    pub fn complete(&self, id: u64, result: Response) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|mut state| state.requests.remove(&id))
            .is_some_and(|request| request.reply.send(result).is_ok())
    }

    /// Fences notifications and wakes every worker waiting on the Dart isolate.
    pub fn close(&self) {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        state.listener = None;
        state.requests.clear();
    }
}

impl HostPorts for DartPorts {
    /// Waits only on an SDK blocking worker. The isolate never waits on a native port.
    fn call(&self, port: &str, request: &str) -> Response {
        check_blocking_wait(ThreadPolicy::for_build(), port)?;
        let request: Value = serde_json::from_str(request)
            .map_err(|_| FfiError::invalid_with_reason("invalid_port_request"))?;
        let (reply, receiver) = mpsc::channel();
        let id = {
            let mut state = self.0.lock().map_err(|_| FfiError::general("port_lock"))?;
            let listener = state.listener.ok_or_else(FfiError::not_initialized)?;
            let id = state
                .next
                .checked_add(1)
                .ok_or_else(|| FfiError::general("port_id"))?;
            state.next = id;
            state.requests.insert(
                id,
                Request {
                    payload: json!({"port": port, "request": request}).to_string(),
                    reply,
                },
            );
            // Dart's listener only enqueues an integer. Holding the lock fences close().
            unsafe { listener(id) };
            id
        };
        let timeout = Duration::from_secs(if port == "auth.consent" { 120 } else { 10 });
        match receiver.recv_timeout(timeout) {
            Ok(response) => response,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(FfiError::not_initialized()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut state) = self.0.lock() {
                    state.requests.remove(&id);
                }
                Err(FfiError::new(codes::TIMEOUT, "Dart host port timed out"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_sdk_c_abi_core::threading::mark_current_thread_as_blocking_pool;
    use std::{sync::Arc, thread};

    static NOTICES: Mutex<Option<mpsc::Sender<u64>>> = Mutex::new(None);

    /// Models Dart's listener posting an ID without reading or retaining native pointers.
    unsafe extern "C" fn notice(id: u64) {
        if let Ok(sender) = NOTICES.lock() {
            if let Some(sender) = sender.as_ref() {
                let _ = sender.send(id);
            }
        }
    }

    /// Uses the same worker thread policy as the actual SDK port caller.
    fn request(ports: Arc<DartPorts>, port: &'static str) -> thread::JoinHandle<Response> {
        thread::spawn(move || {
            mark_current_thread_as_blocking_pool();
            ports.call(port, r#"{"test":true}"#)
        })
    }

    #[test]
    fn should_route_concurrent_port_replies_and_cancel_pending_work_on_close() {
        // given
        let (sender, receiver) = mpsc::channel();
        *NOTICES.lock().unwrap() = Some(sender);
        let ports = Arc::new(DartPorts::new(notice));
        let sign = request(ports.clone(), "device.sign");
        let sign_id = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        let consent = request(ports.clone(), "auth.consent");
        let consent_id = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_ne!(sign_id, consent_id);
        let consent_json: Value =
            serde_json::from_str(&ports.request(consent_id).unwrap()).unwrap();
        assert_eq!(
            consent_json,
            json!({"port": "auth.consent", "request": {"test": true}})
        );

        // when
        assert!(ports.complete(consent_id, Ok(Some(r#"{"decision":"deny"}"#.into()))));
        assert!(!ports.complete(consent_id, Ok(None)));
        ports.close();

        // then
        assert_eq!(
            consent.join().unwrap().unwrap().as_deref(),
            Some(r#"{"decision":"deny"}"#)
        );
        assert_eq!(
            sign.join().unwrap().unwrap_err().code,
            codes::NOT_INITIALIZED
        );
        assert!(ports.request(sign_id).is_none());
        assert!(!ports.complete(sign_id, Ok(None)));
        assert_eq!(
            request(ports, "device.sign")
                .join()
                .unwrap()
                .unwrap_err()
                .code,
            codes::NOT_INITIALIZED
        );
        *NOTICES.lock().unwrap() = None;
    }
}
