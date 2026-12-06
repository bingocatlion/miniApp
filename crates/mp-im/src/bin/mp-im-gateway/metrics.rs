//! Process-local metrics for the independent gateway.

use actix_web::{web, HttpResponse};
use mp_kernel::im_push::DevicePushProvider;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct PushCredentialMetrics {
    apns: AtomicU64,
    fcm: AtomicU64,
    harmony: AtomicU64,
}

impl PushCredentialMetrics {
    /// Counts a rejected provider attempt without identifying the tenant or device.
    pub(super) fn record_rejection(&self, provider: DevicePushProvider) {
        self.counter(provider).fetch_add(1, Ordering::Relaxed);
    }

    /// Selects a series from the fixed set of supported providers.
    fn counter(&self, provider: DevicePushProvider) -> &AtomicU64 {
        match provider {
            DevicePushProvider::Apns => &self.apns,
            DevicePushProvider::Fcm => &self.fcm,
            DevicePushProvider::Harmony => &self.harmony,
        }
    }
}

/// Exposes the standard Prometheus text format, including zero-valued series at startup.
pub(super) async fn scrape(metrics: web::Data<PushCredentialMetrics>) -> HttpResponse {
    const NAME: &str = "mp_im_push_credential_invalid_total";
    let mut body = format!(
        "# HELP {NAME} Total upstream push credential rejections by provider\n# TYPE {NAME} counter\n"
    );
    for provider in [
        DevicePushProvider::Apns,
        DevicePushProvider::Fcm,
        DevicePushProvider::Harmony,
    ] {
        let count = metrics.counter(provider).load(Ordering::Relaxed);
        writeln!(body, "{NAME}{{provider=\"{}\"}} {count}", provider.as_str())
            .expect("writing a metric to a string");
    }
    HttpResponse::Ok()
        .content_type("text/plain; version=0.0.4; charset=utf-8")
        .body(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scrapes counters after several rejections without attributing them to another provider.
    #[tokio::test]
    async fn should_export_separate_provider_counts_when_credentials_are_rejected() {
        // given
        let metrics = web::Data::new(PushCredentialMetrics::default());
        metrics.record_rejection(DevicePushProvider::Apns);
        metrics.record_rejection(DevicePushProvider::Apns);
        metrics.record_rejection(DevicePushProvider::Harmony);

        // when
        let response = scrape(metrics).await;
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .unwrap();

        // then
        let samples: Vec<_> = std::str::from_utf8(&body)
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(
            samples,
            [
                "mp_im_push_credential_invalid_total{provider=\"apns\"} 2",
                "mp_im_push_credential_invalid_total{provider=\"fcm\"} 0",
                "mp_im_push_credential_invalid_total{provider=\"harmony\"} 1",
            ]
        );
    }
}
