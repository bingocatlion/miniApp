//! Verifies both shared fallback catalogs without a platform host.

use super::{register_messages, register_misc};
use crate::routing::rpc_descriptor::{AuthPolicy, ImplementationStatus, MethodDescriptor};
use im_protocol::protocol::ApiMethodId;
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use std::time::Duration;

struct EnvelopeSend;

impl RpcHandler for EnvelopeSend {
    /// Supplies a distinct response for the injected envelope handler.
    fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
        Ok(vec![7])
    }

    /// Matches the protocol method being replaced.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSend as i32
    }

    /// Identifies the injected handler independently of the fallback deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(9)
    }
}

/// Checks descriptor projection, envelope injection, and exclusion of owned misc routes.
#[test]
fn should_use_host_metadata_and_keep_fallback_selection_independent() {
    use ApiMethodId::*;
    let describe = |method_id| {
        let (wire_name, auth_policy, mutating, status) = match ApiMethodId::try_from(method_id) {
            Ok(ApiMessagesSend) => (
                "messages.send",
                AuthPolicy::Authenticated,
                true,
                ImplementationStatus::Partial,
            ),
            Ok(ApiHelpGetconfig) => (
                "help.getConfig",
                AuthPolicy::PublicBootstrap,
                false,
                ImplementationStatus::Unsupported,
            ),
            Ok(ApiHelpGetappconfig) => (
                "help.getAppConfig",
                AuthPolicy::Authenticated,
                false,
                ImplementationStatus::Implemented,
            ),
            _ => (
                "host.method",
                AuthPolicy::Authenticated,
                false,
                ImplementationStatus::Unsupported,
            ),
        };
        Some(MethodDescriptor {
            method_id,
            wire_name,
            owner: "host",
            auth_policy,
            mutating,
            status,
        })
    };
    let mut messages = Vec::new();
    register_messages(
        describe,
        |meta, handler| messages.push((meta, handler)),
        [Some(Box::new(EnvelopeSend)), None, None],
    );
    assert_eq!(messages.len(), 146);
    assert_eq!(messages[0].0.method_id, ApiMessagesAccepturlauth as i32);
    let (meta, send) = &messages[143];
    assert_eq!(meta.method_id, send.method_id());
    assert_eq!(meta.name, "messages.send");
    assert!(meta.requires_auth && meta.mutating);
    assert_eq!(send.timeout(), Duration::from_secs(9));
    let context = RpcContext::builder()
        .connection_id("shared-fallback".into())
        .session_id(1)
        .device_id(1)
        .request_id(1)
        .method_id(meta.method_id)
        .build();
    assert_eq!(send.handle(&context, &[]).unwrap(), vec![7]);
    let (_, ack) = &messages[145];
    assert_eq!(ack.timeout(), Duration::from_secs(5));
    assert!(
        matches!(ack.handle(&context, &[255]), Err(ProtocolError::RpcError { code: 501, message }) if message == "messages.ackInbox not implemented")
    );

    let mut misc = Vec::new();
    register_misc(
        describe,
        |meta, handler| misc.push((meta, handler)),
        &[
            ApiAccountRegisterdevice as i32,
            ApiAccountUnregisterdevice as i32,
        ],
    );
    assert_eq!(misc.len(), 53);
    for removed in [
        ApiAccountRegisterdevice,
        ApiAccountUnregisterdevice,
        ApiHelpGetappconfig,
    ] {
        assert!(!misc
            .iter()
            .any(|(meta, _)| meta.method_id == removed as i32));
    }
    let (meta, get_config) = misc
        .iter()
        .find(|(meta, _)| meta.method_id == ApiHelpGetconfig as i32)
        .unwrap();
    assert_eq!(meta.name, "help.getConfig");
    assert!(!meta.requires_auth && !meta.mutating);
    assert_eq!(meta.revoke_time_limit, None);
    assert!(
        matches!(get_config.handle(&context, &[255]), Err(ProtocolError::RpcError { code: 501, message }) if message == "ApiHelpGetconfig not implemented")
    );
}
