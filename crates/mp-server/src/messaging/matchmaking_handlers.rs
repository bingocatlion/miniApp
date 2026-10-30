//! Matchmaking RPC handlers
//!
//! Provides protocol-level (`ApiRequest.method_id`) matchmaking APIs so SDK can
//! use the same WS/TL gateway path as chat/channel handlers.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use prost::Message;
use serde_json::{Map, Value};

use im_protocol::error::{ProtocolError, ProtocolResult};
#[cfg(test)]
use im_protocol::protocol::MatchmakingSortValue;
use im_protocol::protocol::{
    ApiMethodId, MatchmakingActionRequest, MatchmakingActionResponse, MatchmakingCardSettings,
    MatchmakingCreateRequest, MatchmakingCreateResponse, MatchmakingGetRequest,
    MatchmakingGetResponse, MatchmakingItem, MatchmakingSearchRequest, MatchmakingSearchResponse,
    MatchmakingStatusValue,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::messaging::matchmaking_discovery_config::get_matchmaking_discovery_config;
#[cfg(test)]
use crate::messaging::matchmaking_discovery_config::MatchmakingSortStrategy;
use crate::messaging::matchmaking_query_codec::{
    normalize_preferred_creator_ids, parse_matchmaking_sort_proto, resolve_search_sort,
};
use crate::messaging::matchmaking_service::{
    CreateMatchmakingRequest, MatchmakingError, MatchmakingResponse, MatchmakingService,
};
use crate::repository::chat_channel_entities::{MatchmakingEntity, MatchmakingFilter};
use crate::repository::traits::Pagination;

fn map_matchmaking_error(err: MatchmakingError) -> ProtocolError {
    match err {
        MatchmakingError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        MatchmakingError::PermissionDenied(message) => {
            ProtocolError::RpcError { code: 403, message }
        }
        MatchmakingError::NotFound(id) => ProtocolError::RpcError {
            code: 404,
            message: format!("matchmaking {} not found", id),
        },
        MatchmakingError::Full { filled, total } => ProtocolError::RpcError {
            code: 409,
            message: format!("matchmaking is full ({}/{})", filled, total),
        },
        MatchmakingError::InvalidTransition { from, to } => ProtocolError::RpcError {
            code: 409,
            message: format!("invalid transition: {} -> {}", from, to),
        },
        MatchmakingError::Repository(repo_err) => {
            ProtocolError::InternalError(repo_err.to_string())
        }
    }
}

fn block_on_matchmaking<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, MatchmakingError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future).map_err(map_matchmaking_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "matchmaking runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "authentication required".into(),
    })
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn to_datetime(value: Option<i64>) -> Option<DateTime<Utc>> {
    value.and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
}

fn to_timestamp(value: Option<DateTime<Utc>>) -> Option<i64> {
    value.map(|dt| dt.timestamp())
}

fn to_status_proto(status: crate::repository::chat_channel_entities::MatchmakingStatus) -> i32 {
    match status {
        crate::repository::chat_channel_entities::MatchmakingStatus::Waiting => {
            MatchmakingStatusValue::MatchmakingStatusWaiting as i32
        }
        crate::repository::chat_channel_entities::MatchmakingStatus::InProgress => {
            MatchmakingStatusValue::MatchmakingStatusInProgress as i32
        }
        crate::repository::chat_channel_entities::MatchmakingStatus::Finished => {
            MatchmakingStatusValue::MatchmakingStatusFinished as i32
        }
        crate::repository::chat_channel_entities::MatchmakingStatus::Cancelled => {
            MatchmakingStatusValue::MatchmakingStatusCancelled as i32
        }
    }
}

fn from_status_proto(
    status: Option<i32>,
) -> Option<crate::repository::chat_channel_entities::MatchmakingStatus> {
    match status {
        Some(v) if v == MatchmakingStatusValue::MatchmakingStatusWaiting as i32 => {
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::Waiting)
        }
        Some(v) if v == MatchmakingStatusValue::MatchmakingStatusInProgress as i32 => {
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::InProgress)
        }
        Some(v) if v == MatchmakingStatusValue::MatchmakingStatusFinished as i32 => {
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::Finished)
        }
        Some(v) if v == MatchmakingStatusValue::MatchmakingStatusCancelled as i32 => {
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::Cancelled)
        }
        _ => None,
    }
}

