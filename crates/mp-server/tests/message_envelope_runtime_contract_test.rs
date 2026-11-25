use std::sync::Arc;

use im_protocol::error::ProtocolError;
use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use mp_server::messaging::gateway::{
    method_descriptor::{find_method_descriptor, ImplementationStatus},
    rate_limiter::RateLimitConfig,
    GatewayAuditLogger, MethodRegistry, RateLimiter,
};
use mp_server::messaging::messages_stub_handlers::register_messages_unsupported_handlers;

/// Checks the authenticated RPC admission and unavailable response before v2 is enabled.
#[test]
fn disabled_envelope_methods_require_auth_and_answer_not_implemented() {
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_messages_unsupported_handlers(&mut registry);

    for (method, name, mutating) in [
        (ApiMethodId::ApiMessagesSend, "messages.send", true),
        (ApiMethodId::ApiMessagesGetInbox, "messages.getInbox", false),
        (ApiMethodId::ApiMessagesAckInbox, "messages.ackInbox", true),
    ] {
        let id = method as i32;
        let descriptor = find_method_descriptor(id)
            .unwrap_or_else(|| panic!("gateway catalog is missing {name}"));
        assert_eq!(descriptor.wire_name, name);
        assert_eq!(descriptor.status, ImplementationStatus::Unsupported);
        assert!(descriptor.requires_auth());
        assert_eq!(descriptor.mutating, mutating);
        let meta = registry
            .get_meta(id)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(meta.name, name);
        assert!(meta.requires_auth);
        assert_eq!(meta.mutating, mutating);
        let context = |user_id| {
            RpcContext::builder()
                .connection_id("envelope-runtime-contract".into())
                .session_id(1)
                .app_id(Some(1))
                .user_id(user_id)
                .device_id(2)
                .request_id(1)
                .method_id(id)
                .build()
        };
        let params = [0xff, 0xff, 0xff];
        assert!(matches!(
            registry.handle_request(&context(None), id, &params),
            Err(ProtocolError::AuthenticationFailed(_))
        ));
        for body in [&[][..], params.as_slice()] {
            assert!(matches!(
                registry.handle_request(&context(Some(3)), id, body),
                Err(ProtocolError::RpcError { code: 501, message })
                    if message == format!("{name} not implemented")
            ));
        }
    }
}
