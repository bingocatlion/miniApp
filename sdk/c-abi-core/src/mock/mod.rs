//! Mock kernel used until the real `MpSdk` facade lands (f6 group 4).
//!
//! It implements the bridge pipeline shape the real router will have (`f7` tasks 5.1–5.6):
//! envelope → ticket → platform appId cross-check → module compiled (9012) → handler, plus a local
//! ticket book, `__hello`, `MPUpdate.getLaunchInfo`, `watch` / `unwatch` and an event source
//! (`MPUpdate.track` emits a readiness event to the caller's `MPUpdate` subscriptions). Every other
//! known-module event answers 9012 `not_implemented`. Async work runs on marked blocking-pool
//! threads, where `prepare_launch` reads / writes the device key through the SecureStorage Port.

pub mod config;
pub mod envelope;
pub mod subs;

use crate::callbacks::{Completion, EventSink};
use crate::error::{codes, FfiError};
use crate::kernel::{BridgeCall, SdkKernel};
use crate::ports::{HostPorts, PORT_SECURE_STORAGE_GET, PORT_SECURE_STORAGE_PUT};
use crate::strings::scrub;
use crate::threading::spawn_blocking;
use config::MockConfig;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use subs::SubTable;

/// Ticket book entry plus `watch` registrations.
#[derive(Default)]
struct Book {
    /// ticket → appId
    tickets: HashMap<String, String>,
    /// appId → current ticket
    by_app: HashMap<String, String>,
    /// watch id (`w_<n>`) → (ticket, module)
    watches: HashMap<String, (String, String)>,
}

/// Mock implementation of [`SdkKernel`] (cheap handle over shared state).
pub struct MockKernel {
    state: Arc<MockState>,
}

/// Shared state of the mock kernel; async work holds an `Arc` of it.
struct MockState {
    config: MockConfig,
    ports: Arc<dyn HostPorts>,
    book: Mutex<Book>,
    subs: SubTable,
    stopped: AtomicBool,
    next_ticket: AtomicU64,
    next_watch: AtomicU64,
    seq: AtomicU64,
}

impl MockKernel {
    /// [`crate::kernel::KernelFactory`] for the mock kernel.
    pub fn factory(
        config_json: &str,
        ports: Arc<dyn HostPorts>,
    ) -> Result<Arc<dyn SdkKernel>, FfiError> {
        let kernel: Arc<dyn SdkKernel> =
            Arc::new(Self::new(MockConfig::parse(config_json)?, ports));
        Ok(kernel)
    }

    /// Builds a mock kernel from a validated config.
    pub fn new(config: MockConfig, ports: Arc<dyn HostPorts>) -> Self {
        Self {
            state: Arc::new(MockState::new(config, ports)),
        }
    }
}

impl MockState {
    fn new(config: MockConfig, ports: Arc<dyn HostPorts>) -> Self {
        Self {
            config,
            ports,
            book: Mutex::new(Book::default()),
            subs: SubTable::default(),
            stopped: AtomicBool::new(false),
            next_ticket: AtomicU64::new(0),
            next_watch: AtomicU64::new(0),
            seq: AtomicU64::new(0),
        }
    }

    fn book(&self) -> std::sync::MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn check_ticket(&self, ticket: &str, app_id: &str) -> Result<(), FfiError> {
        match self.book().tickets.get(ticket) {
            Some(bound) if bound == app_id => Ok(()),
            _ => {
                tracing::warn!(
                    target: "mp_sdk_c_abi::security",
                    ticket = %scrub(ticket),
                    "launch ticket mismatch"
                );
                Err(FfiError::ticket_mismatch())
            }
        }
    }

    fn readiness_value(&self) -> Value {
        json!({
            "foundation": if self.is_stopped() { "stopped" } else { "ready" },
            "account": "unbound",
            "connection": "offline",
            "im": "disabled",
            "p2p": "disabled",
            "store": "disabled",
            "capabilities": [],
            "contract_release_id": null,
            // Superset of ReadinessVector: the ArkTS registerMpExtModules sample reads
            // `readiness().modules` to know which MP* modules to register.
            "modules": self.config.modules,
            "kernel": "mock",
        })
    }

