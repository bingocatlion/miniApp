//! Configuration-backed `messages.getRecentStickers` RPC handler.

use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use sha2::{Digest, Sha256};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    messages_recent_stickers, ApiMethodId, MessagesGetRecentStickersRequest,
    MessagesGetRecentStickersResponse, MessagesRecentStickers, MessagesRecentStickersCtor,
    MessagesRecentStickersNotModifiedCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::repository::TenantAppMappingRepository;

const RECENT_STICKERS_EMPTY_ENV: &str = "IM_RECENT_STICKERS_EMPTY";
const EMPTY_CATALOG_VERSION: &str = "messages.recent-stickers.empty.v1";

/// Registers the explicitly configured empty recent-stickers catalog before legacy handlers.
pub fn register_recent_stickers_handlers(
    registry: &mut MethodRegistry,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetrecentstickers as i32,
            name: "messages.getRecentStickers".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetRecentStickersHandler::from_environment(
            tenant_app_mappings,
        )),
    );
}

struct MessagesGetRecentStickersHandler {
    configured: Result<(), ProtocolError>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesGetRecentStickersHandler {
    fn from_environment(tenant_app_mappings: Arc<dyn TenantAppMappingRepository>) -> Self {
        Self {
            configured: empty_catalog_from_env(),
            tenant_app_mappings,
        }
    }

    #[cfg(test)]
    fn configured_empty(tenant_app_mappings: Arc<dyn TenantAppMappingRepository>) -> Self {
        Self {
            configured: Ok(()),
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesGetRecentStickersHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_tenant_app_scope(context, &*self.tenant_app_mappings)?;
        let request = MessagesGetRecentStickersRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        self.configured.clone()?;
        let hash = empty_catalog_hash(request.attached.unwrap_or(false));
        let kind = if request.hash == hash {
            messages_recent_stickers::Kind::MessagesRecentStickersNotModified(
                MessagesRecentStickersNotModifiedCtor {},
            )
        } else {
            messages_recent_stickers::Kind::MessagesRecentStickers(MessagesRecentStickersCtor {
                hash,
                packs: Vec::new(),
                stickers: Vec::new(),
                dates: Vec::new(),
            })
        };
        Ok(MessagesGetRecentStickersResponse {
            result: Some(MessagesRecentStickers { kind: Some(kind) }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetrecentstickers as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn empty_catalog_from_env() -> Result<(), ProtocolError> {
    match std::env::var(RECENT_STICKERS_EMPTY_ENV).as_deref() {
        Ok("true") => Ok(()),
        Ok(_) => Err(ProtocolError::RpcError {
            code: 503,
            message: format!("{RECENT_STICKERS_EMPTY_ENV}_INVALID"),
        }),
        Err(_) => Err(ProtocolError::RpcError {
            code: 503,
            message: format!("{RECENT_STICKERS_EMPTY_ENV}_REQUIRED"),
        }),
    }
}

fn empty_catalog_hash(attached: bool) -> i64 {
    let version = format!("{EMPTY_CATALOG_VERSION}:attached={attached}");
    let digest = Sha256::digest(version.as_bytes());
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
        authenticated_tenant_context(ApiMethodId::ApiMessagesGetrecentstickers as i32, Some(9))
    }

    #[test]
    fn unconfigured_catalog_fails_closed() {
        let error = MessagesGetRecentStickersHandler::from_environment(mappings(true))
            .handle(
                &context(),
                &MessagesGetRecentStickersRequest {
                    attached: None,
                    hash: 0,
                }
                .encode_to_vec(),
            )
            .expect_err("missing catalog configuration must fail closed");
        assert!(matches!(error, ProtocolError::RpcError { code: 503, .. }));
    }

    #[test]
    fn configured_empty_catalog_uses_server_hash_and_attached_scope() {
        let handler = MessagesGetRecentStickersHandler::configured_empty(mappings(true));
        let response = handler
            .handle(
                &context(),
                &MessagesGetRecentStickersRequest {
                    attached: Some(true),
                    hash: 123,
                }
                .encode_to_vec(),
            )
            .expect("configured catalog succeeds");
        let decoded =
            MessagesGetRecentStickersResponse::decode(response.as_slice()).expect("decode");
        let Some(messages_recent_stickers::Kind::MessagesRecentStickers(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected full configured empty catalog");
        };
        assert_eq!(value.hash, empty_catalog_hash(true));
        assert_ne!(value.hash, 123);
        assert!(value.stickers.is_empty());
    }

    #[test]
    fn matching_hash_returns_not_modified() {
        let response = MessagesGetRecentStickersHandler::configured_empty(mappings(true))
            .handle(
                &context(),
                &MessagesGetRecentStickersRequest {
                    attached: Some(false),
                    hash: empty_catalog_hash(false),
                }
                .encode_to_vec(),
            )
            .expect("matching hash succeeds");
        let decoded =
            MessagesGetRecentStickersResponse::decode(response.as_slice()).expect("decode");
        assert!(matches!(
            decoded.result.expect("result").kind,
            Some(messages_recent_stickers::Kind::MessagesRecentStickersNotModified(_))
        ));
    }

    #[test]
    fn recent_stickers_rejects_missing_or_unmapped_tenant_app_before_decoding() {
        let missing = MessagesGetRecentStickersHandler::configured_empty(mappings(true))
            .handle(
                &authenticated_tenant_context(
                    ApiMethodId::ApiMessagesGetrecentstickers as i32,
                    None,
                ),
                &[],
            )
            .expect_err("missing app must precede decoding");
        assert!(matches!(
            missing,
            ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
        ));

        let unmapped = MessagesGetRecentStickersHandler::configured_empty(mappings(false))
            .handle(&context(), &[])
            .expect_err("unmapped tenant app must precede decoding");
        assert!(matches!(
            unmapped,
            ProtocolError::AuthenticationFailed(message) if message == "TENANT_APP_SCOPE_MISMATCH"
        ));
    }
}