fn extract_settings(settings: Option<&MatchmakingCardSettings>) -> Map<String, Value> {
    let mut map = Map::new();
    if let Some(settings) = settings {
        if let Some(value) = normalize_optional(settings.rank_requirement.clone()) {
            map.insert("rank_requirement".into(), Value::String(value));
        }
        if let Some(value) = normalize_optional(settings.voice_preference.clone()) {
            map.insert("voice_preference".into(), Value::String(value));
        }
        if let Some(value) = normalize_optional(settings.goal.clone()) {
            map.insert("goal".into(), Value::String(value));
        }
        if let Some(value) = normalize_optional(settings.requirements.clone()) {
            map.insert("requirements".into(), Value::String(value));
        }
        if let Some(value) = normalize_optional(settings.region.clone()) {
            map.insert("region".into(), Value::String(value));
        }
        if let Some(value) = normalize_optional(settings.language.clone()) {
            map.insert("language".into(), Value::String(value));
        }
        if let Some(value) = settings.start_time {
            map.insert("start_time".into(), Value::Number(value.into()));
        }
    }
    map
}

fn parse_metadata_json(raw: Option<String>) -> ProtocolResult<Map<String, Value>> {
    let Some(raw) = raw else {
        return Ok(Map::new());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }

    let value: Value = serde_json::from_str(trimmed).map_err(|e| ProtocolError::RpcError {
        code: 400,
        message: format!("invalid metadata_json: {}", e),
    })?;

    match value {
        Value::Object(object) => Ok(object),
        _ => Err(ProtocolError::RpcError {
            code: 400,
            message: "metadata_json must be a JSON object".into(),
        }),
    }
}

fn entity_to_proto(entity: MatchmakingEntity) -> MatchmakingItem {
    let metadata_json = entity
        .metadata
        .as_ref()
        .map(|metadata| metadata.to_string())
        .filter(|value| !value.is_empty());
    let settings = entity.metadata.as_ref().and_then(|metadata| {
        let object = metadata.as_object()?;
        Some(MatchmakingCardSettings {
            rank_requirement: object
                .get("rank_requirement")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            voice_preference: object
                .get("voice_preference")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            goal: object
                .get("goal")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            requirements: object
                .get("requirements")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            region: object
                .get("region")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            language: object
                .get("language")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            start_time: object.get("start_time").and_then(Value::as_i64),
        })
    });

    MatchmakingItem {
        id: entity.id,
        title: entity.title,
        game: entity.game,
        mode: entity.mode,
        rank: entity.rank,
        start_time: to_timestamp(entity.start_time),
        total_seats: entity.total_seats,
        filled_seats: entity.filled_seats,
        chat_id: entity.chat_id,
        message_id: entity.message_id,
        status: to_status_proto(entity.status),
        creator_id: entity.creator_id,
        template_id: entity.template_id,
        settings,
        metadata_json,
        created_at: entity.created_at.timestamp(),
        updated_at: entity.updated_at.timestamp(),
    }
}

fn into_action_response(response: MatchmakingResponse) -> MatchmakingActionResponse {
    MatchmakingActionResponse {
        matchmaking: Some(entity_to_proto(response.matchmaking)),
        upgraded_to_channel: response.upgraded_to_channel,
    }
}

