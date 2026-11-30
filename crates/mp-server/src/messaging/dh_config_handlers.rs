//! Platform registration and tenant mapping adapter for the IM DH configuration query.

use std::sync::Arc;

use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use mp_im::protocol::dh_config::MessagesGetDhConfigHandler;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::repository::TenantAppMappingRepository;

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
        Box::new(handler(tenant_app_mappings)),
    );
}

/// Bind the IM handler to the platform mapping repository used by the compatibility gateway.
fn handler(tenant_app_mappings: Arc<dyn TenantAppMappingRepository>) -> impl RpcHandler {
    MessagesGetDhConfigHandler::new(move |context: &RpcContext| {
        require_tenant_app_scope(context, &*tenant_app_mappings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    use crate::messaging::tenant_app_scope::test_support::{
        authenticated_tenant_context, mappings,
    };
    use im_protocol::error::ProtocolError;
    use im_protocol::protocol::{
        messages_dh_config, MessagesGetDhConfigRequest, MessagesGetDhConfigResponse,
    };
    use im_protocol::server::rpc::RpcHandler;

    #[test]
    fn should_return_full_group_fourteen_when_version_differs_and_scope_is_mapped() {
        let handler = handler(mappings(true));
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
        let handler = handler(mappings(true));
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 1,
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
        let handler = handler(mappings(true));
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
        let handler = handler(mappings(true));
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
        let handler = handler(mappings(true));
        let context =
            authenticated_tenant_context(ApiMethodId::ApiMessagesGetdhconfig as i32, Some(9));
        let request = MessagesGetDhConfigRequest {
            version: 0,
            random_length: 257,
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
        let handler = handler(mappings(false));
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
        let handler = handler(mappings(true));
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
        let handler = handler(mappings(true));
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
