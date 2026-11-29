//! External push domain and persistence contracts.

#[cfg(feature = "redis-cache")]
pub mod cluster;
pub mod device_presence;
pub mod endpoint;
pub mod endpoint_contract;
#[cfg(feature = "push-tokens")]
pub mod endpoint_outbox;
pub mod external_push_failure_store;
#[cfg(feature = "postgres")]
pub mod postgres_endpoints;
#[cfg(feature = "push-tokens")]
pub mod token_envelope;
#[cfg(feature = "push-tokens")]
pub mod token_key_retirement;
#[cfg(feature = "push-tokens")]
pub mod token_registration;
#[cfg(feature = "push-tokens")]
pub mod token_rpc;
