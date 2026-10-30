//! Feed RPC handlers
//!
//! 将 `API_FEED_*` 协议方法映射到 Feed 互动仓储能力。

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, FeedBindMessageRequest, FeedBindMessageResponse, FeedGetInteractionRequest,
    FeedGetInteractionResponse, FeedGetMessageRefRequest, FeedGetMessageRefResponse,
    FeedInteractionState, FeedMessageRef, FeedSetFavoriteRequest, FeedSetFavoriteResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::repository::chat_channel_entities::ChannelType;
use crate::repository::chat_channel_traits::{ChannelRepository, FeedInteractionRepository};
use crate::repository::RepositoryError;

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn build_runtime() -> ProtocolResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))
}

fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = build_runtime()?;
        runtime.block_on(future).map_err(map_repository_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "repo runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "authentication required".to_string(),
    })
}

fn normalize_feed_id(feed_id: &str) -> ProtocolResult<String> {
    let normalized = feed_id.trim();
    if normalized.is_empty() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "feed_id must not be empty".to_string(),
        });
    }
    Ok(normalized.to_string())
}

fn ensure_broadcast_channel(
    channel_repo: Arc<dyn ChannelRepository>,
    channel_id: i64,
) -> ProtocolResult<()> {
    if channel_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "channel_id must be positive".to_string(),
        });
    }

    let channel = block_on_repo(channel_repo.find_by_id(channel_id))?.ok_or_else(|| {
        ProtocolError::RpcError {
            code: 404,
            message: format!("channel {} not found", channel_id),
        }
    })?;
    if channel.channel_type != ChannelType::Broadcast {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "feed only supports broadcast channel mode".to_string(),
        });
    }
    Ok(())
}

fn to_feed_message_ref(entity: crate::repository::FeedMessageRefEntity) -> FeedMessageRef {
    FeedMessageRef {
        channel_id: entity.channel_id,
        message_id: entity.message_id,
        feed_id: entity.feed_id,
        source_channel_id: entity.source_channel_id,
        source_message_id: entity.source_message_id,
    }
}

fn to_feed_interaction_state(
    entity: crate::repository::FeedPostInteractionEntity,
) -> FeedInteractionState {
    FeedInteractionState {
        feed_id: entity.feed_id,
        favorited: entity.favorited,
        favorite_count: entity.favorite_count,
        share_count: entity.share_count,
    }
}

pub struct FeedBindMessageHandler {
    feed_repo: Arc<dyn FeedInteractionRepository>,
    channel_repo: Arc<dyn ChannelRepository>,
}

impl FeedBindMessageHandler {
    fn new(
        feed_repo: Arc<dyn FeedInteractionRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
    ) -> Self {
        Self {
            feed_repo,
            channel_repo,
        }
    }
}

impl RpcHandler for FeedBindMessageHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = FeedBindMessageRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        ensure_broadcast_channel(self.channel_repo.clone(), req.channel_id)?;
        if let Some(source_channel_id) = req.source_channel_id {
            ensure_broadcast_channel(self.channel_repo.clone(), source_channel_id)?;
        }
        if req.source_channel_id.is_some() ^ req.source_message_id.is_some() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "source_channel_id/source_message_id must both be set or both be empty"
                    .to_string(),
            });
        }
        if req.message_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message_id must be positive".to_string(),
            });
        }
        if req.source_message_id.is_some_and(|value| value <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "source_message_id must be positive".to_string(),
            });
        }
        let feed_id = normalize_feed_id(&req.feed_id)?;

        let bound = block_on_repo(self.feed_repo.bind_message_feed(
            req.channel_id,
            req.message_id,
            feed_id,
            req.source_channel_id,
            req.source_message_id,
        ))?;

        Ok(FeedBindMessageResponse {
            feed_ref: Some(to_feed_message_ref(bound)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFeedBindMessage as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct FeedGetMessageRefHandler {
    feed_repo: Arc<dyn FeedInteractionRepository>,
    channel_repo: Arc<dyn ChannelRepository>,
}

impl FeedGetMessageRefHandler {
    fn new(
        feed_repo: Arc<dyn FeedInteractionRepository>,
        channel_repo: Arc<dyn ChannelRepository>,
    ) -> Self {
        Self {
            feed_repo,
            channel_repo,
        }
    }
}

impl RpcHandler for FeedGetMessageRefHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = FeedGetMessageRefRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        ensure_broadcast_channel(self.channel_repo.clone(), req.channel_id)?;
        if req.message_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "message_id must be positive".to_string(),
            });
        }

        let result = block_on_repo(
            self.feed_repo
                .get_message_feed(req.channel_id, req.message_id),
        )?;
        Ok(FeedGetMessageRefResponse {
            exists: result.is_some(),
            feed_ref: result.map(to_feed_message_ref),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFeedGetMessageRef as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct FeedGetInteractionHandler {
    feed_repo: Arc<dyn FeedInteractionRepository>,
}

impl FeedGetInteractionHandler {
    fn new(feed_repo: Arc<dyn FeedInteractionRepository>) -> Self {
        Self { feed_repo }
    }
}

impl RpcHandler for FeedGetInteractionHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = FeedGetInteractionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let feed_id = normalize_feed_id(&req.feed_id)?;
        if req.user_id.is_some_and(|value| value <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "user_id must be positive".to_string(),
            });
        }

        let result = block_on_repo(self.feed_repo.get_post_interaction(&feed_id, req.user_id))?;
        Ok(FeedGetInteractionResponse {
            state: Some(to_feed_interaction_state(result)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFeedGetInteraction as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct FeedSetFavoriteHandler {
    feed_repo: Arc<dyn FeedInteractionRepository>,
}

impl FeedSetFavoriteHandler {
    fn new(feed_repo: Arc<dyn FeedInteractionRepository>) -> Self {
        Self { feed_repo }
    }
}

impl RpcHandler for FeedSetFavoriteHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = FeedSetFavoriteRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let feed_id = normalize_feed_id(&req.feed_id)?;

        let user_id = if req.user_id <= 0 {
            caller_id
        } else if req.user_id == caller_id {
            req.user_id
        } else {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "user_id must match authenticated user".to_string(),
            });
        };

        let result = block_on_repo(self.feed_repo.set_post_favorite(
            user_id,
            &feed_id,
            req.favorited,
        ))?;
        Ok(FeedSetFavoriteResponse {
            state: Some(to_feed_interaction_state(result)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiFeedSetFavorite as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub fn register_feed_handlers(
    registry: &mut MethodRegistry,
    feed_repo: Arc<dyn FeedInteractionRepository>,
    channel_repo: Arc<dyn ChannelRepository>,
) {
    let handlers: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFeedBindMessage as i32,
                name: "feed.bindMessage".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FeedBindMessageHandler::new(
                feed_repo.clone(),
                channel_repo.clone(),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFeedGetMessageRef as i32,
                name: "feed.getMessageRef".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FeedGetMessageRefHandler::new(
                feed_repo.clone(),
                channel_repo.clone(),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFeedGetInteraction as i32,
                name: "feed.getInteraction".to_string(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FeedGetInteractionHandler::new(feed_repo.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiFeedSetFavorite as i32,
                name: "feed.setFavorite".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(FeedSetFavoriteHandler::new(feed_repo)),
        ),
    ];

    for (meta, handler) in handlers {
        registry.register(meta, handler);
    }
}