    /// Routes one call synchronously (pure apart from the ticket book / subscriptions).
    fn route(&self, call: &BridgeCall) -> Result<Value, FfiError> {
        if self.is_stopped() {
            return Err(FfiError::not_initialized());
        }
        let short = call
            .event
            .strip_prefix(call.module.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| FfiError::invalid_params(&["event"]))?;
        let (env, data) = envelope::parse(&call.data_json)?;
        self.check_ticket(&env.ticket, &env.app_id)?;
        if let Some(platform) = &call.platform_app_id {
            if platform != &env.app_id {
                tracing::warn!(target: "mp_sdk_c_abi::security", "platform appId cross-check failed");
                return Err(FfiError::ticket_mismatch());
            }
        }
        if !self.config.has_module(&call.module) {
            return Err(FfiError::surface_disabled("module_not_compiled"));
        }
        match (call.module.as_str(), short) {
            (_, "__hello") => Ok(self.hello()),
            ("MPUpdate", "getLaunchInfo") => Ok(json!({
                "version_code": 0, "version_name": "0.0.0-mock", "scene": 1001, "from_cache": false
            })),
            ("MPUpdate", "track") => Ok(self.track(&env.ticket, &data)),
            (_, "watch") => Ok(self.watch(&env.ticket, &call.module)),
            (_, "unwatch") => self.unwatch(&env.ticket, &data),
            _ => Err(FfiError::surface_disabled("not_implemented")),
        }
    }

    fn hello(&self) -> Value {
        json!({
            "bridge_version": envelope::BRIDGE_VERSION,
            "min_bridge_version": envelope::MIN_BRIDGE_VERSION,
            "sdk_version": env!("CARGO_PKG_VERSION"),
            "contract_release_id": null,
            "modules": self.config.modules,
            "capabilities": [],
            "platform": self.config.platform,
        })
    }

    fn watch(&self, ticket: &str, module: &str) -> Value {
        let id = format!("w_{}", self.next_watch.fetch_add(1, Ordering::Relaxed) + 1);
        self.book()
            .watches
            .insert(id.clone(), (ticket.to_owned(), module.to_owned()));
        json!({ "sub": id })
    }

    fn unwatch(&self, ticket: &str, data: &Value) -> Result<Value, FfiError> {
        let sub = data
            .get("sub")
            .and_then(Value::as_str)
            .ok_or_else(|| FfiError::invalid_params(&["sub"]))?;
        let mut book = self.book();
        if book.watches.get(sub).is_some_and(|(t, _)| t == ticket) {
            book.watches.remove(sub);
        }
        Ok(json!({}))
    }

    fn track(&self, ticket: &str, data: &Value) -> Value {
        let queued = data
            .get("events")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let watch_ids: Vec<String> = self
            .book()
            .watches
            .iter()
            .filter(|(_, (t, m))| t == ticket && m == "MPUpdate")
            .map(|(id, _)| id.clone())
            .collect();
        let vector = self.readiness_value();
        for watch in watch_ids {
            self.subs.emit_matching("MPUpdate", ticket, |_| {
                json!({
                    "type": "event",
                    "sub": watch,
                    "seq": self.seq.fetch_add(1, Ordering::Relaxed) + 1,
                    "payload": { "kind": "readiness", "vector": vector },
                })
                .to_string()
            });
        }
        json!({ "queued": queued })
    }

