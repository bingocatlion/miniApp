//! Subscription table with the "no event after unsubscribe returns" guarantee.
//!
//! Each entry carries a gate mutex held while an event is delivered. `unsubscribe` removes the
//! entry and then takes the gate, so once it returns no delivery is in flight and none will start.
//! A callback that unsubscribes its own subscription (re-entrant, same thread) skips the gate to
//! avoid self-deadlock; the in-flight delivery is then the last one.

use crate::callbacks::EventSink;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

thread_local! {
    static DELIVERING: Cell<u64> = const { Cell::new(0) };
}

/// One live subscription.
pub struct SubEntry {
    /// Module the subscription belongs to.
    pub module: String,
    /// Ticket the subscription is bound to.
    pub ticket: String,
    sink: EventSink,
    active: Mutex<bool>,
}

/// Thread-safe `sub_id → SubEntry` table.
#[derive(Default)]
pub struct SubTable {
    next: AtomicU64,
    entries: Mutex<HashMap<u64, Arc<SubEntry>>>,
}

impl SubTable {
    /// Inserts a subscription and returns its non-zero id.
    pub fn insert(&self, module: &str, ticket: &str, sink: EventSink) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = Arc::new(SubEntry {
            module: module.to_owned(),
            ticket: ticket.to_owned(),
            sink,
            active: Mutex::new(true),
        });
        self.lock().insert(id, entry);
        id
    }

    /// Removes `sub_id`; idempotent. Output: whether it was present.
    pub fn remove(&self, sub_id: u64) -> bool {
        let entry = self.lock().remove(&sub_id);
        let Some(entry) = entry else { return false };
        if DELIVERING.with(Cell::get) != sub_id {
            let mut active = entry.active.lock().unwrap_or_else(|p| p.into_inner());
            *active = false;
        }
        true
    }

    /// Removes every subscription (shutdown).
    pub fn clear(&self) {
        let ids: Vec<u64> = self.lock().keys().copied().collect();
        for id in ids {
            self.remove(id);
        }
    }

    /// Number of live subscriptions.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether the table is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Delivers `make(sub_id)` to every live subscription matching `module` and `ticket`.
    pub fn emit_matching(&self, module: &str, ticket: &str, make: impl Fn(u64) -> String) {
        let targets: Vec<(u64, Arc<SubEntry>)> = self
            .lock()
            .iter()
            .filter(|(_, e)| e.module == module && e.ticket == ticket)
            .map(|(id, e)| (*id, Arc::clone(e)))
            .collect();
        for (id, entry) in targets {
            let active = entry.active.lock().unwrap_or_else(|p| p.into_inner());
            if !*active {
                continue;
            }
            let json = make(id);
            DELIVERING.with(|d| d.set(id));
            entry.sink.emit(id, &json);
            DELIVERING.with(|d| d.set(0));
            drop(active);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Arc<SubEntry>>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callbacks::UserData;
    use std::ffi::c_void;
    use std::os::raw::c_char;
    use std::sync::atomic::AtomicUsize;

    static COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn count(_s: u64, _j: *const c_char, _u: *mut c_void) {
        COUNT.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn ids_are_non_zero_and_remove_is_idempotent() {
        let t = SubTable::default();
        let id = t.insert(
            "MPUpdate",
            "t",
            EventSink::new(count, UserData(std::ptr::null_mut())),
        );
        assert_ne!(id, 0);
        assert!(t.remove(id));
        assert!(!t.remove(id));
        assert!(t.is_empty());
    }

    #[test]
    fn emit_only_reaches_matching_live_entries() {
        let t = SubTable::default();
        let sink = EventSink::new(count, UserData(std::ptr::null_mut()));
        let a = t.insert("MPUpdate", "t1", sink);
        t.insert("MPUpdate", "t2", sink);
        t.insert("MPAuth", "t1", sink);
        let before = COUNT.load(Ordering::SeqCst);
        t.emit_matching("MPUpdate", "t1", |_| "{}".into());
        assert_eq!(COUNT.load(Ordering::SeqCst) - before, 1);
        t.remove(a);
        t.emit_matching("MPUpdate", "t1", |_| "{}".into());
        assert_eq!(COUNT.load(Ordering::SeqCst) - before, 1);
        t.clear();
        assert!(t.is_empty());
    }
}
