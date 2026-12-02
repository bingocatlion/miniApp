//! Native registration and envelope injection for message fallbacks.

use im_protocol::server::rpc::RpcHandler;

use super::gateway::{method_descriptor::find_method_descriptor, method_registry::MethodRegistry};

/// Registers the messages family with the PostgreSQL envelope inbox runtime.
#[cfg(feature = "diesel-backend")]
pub fn register_messages_with_envelope_inbox(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
) {
    let [get_inbox, ack_inbox] = mp_im::envelope::rpc::inbox_handlers(pool);
    register_messages_handlers(registry, None, Some(get_inbox), Some(ack_inbox));
}

/// Registers the complete negotiated message runtime over the production IM pool.
#[cfg(feature = "diesel-backend")]
pub fn register_messages_with_envelope_runtime(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
    updates: std::sync::Arc<crate::updates::manager::UpdatesManager>,
) {
    let [send, get_inbox, ack_inbox] = mp_im::envelope::rpc::message_handlers(
        pool,
        |_| Ok(()),
        move |update| updates.publish_pts_push(update),
    );
    register_messages_handlers(registry, Some(send), Some(get_inbox), Some(ack_inbox));
}

/// Registers explicit unavailable responses for message methods that lack business handlers.
pub fn register_messages_unsupported_handlers(registry: &mut MethodRegistry) {
    register_messages_handlers(registry, None, None, None);
}

/// Keeps the platform registration owner for shared message fallback entries.
fn register_messages_handlers(
    registry: &mut MethodRegistry,
    send: Option<Box<dyn RpcHandler>>,
    get_inbox: Option<Box<dyn RpcHandler>>,
    ack_inbox: Option<Box<dyn RpcHandler>>,
) {
    mp_im::protocol::fallback::register_messages(
        |id| find_method_descriptor(id).copied(),
        |meta, handler| registry.register(meta, handler),
        [send, get_inbox, ack_inbox],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::ApiMethodId;
    use im_protocol::{ProtocolError, RpcContext};

    fn build_test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("messages-stub-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    #[test]
    fn register_messages_stubs_succeeds() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesAcceptencryption as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesRequestencryption as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesDeletehistory as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesGetunreadreactions as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesViewsponsoredmessage as i32)
            .is_some());
    }

    #[test]
    fn register_messages_stubs_return_explicit_not_implemented() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        let mut method_ids = registry.method_ids();
        method_ids.sort_unstable();
        for method_id in method_ids {
            let context = build_test_context(method_id);
            let result = registry.handle_request(&context, method_id, &[]);
            assert!(
                matches!(result, Err(ProtocolError::RpcError { code: 501, .. })),
                "messages method {} must fail explicitly until a real handler is registered",
                method_id
            );
        }
    }

    #[test]
    fn messages_stub_metadata_marks_writes_as_mutating() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let audit_logger = std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        assert!(
            registry
                .get_meta(ApiMethodId::ApiMessagesSavedraft as i32)
                .expect("save draft metadata")
                .mutating
        );
    }
}
