//! Bot assistant RPC handlers
//!
//! Provides a minimal protocol-level assistant command bridge via:
//! - `bots.sendCustomRequest`
//! - `bots.getBotCommands`

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use serde::Deserialize;
use serde_json::json;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    bot_command, data_json, ApiMethodId, BotCommand, BotCommandCtor, BotsGetBotCommandsRequest,
    BotsGetBotCommandsResponse, BotsSendCustomRequestRequest, BotsSendCustomRequestResponse,
    DataJson, DataJsonCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use crate::api::assistant::{
    allow_assistant_command_for_key, assistant_command_catalog, assistant_help_text,
    assistant_runtime_config, is_assistant_command_enabled, is_supported_assistant_command,
    normalize_assistant_argument, normalize_assistant_command, AssistantRuntimeConfig,
};
use crate::messaging::matchmaking_discovery_config::get_matchmaking_discovery_config;
use crate::messaging::matchmaking_query_codec::resolve_search_sort;
use crate::messaging::matchmaking_service::{MatchmakingError, MatchmakingService};
use crate::repository::chat_channel_entities::MatchmakingFilter;
use crate::repository::traits::Pagination;

use super::gateway::method_registry::{MethodMeta, MethodRegistry};

#[derive(Debug, Deserialize)]
struct AssistantCustomRequestPayload {
    command: String,
    argument: Option<String>,
    limit: Option<u32>,
}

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

fn format_games_text(game_keyword: Option<&str>, lines: &[String]) -> String {
    if lines.is_empty() {
        return "当前没有可加入的组局".to_string();
    }
    let title = if let Some(game) = game_keyword {
        if game.trim().is_empty() {
            "当前组局列表".to_string()
        } else {
            format!("组局列表：{}", game.trim())
        }
    } else {
        "当前组局列表".to_string()
    };
    format!("{}\n{}", title, lines.join("\n"))
}

fn data_json_text(raw: &str) -> DataJson {
    DataJson {
        kind: Some(data_json::Kind::DataJson(DataJsonCtor {
            data: raw.to_string(),
        })),
    }
}

fn assistant_payload_json(command: &str, text: &str, action: Option<&str>) -> String {
    json!({
        "command": command,
        "text": text,
        "action": action
    })
    .to_string()
}

fn parse_custom_payload(
    req: BotsSendCustomRequestRequest,
) -> ProtocolResult<AssistantCustomRequestPayload> {
    if req.custom_method.trim() != "assistant.command" {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: format!("unsupported custom_method: {}", req.custom_method),
        });
    }
    let data = req
        .params
        .and_then(|data| data.kind)
        .and_then(|kind| match kind {
            data_json::Kind::DataJson(inner) => Some(inner.data),
        })
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "params.data_json.data is required".into(),
        })?;

    serde_json::from_str::<AssistantCustomRequestPayload>(&data).map_err(|err| {
        ProtocolError::RpcError {
            code: 400,
            message: format!("invalid custom request params: {}", err),
        }
    })
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "authentication required".into(),
    })
}

fn command_catalog() -> Vec<BotCommand> {
    let runtime_config = assistant_runtime_config();
    command_catalog_with_config(&runtime_config)
}

fn command_catalog_with_config(runtime_config: &AssistantRuntimeConfig) -> Vec<BotCommand> {
    assistant_command_catalog()
        .into_iter()
        .filter(|item| is_assistant_command_enabled(item.command, &runtime_config))
        .map(|item| BotCommand {
            kind: Some(bot_command::Kind::BotCommand(BotCommandCtor {
                command: item.command.to_string(),
                description: item.description.to_string(),
            })),
        })
        .collect()
}

fn ensure_assistant_rate_limit(
    user_id: i64,
    runtime_config: &AssistantRuntimeConfig,
) -> ProtocolResult<()> {
    let rate_limit_key = format!("rpc:{}", user_id);
    if !allow_assistant_command_for_key(
        &rate_limit_key,
        runtime_config.rate_limit_max_per_minute,
        Duration::from_secs(runtime_config.rate_limit_window_seconds),
    ) {
        return Err(ProtocolError::RpcError {
            code: 429,
            message: "assistant command rate limit exceeded".into(),
        });
    }
    Ok(())
}

