//! External push domain and persistence contracts.

#[cfg(feature = "external-push")]
pub mod apns;
#[cfg(feature = "redis-cache")]
pub mod cluster;
#[cfg(all(feature = "external-push", feature = "postgres"))]
pub mod credential_source;
pub mod delivery_bridge;
pub mod device_presence;
#[cfg(feature = "external-push")]
pub mod dispatch;
pub mod endpoint;
pub mod endpoint_contract;
#[cfg(feature = "push-tokens")]
pub mod endpoint_outbox;
#[cfg(feature = "external-push")]
pub mod event_delivery;
pub mod external_push_failure_store;
#[cfg(feature = "external-push")]
pub mod external_push_policy;
#[cfg(feature = "external-push")]
pub mod fcm;
#[cfg(feature = "external-push")]
pub mod harmony;
#[cfg(feature = "postgres")]
pub(crate) mod offline_outbox;
#[cfg(feature = "external-push")]
pub mod plain_dm;
#[cfg(all(feature = "external-push", feature = "postgres"))]
pub mod plain_dm_dispatch;
#[cfg(feature = "gateway-bin")]
pub mod plain_dm_retry;
#[cfg(feature = "postgres")]
pub mod postgres_endpoints;
#[cfg(feature = "external-push")]
pub mod provider;
#[cfg(feature = "redis-cache")]
pub mod redis_cluster;
#[cfg(feature = "external-push")]
pub mod retry;
#[cfg(feature = "external-push")]
pub mod retry_config;
#[cfg(feature = "scylla-backend")]
pub mod scylla_endpoints;
#[cfg(all(test, feature = "external-push"))]
mod test_http;
#[cfg(feature = "push-tokens")]
pub mod token_envelope;
#[cfg(feature = "push-tokens")]
pub mod token_key_retirement;
#[cfg(feature = "push-tokens")]
pub mod token_registration;
#[cfg(feature = "push-tokens")]
pub mod token_rpc;
#[cfg(feature = "external-push")]
pub mod token_targets;
#[cfg(feature = "external-push")]
pub mod web_push;