    /// Launch preparation body (runs on the blocking pool).
    fn launch_plan(&self, app_id: &str) -> Result<Value, FfiError> {
        if self.is_stopped() {
            return Err(FfiError::not_initialized());
        }
        let key_req = json!({ "ns": "device", "key": "device_key" }).to_string();
        match self.ports.call(PORT_SECURE_STORAGE_GET, &key_req) {
            Ok(Some(_)) => {}
            Ok(None) => {
                let put = json!({ "ns": "device", "key": "device_key", "value_b64": "bW9jaw" });
                self.ports.call(PORT_SECURE_STORAGE_PUT, &put.to_string())?;
            }
            Err(e) if e.code == codes::SURFACE_DISABLED => {}
            Err(e) => return Err(e),
        }
        let ticket = format!(
            "mplt_mock{}",
            self.next_ticket.fetch_add(1, Ordering::Relaxed) + 1
        );
        {
            let mut book = self.book();
            if let Some(old) = book.by_app.insert(app_id.to_owned(), ticket.clone()) {
                book.tickets.remove(&old);
            }
            book.tickets.insert(ticket.clone(), app_id.to_owned());
        }
        Ok(json!({
            "allowed": true,
            "reason": null,
            "action": null,
            "app_id": app_id,
            "ticket": ticket,
            "manifest_url": format!(
                "{}/v1/dist/apps/{}/manifest?mt=mpmt_mock&lang={}",
                self.config.base_url, app_id, self.config.locale
            ),
            "entry_path": "",
        }))
    }

    fn valid_app_id(app_id: &str) -> bool {
        !app_id.is_empty()
            && app_id.len() <= 128
            && app_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }
}

impl SdkKernel for MockKernel {
    fn bridge_invoke(&self, call: BridgeCall, done: Completion) {
        let state = Arc::clone(&self.state);
        let spawned = spawn_blocking(move || {
            let outcome = state.route(&call).map(|v| v.to_string()).map_err(|e| {
                let rid = envelope::peek_rid(&call.data_json);
                (e.code, e.to_bridge_fail_json(&call.event, rid.as_deref()))
            });
            done.complete(outcome);
        });
        // On spawn failure the closure (and its Completion) is dropped, which fires 1000.
        if spawned.is_err() {
            tracing::error!(target: "mp_sdk_c_abi", "failed to spawn bridge worker");
        }
    }

    fn bridge_subscribe(
        &self,
        module: &str,
        ticket: &str,
        sink: EventSink,
    ) -> Result<u64, FfiError> {
        let s = &self.state;
        if s.is_stopped() {
            return Err(FfiError::not_initialized());
        }
        if !s.config.has_module(module) {
            return Err(FfiError::surface_disabled("module_not_compiled"));
        }
        if !s.book().tickets.contains_key(ticket) {
            return Err(FfiError::ticket_mismatch());
        }
        Ok(s.subs.insert(module, ticket, sink))
    }

    fn unsubscribe(&self, sub_id: u64) {
        self.state.subs.remove(sub_id);
    }

    fn prepare_launch(&self, app_id: &str, done: Completion) {
        if !MockState::valid_app_id(app_id) {
            done.reject_err(&FfiError::invalid_params(&["app_id"]));
            return;
        }
        let state = Arc::clone(&self.state);
        let app_id = app_id.to_owned();
        let spawned = spawn_blocking(move || match state.launch_plan(&app_id) {
            Ok(plan) => done.resolve(&plan.to_string()),
            Err(e) => done.reject_err(&e),
        });
        if spawned.is_err() {
            tracing::error!(target: "mp_sdk_c_abi", "failed to spawn launch worker");
        }
    }

    fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> Result<(), FfiError> {
        if self.state.is_stopped() {
            return Err(FfiError::not_initialized());
        }
        self.state.check_ticket(ticket, app_id)
    }

    fn ticket_of(&self, app_id: &str) -> Option<String> {
        self.state.book().by_app.get(app_id).cloned()
    }

    fn readiness_json(&self) -> String {
        self.state.readiness_value().to_string()
    }

    fn shutdown(&self, done: Completion) {
        let s = &self.state;
        s.stopped.store(true, Ordering::Release);
        s.subs.clear();
        {
            let mut book = s.book();
            book.tickets.clear();
            book.by_app.clear();
            book.watches.clear();
        }
        done.resolve("{}");
    }
}
