//! 助手命令 API

use actix_web::{post, web, HttpResponse};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::errors::SuccessResponse;
use crate::messaging::integration::IntegratedMessagingService;
use crate::messaging::matchmaking_discovery_config::get_matchmaking_discovery_config;
use crate::messaging::matchmaking_query_codec::resolve_search_sort;
use crate::middleware::AuthenticatedUser;
use crate::repository::chat_channel_entities::MatchmakingFilter;
use crate::repository::traits::Pagination;

pub const ASSISTANT_RATE_LIMIT_DEFAULT_PER_MINUTE: usize = 30;
pub const ASSISTANT_RATE_LIMIT_ENV_KEY: &str = "ASSISTANT_COMMAND_MAX_PER_MIN";
pub const ASSISTANT_RATE_LIMIT_WINDOW_SECS: u64 = 60;
pub const ASSISTANT_MAX_ARGUMENT_LENGTH: usize = 32;
pub const ASSISTANT_MAX_ARGUMENT_LENGTH_MAX: usize = 256;
pub const ASSISTANT_RATE_LIMIT_MAX_PER_MINUTE_MAX: usize = 10_000;
pub const ASSISTANT_RATE_LIMIT_WINDOW_SECS_MAX: u64 = 3600;

#[derive(Debug, Clone, Serialize)]
pub struct AssistantCommandCatalogItem {
    pub command: &'static str,
    pub description: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
    pub supports_argument: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssistantRuntimeConfig {
    pub enabled_commands: Vec<String>,
    pub max_argument_length: usize,
    pub rate_limit_max_per_minute: usize,
    pub rate_limit_window_seconds: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct AssistantRuntimeConfigUpdate {
    pub enabled_commands: Option<Vec<String>>,
    pub max_argument_length: Option<usize>,
    pub rate_limit_max_per_minute: Option<usize>,
    pub rate_limit_window_seconds: Option<u64>,
}

#[derive(Debug)]
struct CommandRateLimiter {
    entries: RwLock<HashMap<String, VecDeque<Instant>>>,
}

impl CommandRateLimiter {
    fn new() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
        }
    }

    fn allow(&self, key: &str, max_requests: usize, window: Duration) -> bool {
        self.allow_at(key, max_requests, window, Instant::now())
    }

    fn allow_at(&self, key: &str, max_requests: usize, window: Duration, now: Instant) -> bool {
        let Ok(mut guard) = self.entries.write() else {
            return true;
        };
        let history = guard.entry(key.to_string()).or_insert_with(VecDeque::new);
        while let Some(front) = history.front() {
            if now.duration_since(*front) >= window {
                history.pop_front();
            } else {
                break;
            }
        }
        if history.len() >= max_requests.max(1) {
            return false;
        }
        history.push_back(now);
        true
    }
}

