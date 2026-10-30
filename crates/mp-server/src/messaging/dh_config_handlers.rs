//! Typed handler for the RFC 3526 Diffie-Hellman configuration query.

use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use rand::{rngs::OsRng, RngCore};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    messages_dh_config, ApiMethodId, MessagesDhConfig, MessagesDhConfigCtor,
    MessagesDhConfigNotModifiedCtor, MessagesGetDhConfigRequest, MessagesGetDhConfigResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture};

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::repository::TenantAppMappingRepository;

const DH_CONFIG_VERSION: i32 = 1;
const DH_CONFIG_GENERATOR: i32 = 2;
const DH_CONFIG_RANDOM_LENGTH_MAX: i32 = 256;
const RFC3526_GROUP14_PRIME: [u8; 256] = [
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc9, 0x0f, 0xda, 0xa2, 0x21, 0x68, 0xc2, 0x34,
    0xc4, 0xc6, 0x62, 0x8b, 0x80, 0xdc, 0x1c, 0xd1, 0x29, 0x02, 0x4e, 0x08, 0x8a, 0x67, 0xcc, 0x74,
    0x02, 0x0b, 0xbe, 0xa6, 0x3b, 0x13, 0x9b, 0x22, 0x51, 0x4a, 0x08, 0x79, 0x8e, 0x34, 0x04, 0xdd,
    0xef, 0x95, 0x19, 0xb3, 0xcd, 0x3a, 0x43, 0x1b, 0x30, 0x2b, 0x0a, 0x6d, 0xf2, 0x5f, 0x14, 0x37,
    0x4f, 0xe1, 0x35, 0x6d, 0x6d, 0x51, 0xc2, 0x45, 0xe4, 0x85, 0xb5, 0x76, 0x62, 0x5e, 0x7e, 0xc6,
    0xf4, 0x4c, 0x42, 0xe9, 0xa6, 0x37, 0xed, 0x6b, 0x0b, 0xff, 0x5c, 0xb6, 0xf4, 0x06, 0xb7, 0xed,
    0xee, 0x38, 0x6b, 0xfb, 0x5a, 0x89, 0x9f, 0xa5, 0xae, 0x9f, 0x24, 0x11, 0x7c, 0x4b, 0x1f, 0xe6,
    0x49, 0x28, 0x66, 0x51, 0xec, 0xe4, 0x5b, 0x3d, 0xc2, 0x00, 0x7c, 0xb8, 0xa1, 0x63, 0xbf, 0x05,
    0x98, 0xda, 0x48, 0x36, 0x1c, 0x55, 0xd3, 0x9a, 0x69, 0x16, 0x3f, 0xa8, 0xfd, 0x24, 0xcf, 0x5f,
    0x83, 0x65, 0x5d, 0x23, 0xdc, 0xa3, 0xad, 0x96, 0x1c, 0x62, 0xf3, 0x56, 0x20, 0x85, 0x52, 0xbb,
    0x9e, 0xd5, 0x29, 0x07, 0x70, 0x96, 0x96, 0x6d, 0x67, 0x0c, 0x35, 0x4e, 0x4a, 0xbc, 0x98, 0x04,
    0xf1, 0x74, 0x6c, 0x08, 0xca, 0x18, 0x21, 0x7c, 0x32, 0x90, 0x5e, 0x46, 0x2e, 0x36, 0xce, 0x3b,
    0xe3, 0x9e, 0x77, 0x2c, 0x18, 0x0e, 0x86, 0x03, 0x9b, 0x27, 0x83, 0xa2, 0xec, 0x07, 0xa2, 0x8f,
    0xb5, 0xc5, 0x5d, 0xf0, 0x6f, 0x4c, 0x52, 0xc9, 0xde, 0x2b, 0xcb, 0xf6, 0x95, 0x58, 0x17, 0x18,
    0x39, 0x95, 0x49, 0x7c, 0xea, 0x95, 0x6a, 0xe5, 0x15, 0xd2, 0x26, 0x18, 0x98, 0xfa, 0x05, 0x10,
    0x15, 0x72, 0x8e, 0x5a, 0x8a, 0xac, 0xaa, 0x68, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
];

/// Registers the typed `messages.getDhConfig` handler.
pub fn register_dh_config_handlers(
    registry: &mut MethodRegistry,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) {
    registry.register_catalogued(
        "dh_config_handlers",
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesGetdhconfig as i32,
            name: "messages.getDhConfig".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesGetDhConfigHandler {
            tenant_app_mappings,
        }),
    );
}

