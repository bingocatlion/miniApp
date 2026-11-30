//! Platform metric adapter for the shared Updates cleanup runtime.

pub use mp_im::updates::cleanup::*;

use crate::monitoring::SystemMetrics;

impl executor::CleanupMetrics for SystemMetrics {
    fn record_updates_cleanup_executed(&self) {
        SystemMetrics::record_updates_cleanup_executed(self);
    }

    fn record_updates_cleanup_failed(&self) {
        SystemMetrics::record_updates_cleanup_failed(self);
    }

    fn set_updates_l1_gc_lag_seconds(&self, seconds: u64) {
        SystemMetrics::set_updates_l1_gc_lag_seconds(self, seconds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn shared_cleanup_reports_to_platform_metrics() {
        let metrics = SystemMetrics::default();
        let observer: &dyn executor::CleanupMetrics = &metrics;
        observer.record_updates_cleanup_executed();
        observer.record_updates_cleanup_failed();
        observer.set_updates_l1_gc_lag_seconds(17);

        assert_eq!(
            metrics
                .updates
                .cleanup_executed_total
                .load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.cleanup_failed_total.load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            metrics.updates.l1_gc_lag_seconds.load(Ordering::Relaxed),
            17
        );
    }
}
