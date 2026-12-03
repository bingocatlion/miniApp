//! Short-lived markers for console sessions already revoked in PostgreSQL.

use std::time::Duration;

use mp_infra::cache::CacheClient;

use super::console::{Audience, ConsoleIdentity};

const REVOCATION_TTL: u64 = 60;
const CACHE_TIMEOUT: Duration = Duration::from_millis(100);

/// Accelerates rejected credentials without caching successful authentication.
#[derive(Clone)]
pub(crate) struct ConsoleRevocations {
    cache: CacheClient,
}

impl ConsoleRevocations {
    /// Uses the configured environment's Redis namespace.
    pub(crate) fn new(cache: CacheClient) -> Self {
        Self { cache }
    }

    /// Checks for a known revocation. Misses and cache failures use PostgreSQL.
    pub(crate) async fn contains(&self, audience: Audience, identity: ConsoleIdentity) -> bool {
        let key = revocation_key(audience, identity);
        let value = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache
                .connect()
                .await?
                .get::<Option<String>>(&key)
                .await
        })
        .await;
        matches!(value, Ok(Ok(Some(marker))) if marker == "1")
    }

    /// Stores a marker only after revocation has been observed or committed in PostgreSQL.
    pub(crate) async fn remember(&self, audience: Audience, identity: ConsoleIdentity) {
        let key = revocation_key(audience, identity);
        let cached = tokio::time::timeout(CACHE_TIMEOUT, async {
            self.cache
                .connect()
                .await?
                .set(&key, b"1", Some(REVOCATION_TTL))
                .await
        })
        .await;
        if !matches!(cached, Ok(Ok(()))) {
            tracing::debug!(
                audience = audience.as_str(),
                "console revocation cache write unavailable"
            );
        }
    }
}

/// Scopes the marker to the same tenant and audience as the verified session.
fn revocation_key(audience: Audience, identity: ConsoleIdentity) -> String {
    format!(
        "mp:revoked:sid:{}:{}:{}",
        identity.tenant_id,
        audience.as_str(),
        identity.session_id
    )
}