fn resolve_assistant_command_response<F>(
    payload: AssistantCustomRequestPayload,
    runtime_config: &AssistantRuntimeConfig,
    search_games: F,
) -> ProtocolResult<(String, String, Option<&'static str>)>
where
    F: FnOnce(Option<String>, u32) -> ProtocolResult<String>,
{
    let command = normalize_assistant_command(&payload.command);
    let argument = normalize_assistant_argument(
        payload.argument.as_deref(),
        runtime_config.max_argument_length,
    )
    .map_err(|message| ProtocolError::RpcError { code: 400, message })?;

    if !is_supported_assistant_command(&command) {
        return Ok((command, "未知命令，输入 /help 查看帮助".to_string(), None));
    }
    if !is_assistant_command_enabled(&command, runtime_config) {
        return Ok((command, "该命令已被管理员禁用".to_string(), None));
    }

    let (text, action): (String, Option<&'static str>) = match command.as_str() {
        "/help" => (assistant_help_text(runtime_config), None),
        "/games" => {
            let limit = payload.limit.unwrap_or(5).clamp(1, 20);
            (search_games(argument.clone(), limit)?, None)
        }
        "/profile" => ("正在打开个人资料页".to_string(), Some("open_profile")),
        "/clear" => (
            "已清空当前会话记录（仅本地）".to_string(),
            Some("clear_chat_local"),
        ),
        "/emoji" => ("已打开表情选择器".to_string(), Some("open_emoji_picker")),
        "/stickers" => ("已打开贴纸面板".to_string(), Some("open_sticker_panel")),
        _ => ("未知命令，输入 /help 查看帮助".to_string(), None),
    };

    Ok((command, text, action))
}

struct BotsSendCustomRequestHandler {
    matchmaking_service: Arc<MatchmakingService>,
}

impl BotsSendCustomRequestHandler {
    fn new(matchmaking_service: Arc<MatchmakingService>) -> Self {
        Self {
            matchmaking_service,
        }
    }
}

impl RpcHandler for BotsSendCustomRequestHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = BotsSendCustomRequestRequest::decode(params).map_err(|e| {
            ProtocolError::DecodingError(format!(
                "decode BotsSendCustomRequestRequest failed: {}",
                e
            ))
        })?;
        let payload = parse_custom_payload(req)?;
        let runtime_config = assistant_runtime_config();
        let user_id = require_user_id(context)?;
        ensure_assistant_rate_limit(user_id, &runtime_config)?;
        let (command, text, action) =
            resolve_assistant_command_response(payload, &runtime_config, |argument, limit| {
                let discovery_config = get_matchmaking_discovery_config();
                let filter = MatchmakingFilter {
                    game: argument,
                    mode: None,
                    status: discovery_config.default_status,
                    creator_id: None,
                    start_time_after: None,
                    start_time_before: None,
                    has_open_seats: Some(true),
                };
                let sort = resolve_search_sort(
                    None,
                    discovery_config.default_sort,
                    discovery_config.recommend_enabled,
                );
                let pagination = Pagination {
                    page: 1,
                    page_size: limit,
                };
                let game_keyword = filter.game.clone();
                let result = block_on_matchmaking(
                    self.matchmaking_service
                        .search_with_sort(filter, pagination, sort, None),
                )?;
                let lines = result
                    .items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        format!(
                            "{}. {}（{}，{}/{}）",
                            index + 1,
                            item.title,
                            item.game,
                            item.filled_seats,
                            item.total_seats
                        )
                    })
                    .collect::<Vec<_>>();
                Ok(format_games_text(game_keyword.as_deref(), &lines))
            })?;

        let response = BotsSendCustomRequestResponse {
            result: Some(data_json_text(&assistant_payload_json(
                &command, &text, action,
            ))),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiBotsSendcustomrequest as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(8)
    }
}

