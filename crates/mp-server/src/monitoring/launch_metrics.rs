//! Bounded counters for distribution launch decisions.

use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::services::launch_check::{LaunchDecision, LaunchDenialReason};

const LABELS: [(bool, &str); 5] = [
    (true, "allowed"),
    (false, "suspended"),
    (false, "delisted"),
    (false, "host_not_bound"),
    (false, "dimina_too_old"),
];

#[derive(Default)]
pub(crate) struct LaunchMetrics {
    counts: [AtomicU64; LABELS.len()],
}

impl LaunchMetrics {
    /// Record a business outcome using labels defined by the server.
    pub(crate) fn record(&self, decision: LaunchDecision) {
        let index = match decision {
            LaunchDecision::Allowed => 0,
            LaunchDecision::Denied { reason, .. } => match reason {
                LaunchDenialReason::Suspended => 1,
                LaunchDenialReason::Delisted => 2,
                LaunchDenialReason::HostNotBound => 3,
                LaunchDenialReason::DiminaTooOld => 4,
            },
        };
        self.counts[index].fetch_add(1, Ordering::Relaxed);
    }

    /// Expose admitted and refused decisions in Prometheus format.
    pub(super) fn append(&self, output: &mut String) {
        output.push_str("# HELP mp_launch_check_total Distribution launch decisions\n");
        output.push_str("# TYPE mp_launch_check_total counter\n");
        for ((allowed, reason), counter) in LABELS.iter().zip(&self.counts) {
            let _ = writeln!(
                output,
                "mp_launch_check_total{{allowed=\"{allowed}\",reason=\"{reason}\"}} {}",
                counter.load(Ordering::Relaxed)
            );
        }
    }
}