#[derive(Debug, Deserialize)]
pub struct AssistantCommandRequest {
    pub command: String,
    pub argument: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct AssistantCommandData {
    pub command: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

fn normalize_command(command: &str) -> String {
    let trimmed = command.trim().to_ascii_lowercase();
    if trimmed.starts_with('/') {
        trimmed
    } else {
        format!("/{}", trimmed)
    }
}

pub fn normalize_assistant_command(command: &str) -> String {
    normalize_command(command)
}

fn default_enabled_commands() -> Vec<String> {
    assistant_command_catalog()
        .into_iter()
        .map(|item| item.command.to_string())
        .collect()
}

fn assistant_runtime_config_state() -> &'static RwLock<AssistantRuntimeConfig> {
    static STATE: OnceLock<RwLock<AssistantRuntimeConfig>> = OnceLock::new();
    STATE.get_or_init(|| {
        RwLock::new(AssistantRuntimeConfig {
            enabled_commands: default_enabled_commands(),
            max_argument_length: ASSISTANT_MAX_ARGUMENT_LENGTH,
            rate_limit_max_per_minute: assistant_command_rate_limit_max_per_minute(),
            rate_limit_window_seconds: ASSISTANT_RATE_LIMIT_WINDOW_SECS,
        })
    })
}

pub fn assistant_runtime_config() -> AssistantRuntimeConfig {
    match assistant_runtime_config_state().read() {
        Ok(guard) => guard.clone(),
        Err(_) => AssistantRuntimeConfig {
            enabled_commands: default_enabled_commands(),
            max_argument_length: ASSISTANT_MAX_ARGUMENT_LENGTH,
            rate_limit_max_per_minute: assistant_command_rate_limit_max_per_minute(),
            rate_limit_window_seconds: ASSISTANT_RATE_LIMIT_WINDOW_SECS,
        },
    }
}

fn apply_runtime_config_update(
    current: &AssistantRuntimeConfig,
    update: AssistantRuntimeConfigUpdate,
) -> Result<AssistantRuntimeConfig, String> {
    let mut next = current.clone();

    if let Some(raw_commands) = update.enabled_commands {
        let allowed: HashSet<String> = assistant_command_catalog()
            .into_iter()
            .map(|item| item.command.to_string())
            .collect();

        let mut normalized = Vec::new();
        let mut seen = HashSet::new();
        for command in raw_commands {
            let normalized_command = normalize_command(&command);
            if !allowed.contains(&normalized_command) {
                return Err(format!("unsupported command: {}", normalized_command));
            }
            if seen.insert(normalized_command.clone()) {
                normalized.push(normalized_command);
            }
        }

        if normalized.is_empty() {
            return Err("enabled_commands cannot be empty".to_string());
        }
        if !normalized.iter().any(|value| value == "/help") {
            return Err("/help must remain enabled".to_string());
        }
        next.enabled_commands = normalized;
    }

    if let Some(max_argument_length) = update.max_argument_length {
        if !(1..=ASSISTANT_MAX_ARGUMENT_LENGTH_MAX).contains(&max_argument_length) {
            return Err(format!(
                "max_argument_length must be in 1..={}",
                ASSISTANT_MAX_ARGUMENT_LENGTH_MAX
            ));
        }
        next.max_argument_length = max_argument_length;
    }

    if let Some(rate_limit_max_per_minute) = update.rate_limit_max_per_minute {
        if !(1..=ASSISTANT_RATE_LIMIT_MAX_PER_MINUTE_MAX).contains(&rate_limit_max_per_minute) {
            return Err(format!(
                "rate_limit_max_per_minute must be in 1..={}",
                ASSISTANT_RATE_LIMIT_MAX_PER_MINUTE_MAX
            ));
        }
        next.rate_limit_max_per_minute = rate_limit_max_per_minute;
    }

    if let Some(rate_limit_window_seconds) = update.rate_limit_window_seconds {
        if !(1..=ASSISTANT_RATE_LIMIT_WINDOW_SECS_MAX).contains(&rate_limit_window_seconds) {
            return Err(format!(
                "rate_limit_window_seconds must be in 1..={}",
                ASSISTANT_RATE_LIMIT_WINDOW_SECS_MAX
            ));
        }
        next.rate_limit_window_seconds = rate_limit_window_seconds;
    }

    Ok(next)
}

pub fn update_assistant_runtime_config(
    update: AssistantRuntimeConfigUpdate,
) -> Result<(AssistantRuntimeConfig, AssistantRuntimeConfig), String> {
    let state = assistant_runtime_config_state();
    let mut guard = state
        .write()
        .map_err(|_| "assistant runtime config is unavailable".to_string())?;
    let before = guard.clone();
    let after = apply_runtime_config_update(&before, update)?;
    *guard = after.clone();
    Ok((before, after))
}

pub fn assistant_command_catalog() -> Vec<AssistantCommandCatalogItem> {
    vec![
        AssistantCommandCatalogItem {
            command: "/help",
            description: "查看所有命令",
            action: None,
            supports_argument: false,
        },
        AssistantCommandCatalogItem {
            command: "/games",
            description: "查看当前游戏组局",
            action: None,
            supports_argument: true,
        },
        AssistantCommandCatalogItem {
            command: "/profile",
            description: "打开个人资料页",
            action: Some("open_profile"),
            supports_argument: false,
        },
        AssistantCommandCatalogItem {
            command: "/clear",
            description: "清空当前聊天记录（本地）",
            action: Some("clear_chat_local"),
            supports_argument: false,
        },
        AssistantCommandCatalogItem {
            command: "/emoji",
            description: "打开表情选择器",
            action: Some("open_emoji_picker"),
            supports_argument: false,
        },
        AssistantCommandCatalogItem {
            command: "/stickers",
            description: "打开贴纸面板",
            action: Some("open_sticker_panel"),
            supports_argument: false,
        },
    ]
}

fn is_supported_command(command: &str) -> bool {
    assistant_command_catalog()
        .iter()
        .any(|item| item.command == command)
}

pub fn is_supported_assistant_command(command: &str) -> bool {
    is_supported_command(command)
}

fn is_command_enabled(command: &str, config: &AssistantRuntimeConfig) -> bool {
    config.enabled_commands.iter().any(|item| item == command)
}

pub fn is_assistant_command_enabled(command: &str, config: &AssistantRuntimeConfig) -> bool {
    is_command_enabled(command, config)
}

fn normalize_argument(
    argument: Option<&str>,
    max_argument_length: usize,
) -> Result<Option<String>, String> {
    let Some(value) = argument else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_argument_length {
        return Err(format!(
            "argument too long, max {} characters",
            max_argument_length
        ));
    }
    Ok(Some(trimmed.to_string()))
}

pub fn normalize_assistant_argument(
    argument: Option<&str>,
    max_argument_length: usize,
) -> Result<Option<String>, String> {
    normalize_argument(argument, max_argument_length)
}

fn assistant_rate_limiter() -> &'static CommandRateLimiter {
    static LIMITER: OnceLock<CommandRateLimiter> = OnceLock::new();
    LIMITER.get_or_init(CommandRateLimiter::new)
}

