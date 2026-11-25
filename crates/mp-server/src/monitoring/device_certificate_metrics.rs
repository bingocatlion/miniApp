//! Process-wide device certificate counters with bounded outcome labels.

use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
};

static ISSUED: AtomicU64 = AtomicU64::new(0);
static DENIED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static REVOKED_HITS: AtomicU64 = AtomicU64::new(0);

/// Counts one issuance outcome without attaching certificate or tenant identifiers.
pub(crate) fn record_issue(result: &Result<String, crate::errors::JsonApiError>) {
    let counter = match result {
        Ok(_) => &ISSUED,
        Err(error) if error.code == crate::errors::ErrorCode::ServiceUnavailable => &FAILED,
        Err(_) => &DENIED,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Counts one online query answered with revoked status.
pub(crate) fn record_revoked_hit() {
    REVOKED_HITS.fetch_add(1, Ordering::Relaxed);
}

/// Exports certificate issuance and revoked status totals.
pub(super) fn append_prometheus_metrics(output: &mut String) {
    let _ = writeln!(output, "# TYPE mp_device_cert_issued_total counter");
    for (label, counter) in [("ok", &ISSUED), ("denied", &DENIED), ("error", &FAILED)] {
        let count = counter.load(Ordering::Relaxed);
        let _ = writeln!(
            output,
            "mp_device_cert_issued_total{{result=\"{label}\"}} {count}"
        );
    }
    let _ = writeln!(output, "# TYPE mp_device_cert_revoked_hits_total counter");
    let _ = writeln!(
        output,
        "mp_device_cert_revoked_hits_total {}",
        REVOKED_HITS.load(Ordering::Relaxed)
    );
}
