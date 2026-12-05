//! Fixed-label counters consumed by the OAuth token alerts.

use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
};

use super::write_prometheus_metric;

const GRANT_LABELS: [&str; 4] = [
    "authorization_code",
    "refresh_token",
    "client_credentials",
    "other",
];
const FAILURE_LABELS: [&str; 5] = [
    "invalid_grant",
    "invalid_client",
    "invalid_scope",
    "reuse",
    "server_error",
];

#[derive(Clone, Copy)]
pub(crate) enum OAuthGrantKind {
    AuthorizationCode,
    RefreshToken,
    ClientCredentials,
    Other,
}

impl OAuthGrantKind {
    /// Maps untrusted form input to a finite set of configured grant labels.
    pub(crate) fn from_form(grant: Option<&str>) -> Self {
        match grant {
            Some("authorization_code") => Self::AuthorizationCode,
            Some("refresh_token") => Self::RefreshToken,
            Some("client_credentials") => Self::ClientCredentials,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum OAuthTokenFailure {
    InvalidGrant,
    InvalidClient,
    InvalidScope,
    Reuse,
    ServerError,
}

#[derive(Default)]
pub(crate) struct OAuthTokenMetrics {
    failures: [[AtomicU64; FAILURE_LABELS.len()]; GRANT_LABELS.len()],
}

impl OAuthTokenMetrics {
    /// Counts a single completed token request failure.
    pub(crate) fn record(&self, grant: OAuthGrantKind, failure: OAuthTokenFailure) {
        self.failures[grant as usize][failure as usize].fetch_add(1, Ordering::Relaxed);
    }

    /// Exports bounded failure series and the aggregate reuse count from the same samples.
    pub(super) fn append(&self, output: &mut String) {
        output.push_str("# HELP mp_oauth_token_failures_total OAuth token grant failures\n");
        output.push_str("# TYPE mp_oauth_token_failures_total counter\n");
        let mut reuse_count: u64 = 0;
        for (grant, counters) in GRANT_LABELS.iter().zip(&self.failures) {
            for (index, (error, counter)) in FAILURE_LABELS.iter().zip(counters).enumerate() {
                let count = counter.load(Ordering::Relaxed);
                let _ = writeln!(
                    output,
                    "mp_oauth_token_failures_total{{grant_type=\"{grant}\",error=\"{error}\"}} {count}"
                );
                if index == OAuthTokenFailure::Reuse as usize {
                    reuse_count = reuse_count.saturating_add(count);
                }
            }
        }
        write_prometheus_metric(
            output,
            "mp_oauth_refresh_reuse_total",
            "OAuth refresh token reuse detections",
            "counter",
            reuse_count,
        );
    }
}