pub fn allow_assistant_command_for_key(key: &str, max_requests: usize, window: Duration) -> bool {
    assistant_rate_limiter().allow(key, max_requests, window)
}

pub fn assistant_command_rate_limit_max_per_minute() -> usize {
    std::env::var(ASSISTANT_RATE_LIMIT_ENV_KEY)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(ASSISTANT_RATE_LIMIT_DEFAULT_PER_MINUTE)
}

fn help_text(config: &AssistantRuntimeConfig) -> String {
    let mut lines = vec!["可用命令：".to_string()];
    lines.extend(
        assistant_command_catalog()
            .into_iter()
            .filter(|item| is_command_enabled(item.command, config))
            .map(|item| {
                if item.supports_argument {
                    format!("{} [arg] - {}", item.command, item.description)
                } else {
                    format!("{} - {}", item.command, item.description)
                }
            }),
    );
    lines.join("\n")
}

pub fn assistant_help_text(config: &AssistantRuntimeConfig) -> String {
    help_text(config)
}

fn response_data(command: String, text: String, action: Option<&str>) -> AssistantCommandData {
    AssistantCommandData {
        command,
        text,
        action: action.map(|value| value.to_string()),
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

#[post("/api/v1/assistant/command")]
pub async fn handle_assistant_command(
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    user: AuthenticatedUser,
    body: web::Json<AssistantCommandRequest>,
) -> HttpResponse {
    let normalized_command = normalize_assistant_command(&body.command);
    let runtime_config = assistant_runtime_config();
    let rate_limit_key = format!("http:{}", user.user_id);
    if !allow_assistant_command_for_key(
        &rate_limit_key,
        runtime_config.rate_limit_max_per_minute,
        Duration::from_secs(runtime_config.rate_limit_window_seconds),
    ) {
        return HttpResponse::TooManyRequests().json(serde_json::json!({
            "code": 1000,
            "message": "assistant command rate limit exceeded",
            "error": "assistant command rate limit exceeded"
        }));
    }
    let normalized_argument = match normalize_assistant_argument(
        body.argument.as_deref(),
        runtime_config.max_argument_length,
    ) {
        Ok(value) => value,
        Err(message) => {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "code": 1001,
                "message": message,
                "error": message
            }));
        }
    };
    if !is_supported_assistant_command(&normalized_command) {
        return HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                "未知命令，输入 /help 查看帮助".to_string(),
                None,
            ),
        ));
    }
    if !is_assistant_command_enabled(&normalized_command, &runtime_config) {
        return HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(normalized_command, "该命令已被管理员禁用".to_string(), None),
        ));
    }

    match normalized_command.as_str() {
        "/help" => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                assistant_help_text(&runtime_config),
                None,
            ),
        )),
        "/games" => {
            let discovery_config = get_matchmaking_discovery_config();
            let limit = body.limit.unwrap_or(5).clamp(1, 20);
            let filter = MatchmakingFilter {
                game: normalized_argument.clone(),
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
            match messaging_service
                .search_matchmaking_with_sort(filter, pagination, sort, None)
                .await
            {
                Ok(result) => {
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
                    let text = format_games_text(normalized_argument.as_deref(), &lines);
                    HttpResponse::Ok().json(SuccessResponse::with_data(
                        "success".to_string(),
                        response_data(normalized_command, text, None),
                    ))
                }
                Err(err) => {
                    log::error!("assistant /games failed: {}", err);
                    HttpResponse::InternalServerError().json(serde_json::json!({
                        "code": 1000,
                        "message": "assistant command failed",
                        "error": "assistant command failed"
                    }))
                }
            }
        }
        "/profile" => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                "正在打开个人资料页".to_string(),
                Some("open_profile"),
            ),
        )),
        "/clear" => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                "已清空当前会话记录（仅本地）".to_string(),
                Some("clear_chat_local"),
            ),
        )),
        "/emoji" => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                "已打开表情选择器".to_string(),
                Some("open_emoji_picker"),
            ),
        )),
        "/stickers" => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            response_data(
                normalized_command,
                "已打开贴纸面板".to_string(),
                Some("open_sticker_panel"),
            ),
        )),
        _ => unreachable!("supported command already checked"),
    }
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(handle_assistant_command);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_command_adds_slash_and_trims() {
        assert_eq!(normalize_command(" help "), "/help");
        assert_eq!(normalize_command("/games"), "/games");
    }

    #[test]
    fn is_supported_command_matches_whitelist() {
        assert!(is_supported_command("/help"));
        assert!(is_supported_command("/stickers"));
        assert!(!is_supported_command("/unknown"));
    }

    #[test]
    fn normalize_argument_trims_and_limits_length() {
        assert_eq!(
            normalize_argument(Some(" 王者荣耀 "), ASSISTANT_MAX_ARGUMENT_LENGTH).unwrap(),
            Some("王者荣耀".to_string())
        );
        assert_eq!(
            normalize_argument(Some("   "), ASSISTANT_MAX_ARGUMENT_LENGTH).unwrap(),
            None
        );
        let too_long = "x".repeat(ASSISTANT_MAX_ARGUMENT_LENGTH + 1);
        assert!(normalize_argument(Some(&too_long), ASSISTANT_MAX_ARGUMENT_LENGTH).is_err());
    }

    #[test]
    fn format_games_text_handles_empty_and_keyword() {
        assert_eq!(format_games_text(None, &[]), "当前没有可加入的组局");
        let lines = vec!["1. A（B，1/5）".to_string()];
        assert_eq!(
            format_games_text(Some("王者"), &lines),
            "组局列表：王者\n1. A（B，1/5）"
        );
    }

    #[test]
    fn response_data_maps_optional_action() {
        let item = response_data(
            "/profile".to_string(),
            "ok".to_string(),
            Some("open_profile"),
        );
        assert_eq!(item.action.as_deref(), Some("open_profile"));

        let item = response_data("/help".to_string(), "ok".to_string(), None);
        assert_eq!(item.action, None);
    }

    #[test]
    fn command_rate_limiter_enforces_window_limit() {
        let limiter = CommandRateLimiter::new();
        let key = "test-user";
        let base = Instant::now();
        let window = Duration::from_secs(60);

        assert!(limiter.allow_at(key, 2, window, base));
        assert!(limiter.allow_at(key, 2, window, base + Duration::from_secs(10)));
        assert!(!limiter.allow_at(key, 2, window, base + Duration::from_secs(20)));
        assert!(limiter.allow_at(key, 2, window, base + Duration::from_secs(61)));
    }

    #[test]
    fn apply_runtime_config_update_rejects_unknown_command() {
        let current = AssistantRuntimeConfig {
            enabled_commands: default_enabled_commands(),
            max_argument_length: ASSISTANT_MAX_ARGUMENT_LENGTH,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: ASSISTANT_RATE_LIMIT_WINDOW_SECS,
        };
        let result = apply_runtime_config_update(
            &current,
            AssistantRuntimeConfigUpdate {
                enabled_commands: Some(vec!["/help".to_string(), "/unknown".to_string()]),
                ..AssistantRuntimeConfigUpdate::default()
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn apply_runtime_config_update_requires_help_command_enabled() {
        let current = AssistantRuntimeConfig {
            enabled_commands: default_enabled_commands(),
            max_argument_length: ASSISTANT_MAX_ARGUMENT_LENGTH,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: ASSISTANT_RATE_LIMIT_WINDOW_SECS,
        };
        let result = apply_runtime_config_update(
            &current,
            AssistantRuntimeConfigUpdate {
                enabled_commands: Some(vec!["/games".to_string()]),
                ..AssistantRuntimeConfigUpdate::default()
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn apply_runtime_config_update_updates_thresholds() {
        let current = AssistantRuntimeConfig {
            enabled_commands: default_enabled_commands(),
            max_argument_length: ASSISTANT_MAX_ARGUMENT_LENGTH,
            rate_limit_max_per_minute: 30,
            rate_limit_window_seconds: ASSISTANT_RATE_LIMIT_WINDOW_SECS,
        };
        let next = apply_runtime_config_update(
            &current,
            AssistantRuntimeConfigUpdate {
                max_argument_length: Some(64),
                rate_limit_max_per_minute: Some(120),
                rate_limit_window_seconds: Some(120),
                ..AssistantRuntimeConfigUpdate::default()
            },
        )
        .expect("config update should succeed");
        assert_eq!(next.max_argument_length, 64);
        assert_eq!(next.rate_limit_max_per_minute, 120);
        assert_eq!(next.rate_limit_window_seconds, 120);
    }
}
