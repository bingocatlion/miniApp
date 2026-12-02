//! Compatibility registration and authorization for channel difference.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use im_protocol::{
    protocol::{ApiMethodId, UpdatesChannelDifference},
    server::RpcHandler,
    ProtocolError, ProtocolResult, RpcContext,
};

use crate::routing::read_history::channel::ChannelReadScope;

type Authorize = dyn Fn(ChannelReadScope) -> ProtocolResult<()> + Send + Sync;
type ReadDifference =
    dyn Fn(i64, i64, i64, i32) -> ProtocolResult<UpdatesChannelDifference> + Send + Sync;
type Observe = dyn Fn(Instant) + Send + Sync;

/// Wire2 handler for channel difference with the host's authorization and storage callbacks.
pub struct ChannelDifferenceHandler {
    default_app_id: fn() -> i64,
    authorize: Box<Authorize>,
    read: Box<ReadDifference>,
    observe: Box<Observe>,
}

impl ChannelDifferenceHandler {
    /// Denies channel requests until the host supplies a membership authority.
    pub fn new(
        default_app_id: fn() -> i64,
        read: impl Fn(i64, i64, i64, i32) -> ProtocolResult<UpdatesChannelDifference>
            + Send
            + Sync
            + 'static,
        observe: impl Fn(Instant) + Send + Sync + 'static,
    ) -> Self {
        Self {
            default_app_id,
            authorize: Box::new(|_| Err(channel_access_denied())),
            read: Box::new(read),
            observe: Box::new(observe),
        }
    }

    /// Installs the authorization check to run before reading channel positions.
    pub fn with_authorization(
        mut self,
        authorize: impl Fn(ChannelReadScope) -> ProtocolResult<()> + Send + Sync + 'static,
    ) -> Self {
        self.authorize = Box::new(authorize);
        self
    }
}

impl RpcHandler for ChannelDifferenceHandler {
    /// Handles the channel difference request using the configured authority.
    #[cfg_attr(
        feature = "otel",
        tracing::instrument(skip_all, fields(
            method = "updates.getChannelDifference",
            request.slow = tracing::field::Empty,
            request.class = tracing::field::Empty,
            request.duration_ms = tracing::field::Empty
        ))
    )]
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let started_at = Instant::now();
        super::rpc::get_channel_difference(
            context,
            params,
            self.default_app_id,
            &self.authorize,
            &self.read,
            || (self.observe)(started_at),
        )
    }

    /// Returns the original wire identifier.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUpdatesGetchanneldifference as i32
    }

    /// Preserves the compatibility route deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Uses the same response for absent and inaccessible channels.
pub fn channel_access_denied() -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: "CHANNEL_ACCESS_DENIED".into(),
    }
}

/// Allows the creator or an active member of a channel visible in the authorized application.
pub async fn is_channel_reader<E, Membership>(
    scope: ChannelReadScope,
    active_creator: impl Future<Output = Result<Option<i64>, E>>,
    is_member: impl FnOnce(ChannelReadScope) -> Membership,
) -> Result<bool, E>
where
    Membership: Future<Output = Result<bool, E>>,
{
    let Some(creator) = active_creator.await? else {
        return Ok(false);
    };
    if creator == scope.user_id {
        return Ok(true);
    }
    is_member(scope).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::computation::build_channel_difference_empty;
    use im_protocol::protocol::{
        input_channel, updates_channel_difference, InputChannel, InputChannelCtor,
        UpdatesGetChannelDifferenceRequest, UpdatesGetChannelDifferenceResponse,
    };
    use prost::Message;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    /// Registers a fail-closed handler and reads only after application-scoped authorization.
    #[test]
    fn should_dispatch_channel_difference_only_after_shared_authorization() {
        let scope = ChannelReadScope {
            app_id: 9,
            user_id: 23,
            device_id: 7,
            channel_id: 55,
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let handler = ChannelDifferenceHandler::new(
            || 1,
            {
                let calls = calls.clone();
                move |app_id, channel_id, pts, limit| {
                    assert_eq!((app_id, channel_id, pts, limit), (9, 55, 11, 10));
                    assert_eq!(calls.fetch_add(1, Ordering::SeqCst), 1);
                    Ok(build_channel_difference_empty(18))
                }
            },
            |_| {},
        );
        assert_eq!(
            handler.method_id(),
            ApiMethodId::ApiUpdatesGetchanneldifference as i32
        );
        assert_eq!(handler.timeout(), Duration::from_secs(5));
        let context = RpcContext::builder()
            .connection_id("channel-rpc-contract".into())
            .session_id(1)
            .device_id(scope.device_id)
            .user_id(Some(scope.user_id))
            .app_id(Some(scope.app_id))
            .request_id(2)
            .method_id(handler.method_id())
            .build();
        let request = UpdatesGetChannelDifferenceRequest {
            channel: Some(InputChannel {
                kind: Some(input_channel::Kind::InputChannel(InputChannelCtor {
                    channel_id: scope.channel_id,
                    access_hash: 0,
                    app_id: Some(scope.app_id),
                })),
            }),
            pts: 11,
            limit: 10,
            ..Default::default()
        }
        .encode_to_vec();
        assert!(
            matches!(handler.handle(&context, &request), Err(ProtocolError::RpcError { code: 403, message }) if message=="CHANNEL_ACCESS_DENIED")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let handler = handler.with_authorization({
            let calls = calls.clone();
            move |resolved| {
                assert_eq!(resolved, scope);
                assert_eq!(calls.fetch_add(1, Ordering::SeqCst), 0);
                Ok(())
            }
        });
        let payload = handler.handle(&context, &request).unwrap();
        let reply = UpdatesGetChannelDifferenceResponse::decode(payload.as_slice()).unwrap();
        assert!(
            matches!(reply.result.unwrap().kind, Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(empty)) if empty.pts==18)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
