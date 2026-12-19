//! Worker metrics (`services/mp-server.md` §9): `mp_worker_lease_held{name}` and
//! `mp_worker_tick_errors_total{name}`. Process-local values; the Prometheus exposition reads them (task 13.x).

use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

static LEASE_HELD: LazyLock<Mutex<BTreeMap<String, i64>>> = LazyLock::new(Default::default);
static TICK_ERRORS: LazyLock<Mutex<BTreeMap<String, u64>>> = LazyLock::new(Default::default);
static AUDIT_MIRROR_FAILURES: LazyLock<Mutex<BTreeMap<&'static str, u64>>> =
    LazyLock::new(Default::default);
static OUTBOX: LazyLock<Mutex<BTreeMap<String, OutboxStats>>> = LazyLock::new(Default::default);
static ANALYTICS_FLUSH_LAG: LazyLock<Mutex<BTreeMap<&'static str, i64>>> =
    LazyLock::new(Default::default);
static AUDIT_ARCHIVE_FAILURES: AtomicU64 = AtomicU64::new(0);
static SEARCH_DEAD: AtomicU64 = AtomicU64::new(0);

pub(crate) const ANALYTICS_FLUSHER_LEASE_NAME: &str = "analytics_flusher";

/// Counts search dead letters only after their database transaction commits.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub(crate) fn record_search_dead_letters(count: usize) {
    SEARCH_DEAD.fetch_add(count as u64, Ordering::Relaxed);
}

#[derive(Default)]
struct OutboxStats {
    pending: i64,
    lag_seconds: Option<i64>,
}

/// Sets the current undelivered outbox backlog for one domain.
pub fn set_outbox_pending(domain: &str, pending: i64) {
    OUTBOX.lock().entry(domain.to_owned()).or_default().pending = pending.max(0);
}

/// Records a consistent depth and age snapshot collected by the owned relay worker.
pub(crate) fn record_outbox_backlog(domain: &str, pending: i64, lag_seconds: i64) {
    OUTBOX.lock().insert(
        domain.to_owned(),
        OutboxStats {
            pending: pending.max(0),
            lag_seconds: Some(lag_seconds.max(0)),
        },
    );
}

/// Records the oldest pending event's age once the configured flusher's transaction commits.
#[cfg(feature = "diesel-backend")]
pub(crate) fn record_analytics_flush_lag(backend: &'static str, lag_seconds: i64) {
    ANALYTICS_FLUSH_LAG
        .lock()
        .insert(backend, lag_seconds.max(0));
}

/// Current undelivered outbox backlog for one domain.
pub fn outbox_pending(domain: &str) -> i64 {
    OUTBOX.lock().get(domain).map_or(0, |stats| stats.pending)
}

/// Snapshot of all domain outbox backlog gauges.
pub fn outbox_pending_snapshot() -> BTreeMap<String, i64> {
    OUTBOX
        .lock()
        .iter()
        .map(|(domain, stats)| (domain.clone(), stats.pending))
        .collect()
}

/// Sets `mp_worker_lease_held{name}` (1 while this process holds the lease, else 0).
pub fn set_lease_held(name: &str, held: bool) {
    LEASE_HELD.lock().insert(name.to_string(), i64::from(held));
    if name == ANALYTICS_FLUSHER_LEASE_NAME && !held {
        ANALYTICS_FLUSH_LAG.lock().clear();
    }
}

/// Current `mp_worker_lease_held{name}`.
pub fn lease_held(name: &str) -> i64 {
    LEASE_HELD.lock().get(name).copied().unwrap_or(0)
}

/// Increments `mp_worker_tick_errors_total{name}`.
pub fn inc_tick_errors(name: &str) {
    *TICK_ERRORS.lock().entry(name.to_string()).or_default() += 1;
}

/// Counts a failed attempt to deliver one committed audit row to a secondary sink.
pub(crate) fn inc_audit_mirror_failure(backend: &'static str) {
    *AUDIT_MIRROR_FAILURES.lock().entry(backend).or_default() += 1;
}

/// Counts failures that prevent an audit month from being archived and removed.
#[cfg(feature = "diesel-backend")]
pub(crate) fn inc_audit_archive_failure() {
    AUDIT_ARCHIVE_FAILURES.fetch_add(1, Ordering::Relaxed);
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

    let _ = writeln!(
        output,
        "# HELP mp_analytics_flush_lag_seconds Age of the oldest pending analytics event"
    );
    let _ = writeln!(output, "# TYPE mp_analytics_flush_lag_seconds gauge");
    for (backend, lag) in ANALYTICS_FLUSH_LAG.lock().iter() {
        let _ = writeln!(
            output,
            "mp_analytics_flush_lag_seconds{{backend=\"{backend}\"}} {lag}"
        );
    }

    let _ = writeln!(
        output,
        "# HELP mp_audit_mirror_failures_total Failed audit mirror delivery attempts"
    );
    let _ = writeln!(output, "# TYPE mp_audit_mirror_failures_total counter");
    for (backend, count) in AUDIT_MIRROR_FAILURES.lock().iter() {
        let _ = writeln!(
            output,
            "mp_audit_mirror_failures_total{{backend=\"{backend}\"}} {count}"
        );
    }

    let _ = writeln!(
        output,
        "# HELP mp_search_dead_total Search projections that exhausted delivery attempts"
    );
    let _ = writeln!(output, "# TYPE mp_search_dead_total counter");
    let _ = writeln!(
        output,
        "mp_search_dead_total {}",
        SEARCH_DEAD.load(Ordering::Relaxed)
    );

    let _ = writeln!(
        output,
        "# HELP mp_audit_archive_failures_total Audit archive attempts that retained their partition"
    );
    let _ = writeln!(output, "# TYPE mp_audit_archive_failures_total counter");
    let _ = writeln!(
        output,
        "mp_audit_archive_failures_total {}",
        AUDIT_ARCHIVE_FAILURES.load(Ordering::Relaxed)
    );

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
    let outboxes = OUTBOX.lock();
    for (domain, stats) in outboxes.iter() {
        let _ = writeln!(
            output,
            "mp_outbox_pending{{domain=\"{}\"}} {}",
            escape_label_value(domain),
            stats.pending
        );
    }
    let _ = writeln!(
        output,
        "# HELP mp_outbox_lag_seconds Age of the oldest pending outbox row"
    );
    let _ = writeln!(output, "# TYPE mp_outbox_lag_seconds gauge");
    for (domain, stats) in outboxes.iter() {
        if let Some(lag) = stats.lag_seconds {
            let _ = writeln!(
                output,
                "mp_outbox_lag_seconds{{domain=\"{}\"}} {lag}",
                escape_label_value(domain)
            );
        }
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
