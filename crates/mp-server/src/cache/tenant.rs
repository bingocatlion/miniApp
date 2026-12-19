//! Cache access bound to a resolved request tenant.

use mp_infra::cache::{CacheConnection, CacheOperationError, CachePolicyError};
use uuid::Uuid;

use crate::middleware::TenantContext;

/// Accesses cache entries for the tenant in the supplied request context.
pub struct TenantCache {
    tenant_id: Uuid,
}

impl TenantCache {
    /// Bind cache operations to the tenant already resolved by middleware.
    pub fn for_tenant(context: &TenantContext) -> Self {
        Self::for_tenant_id(context.tenant_id)
    }

    /// Binds maintenance operations to their database-resolved tenant.
    pub(crate) fn for_tenant_id(tenant_id: Uuid) -> Self {
        Self { tenant_id }
    }

    /// Read an entry by domain and resource ID within this tenant.
    pub async fn get(
        &self,
        connection: &mut CacheConnection,
        domain: &str,
        resource_id: &str,
    ) -> Result<Option<Vec<u8>>, CacheOperationError> {
        let key = self.logical_key(domain, resource_id)?;
        connection.get(&key).await
    }

    /// Remove an entry by domain and resource ID within this tenant.
    pub async fn delete(
        &self,
        connection: &mut CacheConnection,
        domain: &str,
        resource_id: &str,
    ) -> Result<(), CacheOperationError> {
        let key = self.logical_key(domain, resource_id)?;
        connection.delete(&key).await
    }

    /// Store an entry by domain and resource ID with a positive TTL in seconds.
    pub async fn set(
        &self,
        connection: &mut CacheConnection,
        domain: &str,
        resource_id: &str,
        value: &[u8],
        ttl_seconds: u64,
    ) -> Result<(), CacheOperationError> {
        let key = self.logical_key(domain, resource_id)?;
        connection.set(&key, value, Some(ttl_seconds)).await
    }

    /// Construct the logical address using the bound tenant and relative components.
    fn logical_key(&self, domain: &str, resource_id: &str) -> Result<String, CachePolicyError> {
        if [domain, resource_id]
            .iter()
            .any(|part| part.trim().is_empty() || part.contains(':'))
        {
            return Err(CachePolicyError::InvalidKeySegment);
        }
        Ok(format!("mp:{}:{domain}:{resource_id}", self.tenant_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_infra::redis_state::RedisStateClient;

    /// Create the context that the server's middleware would attach to a request.
    fn context(id: u128) -> TenantContext {
        let tenant_id = Uuid::from_u128(id);
        TenantContext {
            tenant_id,
            tenant_domain: tenant_id.to_string(),
            tenant_status: "active".into(),
            is_system_admin: false,
        }
    }

    /// The same resource ID produces a different address for each request tenant.
    #[test]
    fn should_address_a_resource_using_the_bound_tenant() {
        let a = context(10);
        let b = context(20);
        let resource_id = "miniapp-23";
        let key_a = TenantCache::for_tenant(&a)
            .logical_key("manifest", resource_id)
            .unwrap();
        let key_b = TenantCache::for_tenant(&b)
            .logical_key("manifest", resource_id)
            .unwrap();

        assert_eq!(key_a, format!("mp:{}:manifest:{resource_id}", a.tenant_id));
        assert_eq!(key_b, format!("mp:{}:manifest:{resource_id}", b.tenant_id));
        assert_ne!(key_a, key_b);
    }

    /// Full keys and empty or delimited parts are invalid domains and resource IDs.
    #[test]
    fn should_reject_full_keys_and_empty_segments() {
        let a = context(10);
        let b = context(20);
        let cache = TenantCache::for_tenant(&a);
        let foreign = format!("mp:{}:manifest:resource", b.tenant_id);
        for (domain, resource_id) in [
            (foreign.as_str(), "resource"),
            ("manifest", foreign.as_str()),
            ("other:domain", "resource"),
            ("", "resource"),
            ("manifest", "  "),
        ] {
            assert!(cache.logical_key(domain, resource_id).is_err());
        }
    }

    /// The backend never returns the other tenant's value, even with the same resource ID.
    #[tokio::test]
    async fn should_isolate_existing_values_and_apply_the_deployment_prefix_in_redis() {
        let Ok(url) = std::env::var("MP_TEST_REDIS_URL") else {
            eprintln!("skip real tenant cache test: set MP_TEST_REDIS_URL");
            return;
        };
        let prefix = format!("mp:test:tenant-cache:{}:", Uuid::new_v4());
        let client =
            CacheClient::open(&url, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
        let mut connection = client.connect().await.unwrap();
        let a = context(10);
        let b = context(20);
        let cache_a = TenantCache::for_tenant(&a);
        let cache_b = TenantCache::for_tenant(&b);
        let resource_id = "miniapp-23";

        cache_b
            .set(&mut connection, "manifest", resource_id, b"tenant-b", 60)
            .await
            .unwrap();
        assert_eq!(
            cache_a
                .get(&mut connection, "manifest", resource_id)
                .await
                .unwrap(),
            None
        );
        cache_a
            .set(&mut connection, "manifest", resource_id, b"tenant-a", 60)
            .await
            .unwrap();
        assert_eq!(
            cache_a
                .get(&mut connection, "manifest", resource_id)
                .await
                .unwrap()
                .as_deref(),
            Some(&b"tenant-a"[..])
        );
        assert_eq!(
            cache_b
                .get(&mut connection, "manifest", resource_id)
                .await
                .unwrap()
                .as_deref(),
            Some(&b"tenant-b"[..])
        );

        let mut observer = RedisStateClient::open(&url).unwrap().connect().unwrap();
        let physical_key = format!("{prefix}{}:manifest:{resource_id}", b.tenant_id);
        assert_eq!(
            observer.get_bytes(&physical_key).unwrap().as_deref(),
            Some(&b"tenant-b"[..])
        );
        assert!((1..=60).contains(&observer.ttl(&physical_key).unwrap()));
    }
}
