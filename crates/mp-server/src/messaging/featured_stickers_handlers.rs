//! Configuration-backed `messages.getFeaturedStickers` RPC handler.

use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use sha2::{Digest, Sha256};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    messages_featured_stickers, ApiMethodId, MessagesFeaturedStickers,
    MessagesFeaturedStickersCtor, MessagesFeaturedStickersNotModifiedCtor,
    MessagesGetFeaturedStickersRequest, MessagesGetFeaturedStickersResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::repository::TenantAppMappingRepository;

const FEATURED_STICKERS_EMPTY_ENV: &str = "IM_FEATURED_STICKERS_EMPTY";
const EMPTY_CATALOG_VERSION: &str = "messages.featured-stickers.empty.v1";

/// Registers the explicitly configured empty featured-stickers catalog before legacy handlers.
pub fn register_featured_stickers_handlers(
    registry: &mut MethodRegistry,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetfeaturedstickers as i32,
            name: "messages.getFeaturedStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetFeaturedStickersHandler::from_environment(
            tenant_app_mappings,
        )),
    );
}

struct MessagesGetFeaturedStickersHandler {
    hash: Result<i64, ProtocolError>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetFeaturedStickersHandler {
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

impl RpcHandler for MessagesGetFeaturedStickersHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_tenant_app_scope(context, &*self.tenant_app_mappings)?;
        let request = MessagesGetFeaturedStickersRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let hash = self.hash.clone()?;
        let kind = if request.hash == hash {
            messages_featured_stickers::Kind::MessagesFeaturedStickersNotModified(
                MessagesFeaturedStickersNotModifiedCtor { count: 0 },
            )
        } else {
            messages_featured_stickers::Kind::MessagesFeaturedStickers(
                MessagesFeaturedStickersCtor {
                    premium: None,
                    hash,
                    count: 0,
                    sets: Vec::new(),
                    unread: Vec::new(),
                },
            )
        };
        Ok(MessagesGetFeaturedStickersResponse {
            result: Some(MessagesFeaturedStickers { kind: Some(kind) }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetfeaturedstickers as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn empty_catalog_hash_from_env() -> Result<i64, ProtocolError> {
    match std::env::var(FEATURED_STICKERS_EMPTY_ENV).as_deref() {
        Ok("true") => Ok(empty_catalog_hash()),
        Ok(_) => Err(ProtocolError::RpcError {
            code: 503,
            message: format!("{FEATURED_STICKERS_EMPTY_ENV}_INVALID"),
        }),
        Err(_) => Err(ProtocolError::RpcError {
            code: 503,
            message: format!("{FEATURED_STICKERS_EMPTY_ENV}_REQUIRED"),
        }),
    }
}

fn empty_catalog_hash() -> i64 {
    let digest = Sha256::digest(EMPTY_CATALOG_VERSION.as_bytes());
    let value = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]) & 0x7fff_ffff_ffff_ffff;
    i64::try_from(value.max(1)).expect("masked SHA-256 prefix fits in i64")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messaging::tenant_app_scope::test_support::{
        authenticated_tenant_context, mappings,
    };

    fn context() -> RpcContext {
        authenticated_tenant_context(ApiMethodId::ApiMessagesGetfeaturedstickers as i32, Some(9))
    }

    #[test]
    fn unconfigured_catalog_fails_closed() {
        let error = MessagesGetFeaturedStickersHandler::from_environment(mappings(true))
            .handle(
                &context(),
                &MessagesGetFeaturedStickersRequest { hash: 0 }.encode_to_vec(),
            )
            .expect_err("missing catalog configuration must fail closed");
        assert!(matches!(error, ProtocolError::RpcError { code: 503, .. }));
    }

    #[test]
    fn configured_empty_catalog_returns_server_derived_hash() {
        let response = MessagesGetFeaturedStickersHandler::configured_empty(mappings(true))
            .handle(
                &context(),
                &MessagesGetFeaturedStickersRequest { hash: 123 }.encode_to_vec(),
            )
            .expect("configured catalog succeeds");
        let decoded =
            MessagesGetFeaturedStickersResponse::decode(response.as_slice()).expect("decode");
        let Some(messages_featured_stickers::Kind::MessagesFeaturedStickers(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected full configured empty catalog");
        };
        assert_eq!(value.hash, empty_catalog_hash());
        assert_ne!(value.hash, 123);
        assert_eq!(value.count, 0);
    }

    #[test]
    fn configured_empty_catalog_not_modified_includes_server_count() {
        let response = MessagesGetFeaturedStickersHandler::configured_empty(mappings(true))
            .handle(
                &context(),
                &MessagesGetFeaturedStickersRequest {
                    hash: empty_catalog_hash(),
                }
                .encode_to_vec(),
            )
            .expect("configured catalog succeeds");
        let decoded =
            MessagesGetFeaturedStickersResponse::decode(response.as_slice()).expect("decode");
        let Some(messages_featured_stickers::Kind::MessagesFeaturedStickersNotModified(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected not-modified configured empty catalog");
        };
        assert_eq!(value.count, 0);
    }

    #[test]
    fn featured_stickers_rejects_missing_or_unmapped_tenant_app_before_decoding() {
        let missing = MessagesGetFeaturedStickersHandler::configured_empty(mappings(true))
            .handle(
                &authenticated_tenant_context(
                    ApiMethodId::ApiMessagesGetfeaturedstickers as i32,
                    None,
                ),
                &[],
            )
            .expect_err("missing app must precede decoding");
        assert!(matches!(
            missing,
            ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
        ));

        let unmapped = MessagesGetFeaturedStickersHandler::configured_empty(mappings(false))
            .handle(&context(), &[])
            .expect_err("unmapped tenant app must precede decoding");
        assert!(matches!(
            unmapped,
            ProtocolError::AuthenticationFailed(message) if message == "TENANT_APP_SCOPE_MISMATCH"
        ));
    }
}