struct BotsGetBotCommandsHandler;

impl RpcHandler for BotsGetBotCommandsHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = BotsGetBotCommandsRequest::decode(params).map_err(|e| {
            ProtocolError::DecodingError(format!("decode BotsGetBotCommandsRequest failed: {}", e))
        })?;
        let response = BotsGetBotCommandsResponse {
            result: command_catalog(),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiBotsGetbotcommands as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub fn register_bot_assistant_handlers(
    registry: &mut MethodRegistry,
    matchmaking_service: Arc<MatchmakingService>,
) {
    let methods: Vec<(MethodMeta, Box<dyn RpcHandler>)> = vec![
        (
            MethodMeta {
                method_id: ApiMethodId::ApiBotsSendcustomrequest as i32,
                name: "bots.sendCustomRequest".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(BotsSendCustomRequestHandler::new(
                matchmaking_service.clone(),
            )),
        ),
        (
            MethodMeta {
                method_id: ApiMethodId::ApiBotsGetbotcommands as i32,
                name: "bots.getBotCommands".into(),
                mutating: false,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(BotsGetBotCommandsHandler),
        ),
    ];

    for (meta, handler) in methods {
        registry.register(meta, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, RwLock};

    use crate::api::assistant::{
        assistant_runtime_config, update_assistant_runtime_config, AssistantRuntimeConfigUpdate,
    };
    use crate::repository::state_backed_chat_channel::{
        ChatChannelStateStorage, PersistedChatChannelState, StateBackedChatParticipantRepository,
        StateBackedChatRepository, StateBackedMatchmakingRepository,
    };
    use crate::repository::RepositoryError;
    use crate::repository::{MatchmakingEntity, MatchmakingStatus};
    use chrono::Utc;
    use im_protocol::rpc_context::RpcContext;

    static NEXT_TEST_USER_ID: AtomicI64 = AtomicI64::new(1_000_000);

    fn test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct AssistantRuntimeConfigRestoreGuard {
        snapshot: AssistantRuntimeConfig,
    }

    impl AssistantRuntimeConfigRestoreGuard {
        fn capture() -> Self {
            Self {
                snapshot: assistant_runtime_config(),
            }
        }
    }

    impl Drop for AssistantRuntimeConfigRestoreGuard {
        fn drop(&mut self) {
            let _ = update_assistant_runtime_config(AssistantRuntimeConfigUpdate {
                enabled_commands: Some(self.snapshot.enabled_commands.clone()),
                max_argument_length: Some(self.snapshot.max_argument_length),
                rate_limit_max_per_minute: Some(self.snapshot.rate_limit_max_per_minute),
                rate_limit_window_seconds: Some(self.snapshot.rate_limit_window_seconds),
            });
        }
    }

    struct TestStateStorage {
        state: RwLock<PersistedChatChannelState>,
    }

    impl TestStateStorage {
        fn new() -> Self {
            Self {
                state: RwLock::new(PersistedChatChannelState::default()),
            }
        }
    }

    #[async_trait]
    impl ChatChannelStateStorage for TestStateStorage {
        async fn load_state(&self) -> Result<PersistedChatChannelState, RepositoryError> {
            let guard = self
                .state
                .read()
                .map_err(|_| RepositoryError::Internal("state poisoned".to_string()))?;
            Ok(guard.clone())
        }

        async fn save_state(
            &self,
            state: &PersistedChatChannelState,
        ) -> Result<(), RepositoryError> {
            let mut guard = self
                .state
                .write()
                .map_err(|_| RepositoryError::Internal("state poisoned".to_string()))?;
            *guard = state.clone();
            Ok(())
        }
    }

    fn build_test_handler() -> BotsSendCustomRequestHandler {
        let storage = Arc::new(TestStateStorage::new());
        build_test_handler_with_storage(storage)
    }

    fn build_test_handler_with_matchmaking_items(
        items: Vec<MatchmakingEntity>,
    ) -> BotsSendCustomRequestHandler {
        let storage = Arc::new(TestStateStorage::new());
        {
            let mut guard = storage
                .state
                .write()
                .expect("test state should allow write");
            for item in items {
                guard.matchmaking.insert(item.id, item);
            }
        }
        build_test_handler_with_storage(storage)
    }

    fn build_test_handler_with_storage(
        storage: Arc<TestStateStorage>,
    ) -> BotsSendCustomRequestHandler {
        let service = Arc::new(MatchmakingService::new(
            Arc::new(StateBackedMatchmakingRepository::new(storage.clone())),
            Arc::new(StateBackedChatRepository::new(storage.clone())),
            Arc::new(StateBackedChatParticipantRepository::new(storage)),
        ));
        BotsSendCustomRequestHandler::new(service)
    }

    fn build_test_context(user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiBotsSendcustomrequest as i32)
            .build()
    }

    fn build_custom_request(command: &str, argument: Option<&str>) -> BotsSendCustomRequestRequest {
        build_custom_request_with_limit(command, argument, None)
    }

    fn build_custom_request_with_limit(
        command: &str,
        argument: Option<&str>,
        limit: Option<u32>,
    ) -> BotsSendCustomRequestRequest {
        let mut payload = serde_json::Map::new();
        payload.insert(
            "command".to_string(),
            serde_json::Value::String(command.to_string()),
        );
        if let Some(value) = argument {
            payload.insert(
                "argument".to_string(),
                serde_json::Value::String(value.to_string()),
            );
        }
        if let Some(value) = limit {
            payload.insert("limit".to_string(), serde_json::Value::Number(value.into()));
        }
        BotsSendCustomRequestRequest {
            custom_method: "assistant.command".to_string(),
            params: Some(DataJson {
                kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                    data: serde_json::Value::Object(payload).to_string(),
                })),
            }),
        }
    }

    fn extract_response_payload(response: BotsSendCustomRequestResponse) -> serde_json::Value {
        let raw = response
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                data_json::Kind::DataJson(inner) => Some(inner.data),
            })
            .expect("data_json payload should exist");
        serde_json::from_str(&raw).expect("payload should be valid json")
    }

    fn extract_bot_commands(response: BotsGetBotCommandsResponse) -> Vec<String> {
        response
            .result
            .into_iter()
            .filter_map(|item| match item.kind {
                Some(bot_command::Kind::BotCommand(value)) => Some(value.command),
                _ => None,
            })
            .collect::<Vec<_>>()
    }

    fn test_matchmaking_entity(
        id: i64,
        title: &str,
        game: &str,
        filled_seats: i32,
        total_seats: i32,
    ) -> MatchmakingEntity {
        let now = Utc::now();
        MatchmakingEntity {
            id,
            title: title.to_string(),
            game: game.to_string(),
            mode: Some("ranked".to_string()),
            rank: Some("diamond".to_string()),
            start_time: Some(now),
            total_seats,
            filled_seats,
            chat_id: 100,
            message_id: 200,
            status: MatchmakingStatus::Waiting,
            creator_id: 1,
            template_id: None,
            metadata: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn normalize_command_adds_slash() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        assert_eq!(normalize_assistant_command(" help "), "/help");
        assert_eq!(normalize_assistant_command("/games"), "/games");
    }

    #[test]
    fn catalog_contains_core_commands() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let commands = command_catalog();
        assert!(commands.len() >= 6);
    }

    #[test]
    fn catalog_respects_runtime_enabled_commands() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let runtime_config = AssistantRuntimeConfig {
            enabled_commands: vec!["/help".to_string(), "/profile".to_string()],
            max_argument_length: 32,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: 60,
        };
        let commands = command_catalog_with_config(&runtime_config);
        let values = commands
            .iter()
            .filter_map(|item| match item.kind.as_ref() {
                Some(bot_command::Kind::BotCommand(value)) => Some(value.command.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(values, vec!["/help".to_string(), "/profile".to_string()]);
    }

    #[test]
    fn assistant_payload_json_includes_action() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let raw = assistant_payload_json("/profile", "ok", Some("open_profile"));
        let value: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(value["command"], "/profile");
        assert_eq!(value["action"], "open_profile");
    }

    #[test]
    fn resolve_command_returns_disabled_message_when_not_enabled() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let runtime_config = AssistantRuntimeConfig {
            enabled_commands: vec!["/help".to_string()],
            max_argument_length: 32,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: 60,
        };
        let payload = AssistantCustomRequestPayload {
            command: "/profile".to_string(),
            argument: None,
            limit: None,
        };

        let (command, text, action) =
            resolve_assistant_command_response(payload, &runtime_config, |_arg, _limit| {
                panic!("games lookup should not be called")
            })
            .expect("resolve should succeed");

        assert_eq!(command, "/profile");
        assert_eq!(text, "该命令已被管理员禁用");
        assert!(action.is_none());
    }

    #[test]
    fn resolve_command_rejects_too_long_argument() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let runtime_config = AssistantRuntimeConfig {
            enabled_commands: vec!["/help".to_string(), "/games".to_string()],
            max_argument_length: 2,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: 60,
        };
        let payload = AssistantCustomRequestPayload {
            command: "/games".to_string(),
            argument: Some("abcdef".to_string()),
            limit: None,
        };

        let result =
            resolve_assistant_command_response(payload, &runtime_config, |_arg, _limit| {
                panic!("games lookup should not be called")
            });

        match result {
            Err(ProtocolError::RpcError { code, message }) => {
                assert_eq!(code, 400);
                assert!(message.contains("argument too long"));
            }
            other => panic!("expected RpcError(400), got {:?}", other),
        }
    }

    #[test]
    fn ensure_rate_limit_returns_429_when_exceeded() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let runtime_config = AssistantRuntimeConfig {
            enabled_commands: vec!["/help".to_string()],
            max_argument_length: 32,
            rate_limit_max_per_minute: 1,
            rate_limit_window_seconds: 3600,
        };
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);

        assert!(ensure_assistant_rate_limit(user_id, &runtime_config).is_ok());
        let second = ensure_assistant_rate_limit(user_id, &runtime_config);
        match second {
            Err(ProtocolError::RpcError { code, message }) => {
                assert_eq!(code, 429);
                assert_eq!(message, "assistant command rate limit exceeded");
            }
            other => panic!("expected RpcError(429), got {:?}", other),
        }
    }

    #[test]
    fn send_custom_request_round_trip_returns_help_payload() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let handler = build_test_handler();
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);
        let context = build_test_context(user_id);
        let request = build_custom_request("/help", None);

        let encoded = handler
            .handle(&context, &request.encode_to_vec())
            .expect("rpc should succeed");
        let response =
            BotsSendCustomRequestResponse::decode(encoded.as_slice()).expect("decode should work");
        let payload = extract_response_payload(response);

        assert_eq!(payload["command"], "/help");
        assert!(payload["text"]
            .as_str()
            .unwrap_or_default()
            .contains("可用命令"));
    }

    #[test]
    fn send_custom_request_rejects_unknown_custom_method() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let handler = build_test_handler();
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);
        let context = build_test_context(user_id);
        let mut request = build_custom_request("/help", None);
        request.custom_method = "assistant.other".to_string();

        let result = handler.handle(&context, &request.encode_to_vec());
        match result {
            Err(ProtocolError::RpcError { code, message }) => {
                assert_eq!(code, 400);
                assert!(message.contains("unsupported custom_method"));
            }
            other => panic!("expected RpcError(400), got {:?}", other),
        }
    }

    #[test]
    fn send_custom_request_games_round_trip_returns_formatted_list() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let handler = build_test_handler_with_matchmaking_items(vec![
            test_matchmaking_entity(1, "五排冲分", "王者荣耀", 3, 5),
            test_matchmaking_entity(2, "夜间娱乐", "英雄联盟", 2, 5),
        ]);
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);
        let context = build_test_context(user_id);
        let request = build_custom_request("/games", Some("王者荣耀"));

        let encoded = handler
            .handle(&context, &request.encode_to_vec())
            .expect("rpc should succeed");
        let response =
            BotsSendCustomRequestResponse::decode(encoded.as_slice()).expect("decode should work");
        let payload = extract_response_payload(response);

        assert_eq!(payload["command"], "/games");
        let text = payload["text"].as_str().unwrap_or_default();
        assert!(text.contains("组局列表：王者荣耀"));
        assert!(text.contains("1. 五排冲分（王者荣耀，3/5）"));
        assert!(!text.contains("夜间娱乐"));
    }

    #[test]
    fn send_custom_request_games_round_trip_returns_empty_text_when_no_matchmaking() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let handler = build_test_handler_with_matchmaking_items(vec![]);
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);
        let context = build_test_context(user_id);
        let request = build_custom_request("/games", Some("王者荣耀"));

        let encoded = handler
            .handle(&context, &request.encode_to_vec())
            .expect("rpc should succeed");
        let response =
            BotsSendCustomRequestResponse::decode(encoded.as_slice()).expect("decode should work");
        let payload = extract_response_payload(response);

        assert_eq!(payload["command"], "/games");
        assert_eq!(payload["text"], "当前没有可加入的组局");
    }

    #[test]
    fn send_custom_request_games_round_trip_respects_limit() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let now = Utc::now();
        let mut item1 = test_matchmaking_entity(1, "第一车队", "王者荣耀", 1, 5);
        item1.updated_at = now;
        item1.created_at = now;
        let mut item2 = test_matchmaking_entity(2, "第二车队", "王者荣耀", 2, 5);
        item2.updated_at = now;
        item2.created_at = now;

        let handler = build_test_handler_with_matchmaking_items(vec![item1, item2]);
        let user_id = NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst);
        let context = build_test_context(user_id);
        let request = build_custom_request_with_limit("/games", Some("王者荣耀"), Some(1));

        let encoded = handler
            .handle(&context, &request.encode_to_vec())
            .expect("rpc should succeed");
        let response =
            BotsSendCustomRequestResponse::decode(encoded.as_slice()).expect("decode should work");
        let payload = extract_response_payload(response);

        assert_eq!(payload["command"], "/games");
        let text = payload["text"].as_str().unwrap_or_default();
        assert!(text.contains("组局列表：王者荣耀"));
        assert!(text.contains('\n'));
        assert!(text.contains("1. "));
        assert!(!text.contains("\n2. "));
        let contains_first = text.contains("第一车队");
        let contains_second = text.contains("第二车队");
        assert!(contains_first ^ contains_second);
    }

    #[test]
    fn get_bot_commands_round_trip_reflects_runtime_enabled_commands() {
        let _test_guard = test_lock().lock().expect("test lock should be available");
        let _restore_guard = AssistantRuntimeConfigRestoreGuard::capture();

        update_assistant_runtime_config(AssistantRuntimeConfigUpdate {
            enabled_commands: Some(vec!["/help".to_string(), "/games".to_string()]),
            max_argument_length: None,
            rate_limit_max_per_minute: None,
            rate_limit_window_seconds: None,
        })
        .expect("runtime config update should succeed");

        let handler = BotsGetBotCommandsHandler;
        let context = build_test_context(NEXT_TEST_USER_ID.fetch_add(1, Ordering::SeqCst));
        let request = BotsGetBotCommandsRequest {
            scope: None,
            lang_code: String::new(),
        };

        let encoded = handler
            .handle(&context, &request.encode_to_vec())
            .expect("rpc should succeed");
        let response =
            BotsGetBotCommandsResponse::decode(encoded.as_slice()).expect("decode should work");
        let commands = extract_bot_commands(response);

        assert_eq!(commands, vec!["/help".to_string(), "/games".to_string()]);
    }

    #[test]
    fn block_on_matchmaking_inside_runtime_thread_does_not_panic() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime should build");

        let result = runtime
            .block_on(async { block_on_matchmaking(async { Ok::<_, MatchmakingError>(9_i64) }) });

        assert_eq!(result.expect("bridge should succeed"), 9_i64);
    }
}