pub struct MatchmakingCreateHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingCreateHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingCreateHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MatchmakingCreateRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let creator_id = if req.creator_id == 0 {
            caller_id
        } else if req.creator_id == caller_id {
            req.creator_id
        } else {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "creator_id must match authenticated user".into(),
            });
        };

        let mut metadata_map = parse_metadata_json(req.metadata_json)?;
        metadata_map.extend(extract_settings(req.settings.as_ref()));
        let metadata = if metadata_map.is_empty() {
            None
        } else {
            Some(Value::Object(metadata_map))
        };

        let service_req = CreateMatchmakingRequest {
            title: req.title,
            game: req.game,
            mode: normalize_optional(req.mode),
            rank: normalize_optional(req.rank),
            start_time: to_datetime(req.start_time),
            total_seats: req.total_seats,
            chat_id: req.chat_id,
            creator_id,
            template_id: req.template_id,
            metadata,
        };
        let created = block_on_matchmaking(self.service.create(service_req))?;
        Ok(MatchmakingCreateResponse {
            matchmaking: Some(entity_to_proto(created.matchmaking)),
            upgraded_to_channel: created.upgraded_to_channel,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingCreate as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingJoinHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingJoinHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingJoinHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MatchmakingActionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let user_id = if req.user_id == 0 {
            caller_id
        } else {
            req.user_id
        };
        if user_id != caller_id {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "user_id must match authenticated user".into(),
            });
        }

        let joined = block_on_matchmaking(self.service.join(req.matchmaking_id, user_id))?;
        Ok(into_action_response(joined).encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingJoin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingLeaveHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingLeaveHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingLeaveHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MatchmakingActionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let user_id = if req.user_id == 0 {
            caller_id
        } else {
            req.user_id
        };
        if user_id != caller_id {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "user_id must match authenticated user".into(),
            });
        }

        let updated = block_on_matchmaking(self.service.leave(req.matchmaking_id, user_id))?;
        Ok(MatchmakingActionResponse {
            matchmaking: Some(entity_to_proto(updated)),
            upgraded_to_channel: false,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingLeave as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingFinishHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingFinishHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingFinishHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MatchmakingActionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let user_id = if req.user_id == 0 {
            caller_id
        } else {
            req.user_id
        };

        let updated = block_on_matchmaking(self.service.finish(req.matchmaking_id, user_id))?;
        Ok(MatchmakingActionResponse {
            matchmaking: Some(entity_to_proto(updated)),
            upgraded_to_channel: false,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingFinish as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingCancelHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingCancelHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingCancelHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = MatchmakingActionRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let user_id = if req.user_id == 0 {
            caller_id
        } else {
            req.user_id
        };

        let updated = block_on_matchmaking(self.service.cancel(req.matchmaking_id, user_id))?;
        Ok(MatchmakingActionResponse {
            matchmaking: Some(entity_to_proto(updated)),
            upgraded_to_channel: false,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingCancel as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingGetHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingGetHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingGetHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MatchmakingGetRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let Some(item) = block_on_matchmaking(self.service.find_by_id(req.matchmaking_id))? else {
            return Err(ProtocolError::RpcError {
                code: 404,
                message: format!("matchmaking {} not found", req.matchmaking_id),
            });
        };

        Ok(MatchmakingGetResponse {
            matchmaking: Some(entity_to_proto(item)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingGet as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub struct MatchmakingSearchHandler {
    service: Arc<MatchmakingService>,
}

impl MatchmakingSearchHandler {
    pub fn new(service: Arc<MatchmakingService>) -> Self {
        Self { service }
    }
}

impl RpcHandler for MatchmakingSearchHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = MatchmakingSearchRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let discovery_config = get_matchmaking_discovery_config();
        let requested_sort = parse_matchmaking_sort_proto(req.sort);
        let page_size = req
            .page_size
            .unwrap_or(discovery_config.default_page_size as i32)
            .clamp(1, discovery_config.max_page_size.max(1) as i32);
        let sort = resolve_search_sort(
            requested_sort,
            discovery_config.default_sort,
            discovery_config.recommend_enabled,
        );
        let preferred_creator_ids = normalize_preferred_creator_ids(&req.preferred_creator_ids);
        let filter = MatchmakingFilter {
            game: normalize_optional(req.game),
            mode: normalize_optional(req.mode),
            status: from_status_proto(req.status).or(discovery_config.default_status),
            creator_id: req.creator_id,
            start_time_after: to_datetime(req.start_time_after),
            start_time_before: to_datetime(req.start_time_before),
            has_open_seats: req
                .has_open_seats
                .or(discovery_config.default_has_open_seats),
        };
        let pagination = Pagination {
            page: req.page.unwrap_or(1).max(1) as u32,
            page_size: page_size as u32,
        };
        let result = block_on_matchmaking(self.service.search_with_sort(
            filter,
            pagination,
            sort,
            preferred_creator_ids,
        ))?;

        Ok(MatchmakingSearchResponse {
            items: result.items.into_iter().map(entity_to_proto).collect(),
            total: result.total,
            page: result.page as i32,
            page_size: result.page_size as i32,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMatchmakingSearch as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

use super::gateway::method_registry::{MethodMeta, MethodRegistry};

pub fn register_matchmaking_handlers(
    registry: &mut MethodRegistry,
    service: Arc<MatchmakingService>,
) {
    let methods: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingCreate as i32,
                name: "matchmaking.create".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingCreateHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingJoin as i32,
                name: "matchmaking.join".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingJoinHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingLeave as i32,
                name: "matchmaking.leave".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingLeaveHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingFinish as i32,
                name: "matchmaking.finish".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingFinishHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingCancel as i32,
                name: "matchmaking.cancel".into(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingCancelHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingGet as i32,
                name: "matchmaking.get".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingGetHandler::new(service.clone())),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiMatchmakingSearch as i32,
                name: "matchmaking.search".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MatchmakingSearchHandler::new(service)),
        ),
    ];

    for (meta, handler) in methods {
        registry.register(meta, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use im_protocol::rpc_context::RpcContext;
    use serde_json::json;

    #[test]
    fn require_user_id_rejects_unauthenticated_context() {
        let context = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(None)
            .request_id(100)
            .method_id(ApiMethodId::ApiMatchmakingCreate as i32)
            .build();

        let result = require_user_id(&context);
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
    }

    #[test]
    fn require_user_id_accepts_authenticated_context() {
        let context = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(42))
            .request_id(100)
            .method_id(ApiMethodId::ApiMatchmakingCreate as i32)
            .build();

        let user_id = require_user_id(&context).expect("user_id should be present");
        assert_eq!(user_id, 42);
    }

    #[test]
    fn parse_metadata_json_accepts_object_and_empty() {
        let empty = parse_metadata_json(None).expect("none should be accepted");
        assert!(empty.is_empty());

        let blank = parse_metadata_json(Some("   ".to_string())).expect("blank should be accepted");
        assert!(blank.is_empty());

        let object =
            parse_metadata_json(Some(r#"{"rank_requirement":"diamond"}"#.to_string())).unwrap();
        assert_eq!(
            object.get("rank_requirement"),
            Some(&Value::String("diamond".to_string()))
        );
    }

    #[test]
    fn parse_metadata_json_rejects_invalid_and_non_object() {
        let invalid = parse_metadata_json(Some("{invalid json}".to_string()));
        assert!(matches!(
            invalid,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));

        let non_object = parse_metadata_json(Some(r#"["a", "b"]"#.to_string()));
        assert!(matches!(
            non_object,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));
    }

    #[test]
    fn extract_settings_only_keeps_non_empty_fields() {
        let settings = MatchmakingCardSettings {
            rank_requirement: Some(" diamond ".to_string()),
            voice_preference: Some("".to_string()),
            goal: Some("上分".to_string()),
            requirements: None,
            region: Some("CN".to_string()),
            language: Some("zh-CN".to_string()),
            start_time: Some(1_735_689_600),
        };

        let map = extract_settings(Some(&settings));
        assert_eq!(
            map.get("rank_requirement"),
            Some(&Value::String("diamond".to_string()))
        );
        assert!(!map.contains_key("voice_preference"));
        assert_eq!(map.get("goal"), Some(&Value::String("上分".to_string())));
        assert_eq!(map.get("region"), Some(&Value::String("CN".to_string())));
        assert_eq!(
            map.get("language"),
            Some(&Value::String("zh-CN".to_string()))
        );
        assert_eq!(
            map.get("start_time"),
            Some(&Value::Number(1_735_689_600i64.into()))
        );
    }

    #[test]
    fn from_status_proto_maps_known_and_unknown_values() {
        assert_eq!(
            from_status_proto(Some(
                MatchmakingStatusValue::MatchmakingStatusWaiting as i32
            )),
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::Waiting)
        );
        assert_eq!(
            from_status_proto(Some(
                MatchmakingStatusValue::MatchmakingStatusInProgress as i32
            )),
            Some(crate::repository::chat_channel_entities::MatchmakingStatus::InProgress)
        );
        assert_eq!(from_status_proto(Some(9999)), None);
        assert_eq!(from_status_proto(None), None);
    }

    #[test]
    fn parse_matchmaking_sort_proto_maps_known_and_unknown_values() {
        assert_eq!(
            parse_matchmaking_sort_proto(Some(MatchmakingSortValue::MatchmakingSortRecent as i32)),
            Some(MatchmakingSortStrategy::Recent)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortStartTime as i32
            )),
            Some(MatchmakingSortStrategy::StartTime)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortOpenSeats as i32
            )),
            Some(MatchmakingSortStrategy::OpenSeats)
        );
        assert_eq!(
            parse_matchmaking_sort_proto(Some(
                MatchmakingSortValue::MatchmakingSortRecommended as i32
            )),
            Some(MatchmakingSortStrategy::Recommended)
        );
        assert_eq!(parse_matchmaking_sort_proto(Some(9999)), None);
        assert_eq!(parse_matchmaking_sort_proto(None), None);
    }

    #[test]
    fn normalize_preferred_creator_ids_filters_non_positive_and_deduplicates() {
        let normalized = normalize_preferred_creator_ids(&[1, 2, 2, 0, -3, 5]);
        let values = normalized.expect("should keep positive ids");
        assert_eq!(values.len(), 3);
        assert!(values.contains(&1));
        assert!(values.contains(&2));
        assert!(values.contains(&5));
    }

    #[test]
    fn normalize_preferred_creator_ids_returns_none_when_empty_after_filter() {
        assert_eq!(normalize_preferred_creator_ids(&[]), None);
        assert_eq!(normalize_preferred_creator_ids(&[0, -1, -99]), None);
    }

    #[test]
    fn entity_to_proto_maps_metadata_to_settings() {
        let now = Utc::now();
        let entity = MatchmakingEntity {
            id: 1,
            title: "排位开黑".to_string(),
            game: "valorant".to_string(),
            mode: Some("5v5".to_string()),
            rank: Some("diamond".to_string()),
            start_time: Some(now),
            total_seats: 5,
            filled_seats: 2,
            chat_id: 100,
            message_id: 200,
            status: crate::repository::chat_channel_entities::MatchmakingStatus::Waiting,
            creator_id: 42,
            template_id: Some(9),
            metadata: Some(json!({
                "rank_requirement": "diamond",
                "voice_preference": "voice",
                "goal": "rank_up",
                "requirements": "duelist",
                "region": "NA",
                "language": "en-US",
                "start_time": now.timestamp(),
                "extra": "x"
            })),
            created_at: now,
            updated_at: now,
        };

        let item = entity_to_proto(entity);
        let settings = item.settings.expect("settings should be generated");
        assert_eq!(settings.rank_requirement.as_deref(), Some("diamond"));
        assert_eq!(settings.voice_preference.as_deref(), Some("voice"));
        assert_eq!(settings.goal.as_deref(), Some("rank_up"));
        assert_eq!(settings.requirements.as_deref(), Some("duelist"));
        assert_eq!(settings.region.as_deref(), Some("NA"));
        assert_eq!(settings.language.as_deref(), Some("en-US"));
        assert_eq!(settings.start_time, Some(now.timestamp()));
        assert!(item
            .metadata_json
            .as_deref()
            .unwrap_or_default()
            .contains("\"extra\":\"x\""));
    }

    #[test]
    fn block_on_matchmaking_inside_runtime_thread_does_not_panic() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime should build");

        let result = runtime
            .block_on(async { block_on_matchmaking(async { Ok::<_, MatchmakingError>(7_i64) }) });

        assert_eq!(result.expect("bridge should succeed"), 7_i64);
    }
}