struct MessagesGetDhConfigHandler {
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl RpcHandler for MessagesGetDhConfigHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let started = Instant::now();
        let app_id =
            require_tenant_app_scope(context, &*self.tenant_app_mappings).map_err(|error| {
                match error {
                    ProtocolError::AuthenticationFailed(message)
                        if message == "TENANT_APP_SCOPE_MISMATCH" =>
                    {
                        ProtocolError::RpcError { code: 403, message }
                    }
                    other => other,
                }
            })?;
        let request = MessagesGetDhConfigRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.version < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "VERSION_INVALID".to_string(),
            });
        }
        if !(1..=DH_CONFIG_RANDOM_LENGTH_MAX).contains(&request.random_length) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "RANDOM_LENGTH_INVALID".to_string(),
            });
        }
        let random_length = usize::try_from(request.random_length).expect("validated length");
        let mut random = vec![0; random_length];
        OsRng.fill_bytes(&mut random);
        let kind = if request.version == DH_CONFIG_VERSION {
            messages_dh_config::Kind::MessagesDhConfigNotModified(MessagesDhConfigNotModifiedCtor {
                random,
            })
        } else {
            messages_dh_config::Kind::MessagesDhConfig(MessagesDhConfigCtor {
                g: DH_CONFIG_GENERATOR,
                p: RFC3526_GROUP14_PRIME.to_vec(),
                version: DH_CONFIG_VERSION,
                random,
            })
        };
        let response = MessagesGetDhConfigResponse {
            result: Some(MessagesDhConfig { kind: Some(kind) }),
        }
        .encode_to_vec();
        tracing::debug!(
            method = "messages.getDhConfig",
            app_id,
            requested_version = request.version,
            random_length = request.random_length,
            response_version = DH_CONFIG_VERSION,
            response_bytes = response.len(),
            duration_ms = started.elapsed().as_millis() as u64,
            "DH configuration query completed"
        );
        Ok(response)
    }

    fn supports_async_dispatch(&self) -> bool {
        true
    }

    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProtocolError::RpcError {
                    code: 408,
                    message: "RPC_CANCELLED".to_string(),
                });
            }
            self.handle(context, params)
        })
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesGetdhconfig as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    use crate::messaging::tenant_app_scope::test_support::{
        authenticated_tenant_context, mappings,
    };
    use im_protocol::protocol::{messages_dh_config, MessagesGetDhConfigResponse};

    #[test]
    fn should_return_full_group_fourteen_when_version_differs_and_scope_is_mapped() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 0,
            random_length: 32,
        };

        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("mapped scope should return a DH config");
        let decoded = MessagesGetDhConfigResponse::decode(response.as_slice()).expect("response");
        let Some(messages_dh_config::Kind::MessagesDhConfig(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected full DH config");
        };
        assert_eq!(value.g, 2);
        assert_eq!(value.p.len(), 256);
        assert_eq!(value.version, 1);
        assert_eq!(value.random.len(), 32);
    }

    #[test]
    fn should_return_not_modified_when_request_version_matches() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: DH_CONFIG_VERSION,
            random_length: 17,
        };

        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("mapped scope should return a DH config");
        let decoded = MessagesGetDhConfigResponse::decode(response.as_slice()).expect("response");
        let Some(messages_dh_config::Kind::MessagesDhConfigNotModified(value)) =
            decoded.result.expect("result").kind
        else {
            panic!("expected not-modified DH config");
        };
        assert_eq!(value.random.len(), 17);
    }

    #[test]
    fn should_reject_negative_version_before_generating_response() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: -1,
            random_length: 8,
        };

        let error = handler
            .handle(&context, &request.encode_to_vec())
            .expect_err("negative versions must be rejected");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 400, message } if message == "VERSION_INVALID"
        ));
    }

    #[test]
    fn should_reject_zero_random_length_before_generating_response() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 0,
            random_length: 0,
        };

        let error = handler
            .handle(&context, &request.encode_to_vec())
            .expect_err("zero random length must be rejected");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 400, message } if message == "RANDOM_LENGTH_INVALID"
        ));
    }

    #[test]
    fn should_reject_random_length_above_protocol_bound() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 0,
            random_length: DH_CONFIG_RANDOM_LENGTH_MAX + 1,
        };

        let error = handler
            .handle(&context, &request.encode_to_vec())
            .expect_err("oversized random length must be rejected");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 400, message } if message == "RANDOM_LENGTH_INVALID"
        ));
    }

    #[test]
    fn should_reject_unmapped_scope_before_decoding_payload() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(false),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));

        let error = handler
            .handle(&context, &[0xff, 0xff, 0xff])
            .expect_err("unmapped scope must fail before payload decoding");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 403, message }
                if message == "TENANT_APP_SCOPE_MISMATCH"
        ));
    }

    #[tokio::test]
    async fn should_support_async_dispatch_for_nested_read_only_queries() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 0,
            random_length: 8,
        };

        assert!(handler.supports_async_dispatch());
        let response = handler
            .handle_async(
                &context,
                &request.encode_to_vec(),
                im_protocol::server::rpc::RpcCancellationToken::default(),
            )
            .await
            .expect("async read-only handler response");
        assert!(!response.is_empty());
    }

    #[tokio::test]
    async fn should_reject_cancelled_async_dispatch_before_sync_handler() {
        let handler = MessagesGetDhConfigHandler {
            tenant_app_mappings: mappings(true),
        };
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let cancellation = im_protocol::server::rpc::RpcCancellationToken::default();
        cancellation.cancel();

        let error = handler
            .handle_async(&context, b"malformed", cancellation)
            .await
            .expect_err("cancelled async dispatch must stop before decoding");
        assert!(matches!(
            error,
            ProtocolError::RpcError { code: 408, message } if message == "RPC_CANCELLED"
        ));
    }
}
