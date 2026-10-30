//! Configuration-backed `messages.getSavedGifs` RPC handler.

use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use sha2::{Digest, Sha256};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    messages_saved_gifs, ApiMethodId, MessagesGetSavedGifsRequest, MessagesGetSavedGifsResponse,
    MessagesSavedGifs, MessagesSavedGifsCtor, MessagesSavedGifsNotModifiedCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::repository::TenantAppMappingRepository;

const SAVED_GIFS_EMPTY_ENV: &str = "IM_SAVED_GIFS_EMPTY";
const EMPTY_CATALOG_VERSION: &str = "messages.saved-gifs.empty.v1";

/// Registers the explicitly configured empty saved-GIF catalog before legacy handlers.
pub fn register_saved_gifs_handlers(
    registry: &mut MethodRegistry,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetsavedgifs as i32,
            name: "messages.getSavedGifs".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetSavedGifsHandler::from_environment(
            tenant_app_mappings,
        )),
    );
}

struct MessagesGetSavedGifsHandler {
    hash: Result<i64, ProtocolError>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetSavedGifsHandler {
    fn from_environment(tenant_app_mappings: Arc<dyn TenantAppMappingRepository>) -> Self {
        Self {
            hash: empty_catalog_hash_from_env(),
            tenant_app_mappings,
        }
    }

    #[cfg(test)]
    fn configured_empty(tenant_app_mappings: Arc<dyn TenantAppMappingRepository>) -> Self {
        Self {
            hash: Ok(empty_catalog_hash()),
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetSavedGifsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_tenant_app_scope(context, &*self.tenant_app_mappings)?;
        let request = MessagesGetSavedGifsRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let hash = self.hash.clone()?;
        let kind = if request.hash == hash {
            messages_saved_gifs::Kind::MessagesSavedGifsNotModified(
                MessagesSavedGifsNotModifiedCtor {},
            )
        } else {
            messages_saved_gifs::Kind::MessagesSavedGifs(MessagesSavedGifsCtor {
                hash,
                gifs: Vec::new(),
            })
        };
        tracing::debug!(
            method = "messages.getSavedGifs",
            catalog_state = "configured_empty",
            "saved-GIF catalog query completed"
        );
        Ok(MessagesGetSavedGifsResponse {
            result: Some(MessagesSavedGifs { kind: Some(kind) }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetsavedgifs as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn empty_catalog_hash_from_env() -> Result<i64, ProtocolError> {
    std::env::var(SAVED_GIFS_EMPTY_ENV)
        .map_err(|_| required_error())
        .and_then(|value| empty_catalog_hash_from_value(&value))
}

fn empty_catalog_hash_from_value(value: &str) -> Result<i64, ProtocolError> {
    if value == "true" {
        Ok(empty_catalog_hash())
    } else {
        Err(invalid_catalog_error())
    }
}

fn empty_catalog_hash() -> i64 {
    let digest = Sha256::digest(EMPTY_CATALOG_VERSION.as_bytes());
    let value = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]) & 0x7fff_ffff_ffff_ffff;
    i64::try_from(value.max(1)).expect("masked SHA-256 prefix fits in i64")
}

fn required_error() -> ProtocolError {
    ProtocolError::RpcError {
        code: 503,
        message: format!("{SAVED_GIFS_EMPTY_ENV}_REQUIRED"),
    }
}

fn invalid_catalog_error() -> ProtocolError {
    ProtocolError::RpcError {
        code: 503,
        message: format!("{SAVED_GIFS_EMPTY_ENV}_INVALID"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::tenant_app_scope::test_support::{
        authenticated_tenant_context, mappings,
    };

    fn context() -> RpcContext {
        authenticated_tenant_context(ApiMethodId::ApiMessagesGetsavedgifs as i32, Some(9))
    }

    #[test]
    fn unconfigured_catalog_fails_closed() {
        let error = MessagesGetSavedGifsHandler::from_environment(mappings(true))
            .handle(
                &context(),
                &MessagesGetSavedGifsRequest { hash: 0 }.encode_to_vec(),
            )
            .expect_err("missing catalog configuration must fail closed");
        assert!(matches!(error, ProtocolError::RpcError { code: 503, .. }));
    }

    #[test]
    fn configured_empty_catalog_returns_server_derived_hash() {
        let response = MessagesGetSavedGifsHandler::configured_empty(mappings(true))
            .handle(
                &context(),
                &MessagesGetSavedGifsRequest { hash: 123 }.encode_to_vec(),
            )
            .expect("configured catalog succeeds");
        let decoded = MessagesGetSavedGifsResponse::decode(response.as_slice()).expect("decode");
        let Some(messages_saved_gifs::Kind::MessagesSavedGifs(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected full configured empty catalog");
        };
        assert_eq!(value.hash, empty_catalog_hash());
        assert_ne!(value.hash, 123);
        assert!(value.gifs.is_empty());
    }

    #[test]
    fn matching_hash_returns_not_modified() {
        let response = MessagesGetSavedGifsHandler::configured_empty(mappings(true))
            .handle(
                &context(),
                &MessagesGetSavedGifsRequest {
                    hash: empty_catalog_hash(),
                }
                .encode_to_vec(),
            )
            .expect("matching hash succeeds");
        let decoded = MessagesGetSavedGifsResponse::decode(response.as_slice()).expect("decode");
        assert!(matches!(
            decoded.result.expect("result").kind,
            Some(messages_saved_gifs::Kind::MessagesSavedGifsNotModified(_))
        ));
    }

    #[test]
    fn invalid_catalog_configuration_is_rejected() {
        assert!(empty_catalog_hash_from_value("false").is_err());
    }

    #[test]
    fn registration_uses_fixed_wire_method_id() {
        let registry = &mut MethodRegistry::new(
            std::sync::Arc::new(crate::messaging::gateway::rate_limiter::RateLimiter::new(
                Default::default(),
            )),
            std::sync::Arc::new(crate::messaging::gateway::audit::GatewayAuditLogger::new()),
        );
        register_saved_gifs_handlers(registry, mappings(true));
        let metadata = registry
            .get_meta(ApiMethodId::ApiMessagesGetsavedgifs as i32)
            .expect("registered");
        assert_eq!(metadata.name, "messages.getSavedGifs");
        assert!(metadata.requires_auth);
        assert!(!metadata.mutating);
    }

    #[test]
    fn saved_gifs_rejects_missing_or_unmapped_tenant_app_before_decoding() {
        let missing = MessagesGetSavedGifsHandler::configured_empty(mappings(true))
            .handle(
                &authenticated_tenant_context(ApiMethodId::ApiMessagesGetsavedgifs as i32, None),
                &[],
            )
            .expect_err("missing app must precede decoding");
        assert!(matches!(
            missing,
            ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
        ));

        let unmapped = MessagesGetSavedGifsHandler::configured_empty(mappings(false))
            .handle(&context(), &[])
            .expect_err("unmapped tenant app must precede decoding");
        assert!(matches!(
            unmapped,
            ProtocolError::AuthenticationFailed(message) if message == "TENANT_APP_SCOPE_MISMATCH"
        ));
    }
}
