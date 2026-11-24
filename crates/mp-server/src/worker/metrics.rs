//! Worker metrics (`services/mp-server.md` §9): `mp_worker_lease_held{name}` and
//! `mp_worker_tick_errors_total{name}`. Process-local values; the Prometheus exposition reads them (task 13.x).

use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

static LEASE_HELD: LazyLock<Mutex<BTreeMap<String, i64>>> = LazyLock::new(Default::default);
static TICK_ERRORS: LazyLock<Mutex<BTreeMap<String, u64>>> = LazyLock::new(Default::default);
static OUTBOX_PENDING: LazyLock<Mutex<BTreeMap<String, i64>>> = LazyLock::new(Default::default);

/// Sets the current undelivered outbox backlog for one domain.
pub fn set_outbox_pending(domain: &str, pending: i64) {
    OUTBOX_PENDING
        .lock()
        .insert(domain.to_owned(), pending.max(0));
}

/// Current undelivered outbox backlog for one domain.
pub fn outbox_pending(domain: &str) -> i64 {
    OUTBOX_PENDING.lock().get(domain).copied().unwrap_or(0)
}

/// Snapshot of all domain outbox backlog gauges.
pub fn outbox_pending_snapshot() -> BTreeMap<String, i64> {
    OUTBOX_PENDING.lock().clone()
}

/// Sets `mp_worker_lease_held{name}` (1 while this process holds the lease, else 0).
pub fn set_lease_held(name: &str, held: bool) {
    LEASE_HELD.lock().insert(name.to_string(), i64::from(held));
}

/// Current `mp_worker_lease_held{name}`.
pub fn lease_held(name: &str) -> i64 {
    LEASE_HELD.lock().get(name).copied().unwrap_or(0)
}

/// Increments `mp_worker_tick_errors_total{name}`.
pub fn inc_tick_errors(name: &str) {
    *TICK_ERRORS.lock().entry(name.to_string()).or_default() += 1;
}

/// Current `mp_worker_tick_errors_total{name}`.
pub fn tick_errors_total(name: &str) -> u64 {
    TICK_ERRORS.lock().get(name).copied().unwrap_or(0)
}

/// Snapshot of both families, for the metrics endpoint and `admin.system.metrics`.
pub fn snapshot() -> (BTreeMap<String, i64>, BTreeMap<String, u64>) {
    (LEASE_HELD.lock().clone(), TICK_ERRORS.lock().clone())
}

/// Exposes the live worker and outbox data through the platform metrics endpoint.
pub(crate) fn append_prometheus_metrics(output: &mut String) {
    use crate::observability::metrics::escape_label_value;
    use std::fmt::Write;

    let (leases, errors) = snapshot();
    let _ = writeln!(
        output,
        "# HELP mp_worker_lease_held Whether this process holds the named worker lease"
    );
    let _ = writeln!(output, "# TYPE mp_worker_lease_held gauge");
    for (name, held) in leases {
        let _ = writeln!(
            output,
            "mp_worker_lease_held{{name=\"{}\"}} {held}",
            escape_label_value(&name)
        );
    }
    let _ = writeln!(
        output,
        "# HELP mp_worker_tick_errors_total Failed worker ticks"
    );
    let _ = writeln!(output, "# TYPE mp_worker_tick_errors_total counter");
    for (name, count) in errors {
        let _ = writeln!(
            output,
            "mp_worker_tick_errors_total{{name=\"{}\"}} {count}",
            escape_label_value(&name)
        );
    }
    let _ = writeln!(
        output,
        "# HELP mp_outbox_pending Number of undelivered outbox rows by domain"
    );
    let _ = writeln!(output, "# TYPE mp_outbox_pending gauge");
    for (domain, count) in outbox_pending_snapshot() {
        let _ = writeln!(
            output,
            "mp_outbox_pending{{domain=\"{}\"}} {count}",
            escape_label_value(&domain)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_held_and_errors_per_name() {
        set_lease_held("m_test_a", true);
        assert_eq!(lease_held("m_test_a"), 1);
        set_lease_held("m_test_a", false);
        assert_eq!(lease_held("m_test_a"), 0);
        assert_eq!(lease_held("m_test_unknown"), 0);
        inc_tick_errors("m_test_b");
        inc_tick_errors("m_test_b");
        assert_eq!(tick_errors_total("m_test_b"), 2);
        assert!(snapshot().1.contains_key("m_test_b"));
    }
}
