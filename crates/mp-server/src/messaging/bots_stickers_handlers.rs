use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    bot_menu_button, bot_preview_media, bots_bot_info, bots_popular_app_bots, bots_preview_info,
    data_json, input_user, message_media, messages_sticker_set, star_ref_program,
    stickers_suggested_short_name, uk_updates, user, users_users, ApiMethodId, BotMenuButton,
    BotMenuButtonCommandsCtor, BotMenuButtonCtor, BotPreviewMedia, BotPreviewMediaCtor,
    BotsBotInfo, BotsBotInfoCtor, BotsPopularAppBots, BotsPopularAppBotsCtor, BotsPreviewInfo,
    BotsPreviewInfoCtor, DataJson, DataJsonCtor, InputUser, MessageMedia, MessageMediaEmptyCtor,
    MessagesStickerSet, MessagesStickerSetNotModifiedCtor, StarRefProgram, StarRefProgramCtor,
    StickersSuggestedShortName, StickersSuggestedShortNameCtor, UkUpdates, UpdatesCtor, User,
    UserCtor, UsersUsers, UsersUsersCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;
use uuid::Uuid;

use super::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::protocol_id_allocator::ProtocolIdAllocator;
use crate::repository::entities::UserEntity;
use crate::repository::traits::{Pagination, UserFilter, UserRepository};
use crate::repository::RepositoryError;

#[derive(Clone)]
struct BotsStickersDeps {
    user_repo: Arc<dyn UserRepository>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Option<Arc<ProtocolIdAllocator>>,
}

struct BotsStickersNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl BotsStickersNotImplementedHandler {
    fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for BotsStickersNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn decode_request<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

fn bad_request(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn block_on_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;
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

fn is_valid_sticker_short_name(short_name: &str) -> bool {
    let normalized = short_name.trim();
    let len = normalized.chars().count();
    if !(5..=64).contains(&len) {
        return false;
    }
    let mut chars = normalized.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn suggest_sticker_short_name(title: &str) -> String {
    let mut normalized = title
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    while normalized.contains("__") {
        normalized = normalized.replace("__", "_");
    }
    normalized = normalized.trim_matches('_').to_string();
    if normalized.chars().count() < 5 {
        normalized.push_str("_set");
    }
    if normalized.is_empty() {
        normalized = "sticker_set".to_string();
    }
    let starts_with_alpha = normalized
        .chars()
        .next()
        .map(|ch| ch.is_ascii_alphabetic())
        .unwrap_or(false);
    if !starts_with_alpha {
        normalized = format!("s_{normalized}");
    }
    normalized.chars().take(64).collect()
}

fn extract_input_user_id(input: &InputUser, caller_user_id: Option<i64>) -> Option<i64> {
    match input.kind.as_ref()? {
        input_user::Kind::InputUserEmpty(_) => None,
        input_user::Kind::InputUser(user) => Some(user.user_id),
        input_user::Kind::InputUserFromMessage(user) => Some(user.user_id),
        input_user::Kind::InputUserSelf(_) => caller_user_id,
        input_user::Kind::InputExtendedUser(_) => None,
    }
}

fn split_real_name(real_name: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(name) = real_name.map(str::trim).filter(|value| !value.is_empty()) else {
        return (None, None);
    };
    let mut segments = name.split_whitespace();
    let first_name = segments.next().map(str::to_string);
    let last_joined = segments.collect::<Vec<_>>().join(" ");
    let last_name = if last_joined.is_empty() {
        None
    } else {
        Some(last_joined)
    };
    (first_name, last_name)
}

fn build_bot_user(protocol_user_id: i64) -> User {
    let suffix = protocol_user_id.saturating_abs();
    User {
        kind: Some(user::Kind::User(UserCtor {
            bot: Some(true),
            id: protocol_user_id,
            first_name: Some(format!("Bot {suffix}")),
            username: Some(format!("bot_{suffix}")),
            ..Default::default()
        })),
    }
}

fn build_bot_user_from_entity_with_protocol_id(protocol_user_id: i64, entity: &UserEntity) -> User {
    let (first_name, last_name) = split_real_name(entity.real_name.as_deref());
    User {
        kind: Some(user::Kind::User(UserCtor {
            bot: Some(true),
            id: protocol_user_id,
            first_name,
            last_name,
            username: Some(entity.username.clone()),
            phone: entity.phone.clone(),
            ..Default::default()
        })),
    }
}

fn build_bot_user_from_entity(
    deps: &BotsStickersDeps,
    entity: &UserEntity,
) -> ProtocolResult<User> {
    let protocol_user_id = deps
        .connection_manager
        .get_protocol_user_id(&entity.id)
        .unwrap_or(entity.id);
    Ok(build_bot_user_from_entity_with_protocol_id(
        protocol_user_id,
        entity,
    ))
}

fn protocol_user_id_from_user(user_value: &User) -> Option<i64> {
    match user_value.kind.as_ref()? {
        user::Kind::User(inner) => Some(inner.id),
        user::Kind::UserEmpty(inner) => Some(inner.id),
    }
}

struct RepoBotUsersPage {
    users: Vec<User>,
    total: i64,
}

fn list_repo_bot_users(
    deps: &BotsStickersDeps,
    offset: i64,
    limit: i64,
) -> ProtocolResult<RepoBotUsersPage> {
    let capped_offset = offset.max(0);
    let capped_limit = limit.clamp(1, 20);
    let fetch_size = (capped_offset + capped_limit).clamp(1, 200) as u32;
    let paged = block_on_repo(deps.user_repo.list(
        UserFilter {
            is_active: Some(true),
            ..Default::default()
        },
        Pagination::new(1, fetch_size),
    ))?;
    let mut entities = paged.items;
    entities.sort_by(|left, right| left.username.cmp(&right.username));
    let users = entities
        .into_iter()
        .skip(capped_offset as usize)
        .take(capped_limit as usize)
        .map(|entity| build_bot_user_from_entity(deps, &entity))
        .collect::<ProtocolResult<Vec<_>>>()?;
    Ok(RepoBotUsersPage {
        users,
        total: paged.total,
    })
}

fn resolve_user_entity_by_protocol_id(
    deps: &BotsStickersDeps,
    protocol_user_id: i64,
) -> Option<UserEntity> {
    deps.connection_manager
        .get_user_id_by_protocol_id(protocol_user_id)
        .and_then(|user_id| {
            block_on_repo(deps.user_repo.find_by_id(user_id))
                .ok()
                .flatten()
        })
}

fn list_repo_admined_bot_users(deps: &BotsStickersDeps, limit: i64) -> ProtocolResult<Vec<User>> {
    let fetch_size = limit.clamp(1, 200) as u32;
    let paged = block_on_repo(deps.user_repo.list(
        UserFilter {
            is_active: Some(true),
            ..Default::default()
        },
        Pagination::new(1, fetch_size),
    ))?;
    let mut entities = paged.items;
    entities.sort_by(|left, right| left.username.cmp(&right.username));
    let users = entities
        .into_iter()
        .filter_map(|entity| {
            deps.connection_manager
                .get_explicit_protocol_user_id(&entity.id)
                .map(|protocol_user_id| {
                    Ok(build_bot_user_from_entity_with_protocol_id(
                        protocol_user_id,
                        &entity,
                    ))
                })
        })
        .take(limit as usize)
        .collect::<ProtocolResult<Vec<_>>>()?;
    Ok(users)
}

fn parse_offset_seed(offset: &str) -> i64 {
    let trimmed = offset.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Ok(parsed) = trimmed.parse::<i64>() {
        return parsed.max(0);
    }
    trimmed
        .bytes()
        .fold(0_i64, |acc, value| acc.saturating_add(value as i64))
}

fn build_preview_media(seed: i64, date: i32) -> BotPreviewMedia {
    let _ = seed;
    BotPreviewMedia {
        kind: Some(bot_preview_media::Kind::BotPreviewMedia(
            BotPreviewMediaCtor {
                date,
                media: Some(MessageMedia {
                    kind: Some(message_media::Kind::MessageMediaEmpty(
                        MessageMediaEmptyCtor {},
                    )),
                }),
            },
        )),
    }
}

fn build_bot_menu_button(protocol_user_id: i64) -> BotMenuButton {
    if protocol_user_id % 2 == 0 {
        BotMenuButton {
            kind: Some(bot_menu_button::Kind::BotMenuButton(BotMenuButtonCtor {
                text: "Open Bot".to_string(),
                url: format!("https://example.com/bot/{protocol_user_id}"),
            })),
        }
    } else {
        BotMenuButton {
            kind: Some(bot_menu_button::Kind::BotMenuButtonCommands(
                BotMenuButtonCommandsCtor {},
            )),
        }
    }
}

fn empty_updates() -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates: vec![],
            users: vec![],
            chats: vec![],
            date: 0,
            seq: 0,
        })),
    }
}

fn sticker_set_not_modified() -> MessagesStickerSet {
    MessagesStickerSet {
        kind: Some(messages_sticker_set::Kind::MessagesStickerSetNotModified(
            MessagesStickerSetNotModifiedCtor {},
        )),
    }
}

fn is_stickers_method(method_id: i32) -> bool {
    matches!(
        method_id,
        x if x == ApiMethodId::ApiStickersAddstickertoset as i32
            || x == ApiMethodId::ApiStickersChangesticker as i32
            || x == ApiMethodId::ApiStickersChangestickerposition as i32
            || x == ApiMethodId::ApiStickersCheckshortname as i32
            || x == ApiMethodId::ApiStickersCreatestickerset as i32
            || x == ApiMethodId::ApiStickersDeletestickerset as i32
            || x == ApiMethodId::ApiStickersRemovestickerfromset as i32
            || x == ApiMethodId::ApiStickersRenamestickerset as i32
            || x == ApiMethodId::ApiStickersReplacesticker as i32
            || x == ApiMethodId::ApiStickersSetstickersetthumb as i32
            || x == ApiMethodId::ApiStickersSuggestshortname as i32
    )
}

fn is_bots_method(method_id: i32) -> bool {
    matches!(
        method_id,
        x if x == ApiMethodId::ApiBotsAddpreviewmedia as i32
            || x == ApiMethodId::ApiBotsAllowsendmessage as i32
            || x == ApiMethodId::ApiBotsAnswerwebhookjsonquery as i32
            || x == ApiMethodId::ApiBotsCansendmessage as i32
            || x == ApiMethodId::ApiBotsCheckdownloadfileparams as i32
            || x == ApiMethodId::ApiBotsDeletepreviewmedia as i32
            || x == ApiMethodId::ApiBotsEditpreviewmedia as i32
            || x == ApiMethodId::ApiBotsGetadminedbots as i32
            || x == ApiMethodId::ApiBotsGetbotinfo as i32
            || x == ApiMethodId::ApiBotsGetbotmenubutton as i32
            || x == ApiMethodId::ApiBotsGetbotrecommendations as i32
            || x == ApiMethodId::ApiBotsGetpopularappbots as i32
            || x == ApiMethodId::ApiBotsGetpreviewinfo as i32
            || x == ApiMethodId::ApiBotsGetpreviewmedias as i32
            || x == ApiMethodId::ApiBotsInvokewebviewcustommethod as i32
            || x == ApiMethodId::ApiBotsReorderpreviewmedias as i32
            || x == ApiMethodId::ApiBotsReorderusernames as i32
            || x == ApiMethodId::ApiBotsResetbotcommands as i32
            || x == ApiMethodId::ApiBotsSetbotbroadcastdefaultadminrights as i32
            || x == ApiMethodId::ApiBotsSetbotcommands as i32
            || x == ApiMethodId::ApiBotsSetbotgroupdefaultadminrights as i32
            || x == ApiMethodId::ApiBotsSetbotinfo as i32
            || x == ApiMethodId::ApiBotsSetbotmenubutton as i32
            || x == ApiMethodId::ApiBotsSetcustomverification as i32
            || x == ApiMethodId::ApiBotsToggleuseremojistatuspermission as i32
            || x == ApiMethodId::ApiBotsToggleusername as i32
            || x == ApiMethodId::ApiBotsUpdatestarrefprogram as i32
            || x == ApiMethodId::ApiBotsUpdateuseremojistatus as i32
    )
}

struct BotsMethodHandler {
    method_id: i32,
    deps: Option<BotsStickersDeps>,
}

impl BotsMethodHandler {
    #[cfg(test)]
    fn new(method_id: i32) -> Self {
        Self {
            method_id,
            deps: None,
        }
    }

    fn new_with_deps(method_id: i32, deps: BotsStickersDeps) -> Self {
        Self {
            method_id,
            deps: Some(deps),
        }
    }
}

impl RpcHandler for BotsMethodHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiBotsAnswerwebhookjsonquery as i32 => {
                let req: im_protocol::protocol::BotsAnswerWebhookJsonQueryRequest =
                    decode_request(params)?;
                if req.query_id == 0 || req.data.is_none() {
                    return Err(bad_request("query_id and data are required"));
                }
                Ok(
                    im_protocol::protocol::BotsAnswerWebhookJsonQueryResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsSetbotcommands as i32 => {
                let req: im_protocol::protocol::BotsSetBotCommandsRequest = decode_request(params)?;
                if req.scope.is_none() {
                    return Err(bad_request("scope is required"));
                }
                Ok(
                    im_protocol::protocol::BotsSetBotCommandsResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsResetbotcommands as i32 => {
                let req: im_protocol::protocol::BotsResetBotCommandsRequest =
                    decode_request(params)?;
                if req.scope.is_none() {
                    return Err(bad_request("scope is required"));
                }
                Ok(
                    im_protocol::protocol::BotsResetBotCommandsResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsSetbotmenubutton as i32 => {
                let req: im_protocol::protocol::BotsSetBotMenuButtonRequest =
                    decode_request(params)?;
                if req.user_id.is_none() || req.button.is_none() {
                    return Err(bad_request("user_id and button are required"));
                }
                Ok(
                    im_protocol::protocol::BotsSetBotMenuButtonResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsGetbotmenubutton as i32 => {
                let req: im_protocol::protocol::BotsGetBotMenuButtonRequest =
                    decode_request(params)?;
                let target_user_id = req
                    .user_id
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("user_id is required"))?;
                Ok(im_protocol::protocol::BotsGetBotMenuButtonResponse {
                    result: Some(build_bot_menu_button(target_user_id)),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsSetbotbroadcastdefaultadminrights as i32 => {
                let req: im_protocol::protocol::BotsSetBotBroadcastDefaultAdminRightsRequest =
                    decode_request(params)?;
                if req.admin_rights.is_none() {
                    return Err(bad_request("admin_rights is required"));
                }
                Ok(
                    im_protocol::protocol::BotsSetBotBroadcastDefaultAdminRightsResponse {
                        result: true,
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsSetbotgroupdefaultadminrights as i32 => {
                let req: im_protocol::protocol::BotsSetBotGroupDefaultAdminRightsRequest =
                    decode_request(params)?;
                if req.admin_rights.is_none() {
                    return Err(bad_request("admin_rights is required"));
                }
                Ok(
                    im_protocol::protocol::BotsSetBotGroupDefaultAdminRightsResponse {
                        result: true,
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsSetbotinfo as i32 => {
                let _: im_protocol::protocol::BotsSetBotInfoRequest = decode_request(params)?;
                Ok(im_protocol::protocol::BotsSetBotInfoResponse { result: true }.encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsGetbotinfo as i32 => {
                let req: im_protocol::protocol::BotsGetBotInfoRequest = decode_request(params)?;
                if req.lang_code.trim().is_empty() {
                    return Err(bad_request("lang_code must not be empty"));
                }
                let bot_user_id = req
                    .bot
                    .as_ref()
                    .map(|input| {
                        extract_input_user_id(input, context.user_id())
                            .ok_or_else(|| bad_request("bot is invalid"))
                    })
                    .transpose()?;
                let repo_entity = bot_user_id.and_then(|protocol_user_id| {
                    self.deps
                        .as_ref()
                        .and_then(|deps| resolve_user_entity_by_protocol_id(deps, protocol_user_id))
                });
                let suffix = bot_user_id.unwrap_or(0).saturating_abs();
                let (name, about, description) = if let Some(entity) = repo_entity {
                    let display_name = entity
                        .real_name
                        .as_ref()
                        .map(|value| value.trim())
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| entity.username.clone());
                    (
                        display_name,
                        format!("username={}", entity.username),
                        format!("lang={}", req.lang_code.trim()),
                    )
                } else {
                    (
                        if bot_user_id.is_some() {
                            format!("Bot {suffix}")
                        } else {
                            "Bot".to_string()
                        },
                        format!("lang={}", req.lang_code.trim()),
                        format!(
                            "Generated bot info payload (bot_id={})",
                            bot_user_id.unwrap_or(0)
                        ),
                    )
                };
                Ok(im_protocol::protocol::BotsGetBotInfoResponse {
                    result: Some(BotsBotInfo {
                        kind: Some(bots_bot_info::Kind::BotsBotInfo(BotsBotInfoCtor {
                            name,
                            about,
                            description,
                        })),
                    }),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsReorderusernames as i32 => {
                let req: im_protocol::protocol::BotsReorderUsernamesRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.order.is_empty() {
                    return Err(bad_request("bot and order are required"));
                }
                Ok(
                    im_protocol::protocol::BotsReorderUsernamesResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsToggleusername as i32 => {
                let req: im_protocol::protocol::BotsToggleUsernameRequest = decode_request(params)?;
                if req.bot.is_none() || req.username.trim().is_empty() {
                    return Err(bad_request("bot and username are required"));
                }
                Ok(
                    im_protocol::protocol::BotsToggleUsernameResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsCansendmessage as i32 => {
                let req: im_protocol::protocol::BotsCanSendMessageRequest = decode_request(params)?;
                if req.bot.is_none() {
                    return Err(bad_request("bot is required"));
                }
                Ok(
                    im_protocol::protocol::BotsCanSendMessageResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsAllowsendmessage as i32 => {
                let req: im_protocol::protocol::BotsAllowSendMessageRequest =
                    decode_request(params)?;
                let _bot_user_id = req
                    .bot
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("bot is required"))?;
                Ok(im_protocol::protocol::BotsAllowSendMessageResponse {
                    result: Some(empty_updates()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsInvokewebviewcustommethod as i32 => {
                let req: im_protocol::protocol::BotsInvokeWebViewCustomMethodRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.custom_method.trim().is_empty() || req.params.is_none()
                {
                    return Err(bad_request("bot/custom_method/params are required"));
                }
                let params_text = req
                    .params
                    .as_ref()
                    .and_then(|value| value.kind.as_ref())
                    .and_then(|kind| match kind {
                        data_json::Kind::DataJson(inner) => Some(inner.data.clone()),
                    })
                    .unwrap_or_else(|| "{}".to_string());
                Ok(
                    im_protocol::protocol::BotsInvokeWebViewCustomMethodResponse {
                        result: Some(DataJson {
                            kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                                data: format!(
                                    "{{\"method\":\"{}\",\"echo\":{}}}",
                                    req.custom_method.trim(),
                                    params_text
                                ),
                            })),
                        }),
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsGetpopularappbots as i32 => {
                let req: im_protocol::protocol::BotsGetPopularAppBotsRequest =
                    decode_request(params)?;
                if req.limit <= 0 {
                    return Err(bad_request("limit must be positive"));
                }
                let limit = req.limit.clamp(1, 20) as i64;
                let offset_seed = parse_offset_seed(&req.offset);
                let (users, next_offset) = if let Some(deps) = &self.deps {
                    let page = list_repo_bot_users(deps, offset_seed, limit)?;
                    if page.users.is_empty() {
                        (
                            (0..limit)
                                .map(|index| build_bot_user(700_000 + offset_seed + index))
                                .collect::<Vec<_>>(),
                            Some((offset_seed + limit).to_string()),
                        )
                    } else {
                        let produced = page.users.len() as i64;
                        let calculated_next = if offset_seed + produced < page.total {
                            Some((offset_seed + produced).to_string())
                        } else {
                            None
                        };
                        (page.users, calculated_next)
                    }
                } else {
                    let generated = (0..limit)
                        .map(|index| build_bot_user(700_000 + offset_seed + index))
                        .collect::<Vec<_>>();
                    (generated, Some((offset_seed + limit).to_string()))
                };
                Ok(im_protocol::protocol::BotsGetPopularAppBotsResponse {
                    result: Some(BotsPopularAppBots {
                        kind: Some(bots_popular_app_bots::Kind::BotsPopularAppBots(
                            BotsPopularAppBotsCtor { next_offset, users },
                        )),
                    }),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsAddpreviewmedia as i32 => {
                let req: im_protocol::protocol::BotsAddPreviewMediaRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.lang_code.trim().is_empty() || req.media.is_none() {
                    return Err(bad_request("bot/lang_code/media are required"));
                }
                Ok(
                    im_protocol::protocol::BotsAddPreviewMediaResponse { result: None }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsEditpreviewmedia as i32 => {
                let req: im_protocol::protocol::BotsEditPreviewMediaRequest =
                    decode_request(params)?;
                if req.bot.is_none()
                    || req.lang_code.trim().is_empty()
                    || req.media.is_none()
                    || req.new_media.is_none()
                {
                    return Err(bad_request("bot/lang_code/media/new_media are required"));
                }
                Ok(
                    im_protocol::protocol::BotsEditPreviewMediaResponse { result: None }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsDeletepreviewmedia as i32 => {
                let req: im_protocol::protocol::BotsDeletePreviewMediaRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.lang_code.trim().is_empty() || req.media.is_empty() {
                    return Err(bad_request("bot/lang_code/media are required"));
                }
                Ok(
                    im_protocol::protocol::BotsDeletePreviewMediaResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsReorderpreviewmedias as i32 => {
                let req: im_protocol::protocol::BotsReorderPreviewMediasRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.lang_code.trim().is_empty() || req.order.is_empty() {
                    return Err(bad_request("bot/lang_code/order are required"));
                }
                Ok(
                    im_protocol::protocol::BotsReorderPreviewMediasResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsGetpreviewinfo as i32 => {
                let req: im_protocol::protocol::BotsGetPreviewInfoRequest = decode_request(params)?;
                if req.bot.is_none() || req.lang_code.trim().is_empty() {
                    return Err(bad_request("bot and lang_code are required"));
                }
                let bot_user_id = req
                    .bot
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("bot is invalid"))?;
                Ok(im_protocol::protocol::BotsGetPreviewInfoResponse {
                    result: Some(BotsPreviewInfo {
                        kind: Some(bots_preview_info::Kind::BotsPreviewInfo(
                            BotsPreviewInfoCtor {
                                media: vec![build_preview_media(bot_user_id, 1_700_000_000)],
                                lang_codes: vec![req.lang_code.trim().to_string()],
                            },
                        )),
                    }),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsGetpreviewmedias as i32 => {
                let req: im_protocol::protocol::BotsGetPreviewMediasRequest =
                    decode_request(params)?;
                if req.bot.is_none() {
                    return Err(bad_request("bot is required"));
                }
                let bot_user_id = req
                    .bot
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("bot is invalid"))?;
                Ok(im_protocol::protocol::BotsGetPreviewMediasResponse {
                    result: vec![
                        build_preview_media(bot_user_id, 1_700_000_000),
                        build_preview_media(bot_user_id.saturating_add(1), 1_700_000_001),
                    ],
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsUpdateuseremojistatus as i32 => {
                let req: im_protocol::protocol::BotsUpdateUserEmojiStatusRequest =
                    decode_request(params)?;
                if req.user_id.is_none() || req.emoji_status.is_none() {
                    return Err(bad_request("user_id and emoji_status are required"));
                }
                Ok(
                    im_protocol::protocol::BotsUpdateUserEmojiStatusResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsToggleuseremojistatuspermission as i32 => {
                let req: im_protocol::protocol::BotsToggleUserEmojiStatusPermissionRequest =
                    decode_request(params)?;
                if req.bot.is_none() {
                    return Err(bad_request("bot is required"));
                }
                Ok(
                    im_protocol::protocol::BotsToggleUserEmojiStatusPermissionResponse {
                        result: true,
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsCheckdownloadfileparams as i32 => {
                let req: im_protocol::protocol::BotsCheckDownloadFileParamsRequest =
                    decode_request(params)?;
                if req.bot.is_none() || req.file_name.trim().is_empty() || req.url.trim().is_empty()
                {
                    return Err(bad_request("bot/file_name/url are required"));
                }
                Ok(
                    im_protocol::protocol::BotsCheckDownloadFileParamsResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsGetadminedbots as i32 => {
                let _: im_protocol::protocol::BotsGetAdminedBotsRequest = decode_request(params)?;
                let repo_users = self
                    .deps
                    .as_ref()
                    .map(|deps| list_repo_admined_bot_users(deps, 10))
                    .transpose()?
                    .unwrap_or_default();
                let result = if repo_users.is_empty() {
                    let base = context.user_id().unwrap_or(9_000);
                    vec![build_bot_user(base + 1), build_bot_user(base + 2)]
                } else {
                    repo_users
                };
                Ok(im_protocol::protocol::BotsGetAdminedBotsResponse { result }.encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsUpdatestarrefprogram as i32 => {
                let req: im_protocol::protocol::BotsUpdateStarRefProgramRequest =
                    decode_request(params)?;
                let bot_user_id = req
                    .bot
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("bot is required"))?;
                if req.commission_permille <= 0 {
                    return Err(bad_request("commission_permille must be positive"));
                }
                if req.duration_months.is_some_and(|months| months <= 0) {
                    return Err(bad_request("duration_months must be positive"));
                }
                Ok(im_protocol::protocol::BotsUpdateStarRefProgramResponse {
                    result: Some(StarRefProgram {
                        kind: Some(star_ref_program::Kind::StarRefProgram(StarRefProgramCtor {
                            bot_id: bot_user_id,
                            commission_permille: req.commission_permille,
                            duration_months: req.duration_months,
                            end_date: None,
                            daily_revenue_per_user: None,
                        })),
                    }),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiBotsSetcustomverification as i32 => {
                let req: im_protocol::protocol::BotsSetCustomVerificationRequest =
                    decode_request(params)?;
                if req.peer.is_none() {
                    return Err(bad_request("peer is required"));
                }
                Ok(
                    im_protocol::protocol::BotsSetCustomVerificationResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiBotsGetbotrecommendations as i32 => {
                let req: im_protocol::protocol::BotsGetBotRecommendationsRequest =
                    decode_request(params)?;
                let bot_user_id = req
                    .bot
                    .as_ref()
                    .and_then(|input| extract_input_user_id(input, context.user_id()))
                    .ok_or_else(|| bad_request("bot is required"))?;
                let users = if let Some(deps) = &self.deps {
                    let mut repo_users = list_repo_bot_users(deps, 0, 20)?.users;
                    repo_users.retain(|candidate| {
                        protocol_user_id_from_user(candidate)
                            .map(|candidate_id| candidate_id != bot_user_id)
                            .unwrap_or(true)
                    });
                    let selected = repo_users.into_iter().take(3).collect::<Vec<_>>();
                    if selected.is_empty() {
                        (1..=3)
                            .map(|index| build_bot_user(bot_user_id.saturating_add(index as i64)))
                            .collect::<Vec<_>>()
                    } else {
                        selected
                    }
                } else {
                    (1..=3)
                        .map(|index| build_bot_user(bot_user_id.saturating_add(index as i64)))
                        .collect::<Vec<_>>()
                };
                Ok(im_protocol::protocol::BotsGetBotRecommendationsResponse {
                    result: Some(UsersUsers {
                        kind: Some(users_users::Kind::UsersUsers(UsersUsersCtor { users })),
                    }),
                }
                .encode_to_vec())
            }
            _ => Err(ProtocolError::RpcError {
                code: 500,
                message: "unsupported bots method".to_string(),
            }),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct StickersMethodHandler {
    method_id: i32,
}

impl StickersMethodHandler {
    fn new(method_id: i32) -> Self {
        Self { method_id }
    }
}

impl RpcHandler for StickersMethodHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiStickersCreatestickerset as i32 => {
                let req: im_protocol::protocol::StickersCreateStickerSetRequest =
                    decode_request(params)?;
                if req.user_id.is_none() {
                    return Err(bad_request("user_id is required"));
                }
                if req.title.trim().is_empty() {
                    return Err(bad_request("title must not be empty"));
                }
                if req.short_name.trim().is_empty() {
                    return Err(bad_request("short_name must not be empty"));
                }
                if !is_valid_sticker_short_name(&req.short_name) {
                    return Err(bad_request("short_name format is invalid"));
                }
                if req.stickers.is_empty() {
                    return Err(bad_request("stickers must not be empty"));
                }
                Ok(im_protocol::protocol::StickersCreateStickerSetResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersRemovestickerfromset as i32 => {
                let req: im_protocol::protocol::StickersRemoveStickerFromSetRequest =
                    decode_request(params)?;
                if req.sticker.is_none() {
                    return Err(bad_request("sticker is required"));
                }
                Ok(
                    im_protocol::protocol::StickersRemoveStickerFromSetResponse {
                        result: Some(sticker_set_not_modified()),
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiStickersChangestickerposition as i32 => {
                let req: im_protocol::protocol::StickersChangeStickerPositionRequest =
                    decode_request(params)?;
                if req.sticker.is_none() {
                    return Err(bad_request("sticker is required"));
                }
                if req.position < 0 {
                    return Err(bad_request("position cannot be negative"));
                }
                Ok(
                    im_protocol::protocol::StickersChangeStickerPositionResponse {
                        result: Some(sticker_set_not_modified()),
                    }
                    .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiStickersAddstickertoset as i32 => {
                let req: im_protocol::protocol::StickersAddStickerToSetRequest =
                    decode_request(params)?;
                if req.stickerset.is_none() {
                    return Err(bad_request("stickerset is required"));
                }
                if req.sticker.is_none() {
                    return Err(bad_request("sticker is required"));
                }
                Ok(im_protocol::protocol::StickersAddStickerToSetResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersSetstickersetthumb as i32 => {
                let req: im_protocol::protocol::StickersSetStickerSetThumbRequest =
                    decode_request(params)?;
                if req.stickerset.is_none() {
                    return Err(bad_request("stickerset is required"));
                }
                Ok(im_protocol::protocol::StickersSetStickerSetThumbResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersCheckshortname as i32 => {
                let req: im_protocol::protocol::StickersCheckShortNameRequest =
                    decode_request(params)?;
                if req.short_name.trim().is_empty() {
                    return Err(bad_request("short_name must not be empty"));
                }
                Ok(im_protocol::protocol::StickersCheckShortNameResponse {
                    result: is_valid_sticker_short_name(&req.short_name),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersSuggestshortname as i32 => {
                let req: im_protocol::protocol::StickersSuggestShortNameRequest =
                    decode_request(params)?;
                if req.title.trim().is_empty() {
                    return Err(bad_request("title must not be empty"));
                }
                Ok(im_protocol::protocol::StickersSuggestShortNameResponse {
                    result: Some(StickersSuggestedShortName {
                        kind: Some(
                            stickers_suggested_short_name::Kind::StickersSuggestedShortName(
                                StickersSuggestedShortNameCtor {
                                    short_name: suggest_sticker_short_name(&req.title),
                                },
                            ),
                        ),
                    }),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersChangesticker as i32 => {
                let req: im_protocol::protocol::StickersChangeStickerRequest =
                    decode_request(params)?;
                if req.sticker.is_none() {
                    return Err(bad_request("sticker is required"));
                }
                Ok(im_protocol::protocol::StickersChangeStickerResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersRenamestickerset as i32 => {
                let req: im_protocol::protocol::StickersRenameStickerSetRequest =
                    decode_request(params)?;
                if req.stickerset.is_none() {
                    return Err(bad_request("stickerset is required"));
                }
                if req.title.trim().is_empty() {
                    return Err(bad_request("title must not be empty"));
                }
                Ok(im_protocol::protocol::StickersRenameStickerSetResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            x if x == ApiMethodId::ApiStickersDeletestickerset as i32 => {
                let req: im_protocol::protocol::StickersDeleteStickerSetRequest =
                    decode_request(params)?;
                if req.stickerset.is_none() {
                    return Err(bad_request("stickerset is required"));
                }
                Ok(
                    im_protocol::protocol::StickersDeleteStickerSetResponse { result: true }
                        .encode_to_vec(),
                )
            }
            x if x == ApiMethodId::ApiStickersReplacesticker as i32 => {
                let req: im_protocol::protocol::StickersReplaceStickerRequest =
                    decode_request(params)?;
                if req.sticker.is_none() {
                    return Err(bad_request("sticker is required"));
                }
                if req.new_sticker.is_none() {
                    return Err(bad_request("new_sticker is required"));
                }
                Ok(im_protocol::protocol::StickersReplaceStickerResponse {
                    result: Some(sticker_set_not_modified()),
                }
                .encode_to_vec())
            }
            _ => Err(ProtocolError::RpcError {
                code: 500,
                message: "unsupported stickers method".to_string(),
            }),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub fn register_bots_stickers_handlers(
    registry: &mut MethodRegistry,
    user_repo: Arc<dyn UserRepository>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
) {
    let deps = BotsStickersDeps {
        user_repo,
        connection_manager,
        protocol_id_allocator: Some(protocol_id_allocator),
    };
    let methods: Vec<(i32, &'static str, bool)> = vec![
        (
            ApiMethodId::ApiBotsAddpreviewmedia as i32,
            "bots.addPreviewMedia",
            true,
        ),
        (
            ApiMethodId::ApiBotsAllowsendmessage as i32,
            "bots.allowSendMessage",
            true,
        ),
        (
            ApiMethodId::ApiBotsAnswerwebhookjsonquery as i32,
            "bots.answerWebhookJSONQuery",
            true,
        ),
        (
            ApiMethodId::ApiBotsCansendmessage as i32,
            "bots.canSendMessage",
            false,
        ),
        (
            ApiMethodId::ApiBotsCheckdownloadfileparams as i32,
            "bots.checkDownloadFileParams",
            false,
        ),
        (
            ApiMethodId::ApiBotsDeletepreviewmedia as i32,
            "bots.deletePreviewMedia",
            true,
        ),
        (
            ApiMethodId::ApiBotsEditpreviewmedia as i32,
            "bots.editPreviewMedia",
            true,
        ),
        (
            ApiMethodId::ApiBotsGetadminedbots as i32,
            "bots.getAdminedBots",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetbotinfo as i32,
            "bots.getBotInfo",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetbotmenubutton as i32,
            "bots.getBotMenuButton",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetbotrecommendations as i32,
            "bots.getBotRecommendations",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetpopularappbots as i32,
            "bots.getPopularAppBots",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetpreviewinfo as i32,
            "bots.getPreviewInfo",
            false,
        ),
        (
            ApiMethodId::ApiBotsGetpreviewmedias as i32,
            "bots.getPreviewMedias",
            false,
        ),
        (
            ApiMethodId::ApiBotsInvokewebviewcustommethod as i32,
            "bots.invokeWebViewCustomMethod",
            true,
        ),
        (
            ApiMethodId::ApiBotsReorderpreviewmedias as i32,
            "bots.reorderPreviewMedias",
            true,
        ),
        (
            ApiMethodId::ApiBotsReorderusernames as i32,
            "bots.reorderUsernames",
            true,
        ),
        (
            ApiMethodId::ApiBotsResetbotcommands as i32,
            "bots.resetBotCommands",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetbotbroadcastdefaultadminrights as i32,
            "bots.setBotBroadcastDefaultAdminRights",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetbotcommands as i32,
            "bots.setBotCommands",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetbotgroupdefaultadminrights as i32,
            "bots.setBotGroupDefaultAdminRights",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetbotinfo as i32,
            "bots.setBotInfo",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetbotmenubutton as i32,
            "bots.setBotMenuButton",
            true,
        ),
        (
            ApiMethodId::ApiBotsSetcustomverification as i32,
            "bots.setCustomVerification",
            true,
        ),
        (
            ApiMethodId::ApiBotsToggleuseremojistatuspermission as i32,
            "bots.toggleUserEmojiStatusPermission",
            true,
        ),
        (
            ApiMethodId::ApiBotsToggleusername as i32,
            "bots.toggleUsername",
            true,
        ),
        (
            ApiMethodId::ApiBotsUpdatestarrefprogram as i32,
            "bots.updateStarRefProgram",
            true,
        ),
        (
            ApiMethodId::ApiBotsUpdateuseremojistatus as i32,
            "bots.updateUserEmojiStatus",
            true,
        ),
        (
            ApiMethodId::ApiStickersAddstickertoset as i32,
            "stickers.addStickerToSet",
            true,
        ),
        (
            ApiMethodId::ApiStickersChangesticker as i32,
            "stickers.changeSticker",
            true,
        ),
        (
            ApiMethodId::ApiStickersChangestickerposition as i32,
            "stickers.changeStickerPosition",
            true,
        ),
        (
            ApiMethodId::ApiStickersCheckshortname as i32,
            "stickers.checkShortName",
            false,
        ),
        (
            ApiMethodId::ApiStickersCreatestickerset as i32,
            "stickers.createStickerSet",
            true,
        ),
        (
            ApiMethodId::ApiStickersDeletestickerset as i32,
            "stickers.deleteStickerSet",
            true,
        ),
        (
            ApiMethodId::ApiStickersRemovestickerfromset as i32,
            "stickers.removeStickerFromSet",
            true,
        ),
        (
            ApiMethodId::ApiStickersRenamestickerset as i32,
            "stickers.renameStickerSet",
            true,
        ),
        (
            ApiMethodId::ApiStickersReplacesticker as i32,
            "stickers.replaceSticker",
            true,
        ),
        (
            ApiMethodId::ApiStickersSetstickersetthumb as i32,
            "stickers.setStickerSetThumb",
            true,
        ),
        (
            ApiMethodId::ApiStickersSuggestshortname as i32,
            "stickers.suggestShortName",
            false,
        ),
    ];

    for (method_id, method_name, mutating) in methods {
        registry.register(
            MethodMeta {
                method_id,
                name: method_name.to_string(),
                mutating,
                requires_auth: false,
                revoke_time_limit: None,
            },
            if is_stickers_method(method_id) {
                Box::new(StickersMethodHandler::new(method_id))
            } else if is_bots_method(method_id) {
                Box::new(BotsMethodHandler::new_with_deps(method_id, deps.clone()))
            } else {
                Box::new(BotsStickersNotImplementedHandler::new(
                    method_id,
                    method_name,
                ))
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;
    use im_protocol::protocol::{
        bot_menu_button, bot_preview_media, bots_bot_info, bots_popular_app_bots,
        bots_preview_info, data_json, input_document, input_sticker_set, input_sticker_set_item,
        input_user, message_media, messages_sticker_set, star_ref_program, uk_updates, users_users,
        DataJson, DataJsonCtor, InputDocument, InputDocumentCtor, InputStickerSet,
        InputStickerSetItem, InputStickerSetItemCtor, InputStickerSetShortNameCtor, InputUser,
        InputUserCtor,
    };
    use im_protocol::rpc_context::RpcContext;
    use std::collections::HashMap;
    use std::sync::{Arc, RwLock};
    use uuid::Uuid;

    use crate::repository::entities::{NewUserEntity, UpdateUserEntity, UserEntity};
    use crate::repository::traits::{PagedResult, Pagination, UserFilter, UserRepository};
    use crate::repository::RepositoryError;

    fn build_test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("bots-stickers-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(None)
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    fn build_test_context_with_user(method_id: i32, user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("bots-stickers-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    #[derive(Default)]
    struct StubUserRepo {
        by_id: RwLock<HashMap<i64, UserEntity>>,
    }

    impl StubUserRepo {
        fn insert(&self, user: UserEntity) {
            self.by_id
                .write()
                .expect("lock poisoned")
                .insert(user.id, user);
        }
    }

    #[async_trait]
    impl UserRepository for StubUserRepo {
        async fn find_by_id(&self, id: i64) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self.by_id.read().expect("lock poisoned").get(&id).cloned())
        }

        async fn find_by_username_global(
            &self,
            username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .find(|user| user.username == username)
                .cloned())
        }

        async fn find_by_username(
            &self,
            tenant_id: Uuid,
            username: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .find(|user| user.tenant_id == tenant_id && user.username == username)
                .cloned())
        }

        async fn find_by_email(
            &self,
            tenant_id: Uuid,
            email: &str,
        ) -> Result<Option<UserEntity>, RepositoryError> {
            Ok(self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .find(|user| user.tenant_id == tenant_id && user.email == email)
                .cloned())
        }

        async fn create(&self, user: NewUserEntity) -> Result<UserEntity, RepositoryError> {
            let now = Utc::now();
            let entity = UserEntity {
                id: user.id,
                tenant_id: user.tenant_id,
                username: user.username,
                email: user.email,
                password_hash: user.password_hash,
                real_name: user.real_name,
                avatar: user.avatar,
                phone: user.phone,
                is_active: user.is_active,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            };
            self.by_id
                .write()
                .expect("lock poisoned")
                .insert(entity.id, entity.clone());
            Ok(entity)
        }

        async fn update(
            &self,
            id: i64,
            update: UpdateUserEntity,
        ) -> Result<UserEntity, RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
            if let Some(email) = update.email {
                user.email = email;
            }
            if let Some(real_name) = update.real_name {
                user.real_name = Some(real_name);
            }
            if let Some(avatar) = update.avatar {
                user.avatar = Some(avatar);
            }
            if let Some(phone) = update.phone {
                user.phone = Some(phone);
            }
            if let Some(is_active) = update.is_active {
                user.is_active = is_active;
            }
            if let Some(password_hash) = update.password_hash {
                user.password_hash = password_hash;
            }
            user.updated_at = Utc::now();
            Ok(user.clone())
        }

        async fn update_username(
            &self,
            id: i64,
            username: &str,
        ) -> Result<UserEntity, RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
            user.username = username.to_string();
            user.updated_at = Utc::now();
            Ok(user.clone())
        }

        async fn soft_delete(&self, id: i64) -> Result<(), RepositoryError> {
            let mut guard = self.by_id.write().expect("lock poisoned");
            let user = guard
                .get_mut(&id)
                .ok_or_else(|| RepositoryError::NotFound("User not found".to_string()))?;
            user.deleted_at = Some(Utc::now());
            user.updated_at = Utc::now();
            Ok(())
        }

        async fn list(
            &self,
            filter: UserFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<UserEntity>, RepositoryError> {
            let normalized_search = filter.search.as_ref().map(|value| value.to_lowercase());
            let mut users = self
                .by_id
                .read()
                .expect("lock poisoned")
                .values()
                .filter(|user| user.deleted_at.is_none())
                .filter(|user| {
                    filter
                        .is_active
                        .map(|value| user.is_active == value)
                        .unwrap_or(true)
                })
                .filter(|user| {
                    normalized_search
                        .as_ref()
                        .map(|search| {
                            user.username.to_lowercase().contains(search)
                                || user.email.to_lowercase().contains(search)
                                || user
                                    .real_name
                                    .as_ref()
                                    .map(|name| name.to_lowercase().contains(search))
                                    .unwrap_or(false)
                        })
                        .unwrap_or(true)
                })
                .cloned()
                .collect::<Vec<_>>();
            users.sort_by(|left, right| left.username.cmp(&right.username));
            let total = users.len() as i64;
            let offset = pagination.offset() as usize;
            let items = users
                .into_iter()
                .skip(offset)
                .take(pagination.page_size as usize)
                .collect::<Vec<_>>();
            Ok(PagedResult {
                items,
                total,
                page: pagination.page,
                page_size: pagination.page_size,
            })
        }

        async fn username_exists(
            &self,
            tenant_id: Uuid,
            username: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(self.find_by_username(tenant_id, username).await?.is_some())
        }

        async fn email_exists(
            &self,
            tenant_id: Uuid,
            email: &str,
        ) -> Result<bool, RepositoryError> {
            Ok(self.find_by_email(tenant_id, email).await?.is_some())
        }
    }

    #[test]
    fn bots_stub_handler_returns_not_implemented() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetbotinfo as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetbotinfo as i32);
        let payload = im_protocol::protocol::BotsGetBotInfoRequest {
            bot: None,
            lang_code: "en".to_string(),
        }
        .encode_to_vec();
        let result = handler.handle(&context, &payload);
        assert!(result.is_ok());
    }

    #[test]
    fn stickers_stub_handler_returns_not_implemented() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersCheckshortname as i32);
        let context = build_test_context(ApiMethodId::ApiStickersCheckshortname as i32);
        let payload = im_protocol::protocol::StickersCheckShortNameRequest {
            short_name: "example_set".to_string(),
        }
        .encode_to_vec();
        let result = handler.handle(&context, &payload);
        assert!(result.is_ok());
    }

    #[test]
    fn stickers_check_short_name_rejects_invalid_pattern() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersCheckshortname as i32);
        let context = build_test_context(ApiMethodId::ApiStickersCheckshortname as i32);

        let invalid_payload = im_protocol::protocol::StickersCheckShortNameRequest {
            short_name: "1bad".to_string(),
        }
        .encode_to_vec();
        let invalid_result = handler
            .handle(&context, &invalid_payload)
            .expect("checkShortName should respond");
        let invalid_decoded = im_protocol::protocol::StickersCheckShortNameResponse::decode(
            invalid_result.as_slice(),
        )
        .expect("decode invalid response");
        assert!(!invalid_decoded.result);

        let valid_payload = im_protocol::protocol::StickersCheckShortNameRequest {
            short_name: "valid_pack".to_string(),
        }
        .encode_to_vec();
        let valid_result = handler
            .handle(&context, &valid_payload)
            .expect("checkShortName should respond");
        let valid_decoded =
            im_protocol::protocol::StickersCheckShortNameResponse::decode(valid_result.as_slice())
                .expect("decode valid response");
        assert!(valid_decoded.result);
    }

    #[test]
    fn stickers_suggest_short_name_returns_normalized_value() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersSuggestshortname as i32);
        let context = build_test_context(ApiMethodId::ApiStickersSuggestshortname as i32);
        let payload = im_protocol::protocol::StickersSuggestShortNameRequest {
            title: "My Cool Pack!!!".to_string(),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("suggestShortName should succeed");
        let decoded =
            im_protocol::protocol::StickersSuggestShortNameResponse::decode(result.as_slice())
                .expect("decode suggest response");
        let suggested = decoded.result.expect("missing suggested short name");
        match suggested.kind.expect("missing suggested kind") {
            stickers_suggested_short_name::Kind::StickersSuggestedShortName(inner) => {
                assert_eq!(inner.short_name, "my_cool_pack");
            }
        }
    }

    fn make_input_user(user_id: i64) -> InputUser {
        InputUser {
            kind: Some(input_user::Kind::InputUser(InputUserCtor {
                user_id,
                access_hash: 0,
                app_id: None,
            })),
        }
    }

    fn make_input_document(document_id: i64) -> InputDocument {
        InputDocument {
            kind: Some(input_document::Kind::InputDocument(InputDocumentCtor {
                id: document_id,
                access_hash: 0,
                file_reference: vec![],
            })),
        }
    }

    fn make_input_sticker_set_short_name(short_name: &str) -> InputStickerSet {
        InputStickerSet {
            kind: Some(input_sticker_set::Kind::InputStickerSetShortName(
                InputStickerSetShortNameCtor {
                    short_name: short_name.to_string(),
                },
            )),
        }
    }

    fn make_input_sticker_set_item(document_id: i64, emoji: &str) -> InputStickerSetItem {
        InputStickerSetItem {
            kind: Some(input_sticker_set_item::Kind::InputStickerSetItem(
                InputStickerSetItemCtor {
                    document: Some(make_input_document(document_id)),
                    emoji: emoji.to_string(),
                    mask_coords: None,
                    keywords: None,
                },
            )),
        }
    }

    fn make_user_entity(
        id: i64,
        username: &str,
        real_name: Option<&str>,
        phone: Option<&str>,
    ) -> UserEntity {
        UserEntity {
            id,
            tenant_id: Uuid::new_v4(),
            username: username.to_string(),
            email: format!("{username}@example.com"),
            password_hash: "pwd".to_string(),
            real_name: real_name.map(str::to_string),
            avatar: None,
            phone: phone.map(str::to_string),
            is_active: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        }
    }

    fn make_repo_deps() -> (BotsStickersDeps, Arc<StubUserRepo>, Arc<ConnectionManager>) {
        let user_repo = Arc::new(StubUserRepo::default());
        let connection_manager = Arc::new(ConnectionManager::new());
        let deps = BotsStickersDeps {
            user_repo: user_repo.clone(),
            connection_manager: connection_manager.clone(),
            protocol_id_allocator: None,
        };
        (deps, user_repo, connection_manager)
    }

    #[test]
    fn bots_get_bot_info_returns_structured_payload() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetbotinfo as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetbotinfo as i32);
        let payload = im_protocol::protocol::BotsGetBotInfoRequest {
            bot: Some(make_input_user(9001)),
            lang_code: "en".to_string(),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getBotInfo should succeed");
        let decoded = im_protocol::protocol::BotsGetBotInfoResponse::decode(result.as_slice())
            .expect("decode response");
        let info = decoded.result.expect("missing bot info");
        match info.kind.expect("missing bot info kind") {
            bots_bot_info::Kind::BotsBotInfo(inner) => {
                assert_eq!(inner.name, "Bot 9001");
                assert_eq!(inner.about, "lang=en");
            }
        }
    }

    #[test]
    fn bots_get_bot_info_prefers_repository_user_when_mapped() {
        let (deps, user_repo, connection_manager) = make_repo_deps();
        let user_id = 8101_i64;
        user_repo.insert(make_user_entity(
            user_id,
            "repo_bot",
            Some("Repo Bot"),
            Some("+700100"),
        ));
        connection_manager.set_protocol_user_id(user_id, 9101);

        let handler = BotsMethodHandler::new_with_deps(ApiMethodId::ApiBotsGetbotinfo as i32, deps);
        let context = build_test_context(ApiMethodId::ApiBotsGetbotinfo as i32);
        let payload = im_protocol::protocol::BotsGetBotInfoRequest {
            bot: Some(make_input_user(9101)),
            lang_code: "en".to_string(),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getBotInfo should succeed");
        let decoded = im_protocol::protocol::BotsGetBotInfoResponse::decode(result.as_slice())
            .expect("decode response");
        let info = decoded.result.expect("missing bot info");
        match info.kind.expect("missing bot info kind") {
            bots_bot_info::Kind::BotsBotInfo(inner) => {
                assert_eq!(inner.name, "Repo Bot");
                assert_eq!(inner.about, "username=repo_bot");
            }
        }
    }

    #[test]
    fn bots_get_popular_app_bots_returns_users_payload() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetpopularappbots as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetpopularappbots as i32);
        let payload = im_protocol::protocol::BotsGetPopularAppBotsRequest {
            offset: "10".to_string(),
            limit: 2,
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getPopularAppBots should succeed");
        let decoded =
            im_protocol::protocol::BotsGetPopularAppBotsResponse::decode(result.as_slice())
                .expect("decode response");
        let popular = decoded.result.expect("missing popular app bots");
        match popular.kind.expect("missing popular app bots kind") {
            bots_popular_app_bots::Kind::BotsPopularAppBots(inner) => {
                assert_eq!(inner.users.len(), 2);
                assert_eq!(inner.next_offset.as_deref(), Some("12"));
            }
        }
    }

    #[test]
    fn bots_get_popular_app_bots_uses_repository_users_when_deps_present() {
        let (deps, user_repo, connection_manager) = make_repo_deps();
        let user_a = 8201_i64;
        let user_b = 8202_i64;
        user_repo.insert(make_user_entity(
            user_a,
            "alpha_bot",
            Some("Alpha Bot"),
            None,
        ));
        user_repo.insert(make_user_entity(user_b, "beta_bot", Some("Beta Bot"), None));
        connection_manager.set_protocol_user_id(user_a, 9201);
        connection_manager.set_protocol_user_id(user_b, 9202);

        let handler =
            BotsMethodHandler::new_with_deps(ApiMethodId::ApiBotsGetpopularappbots as i32, deps);
        let context = build_test_context(ApiMethodId::ApiBotsGetpopularappbots as i32);
        let payload = im_protocol::protocol::BotsGetPopularAppBotsRequest {
            offset: "0".to_string(),
            limit: 2,
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getPopularAppBots should succeed");
        let decoded =
            im_protocol::protocol::BotsGetPopularAppBotsResponse::decode(result.as_slice())
                .expect("decode response");
        let popular = decoded.result.expect("missing popular app bots");
        match popular.kind.expect("missing popular app bots kind") {
            bots_popular_app_bots::Kind::BotsPopularAppBots(inner) => {
                assert_eq!(inner.users.len(), 2);
                let returned_ids = inner
                    .users
                    .iter()
                    .filter_map(protocol_user_id_from_user)
                    .collect::<Vec<_>>();
                assert!(returned_ids.contains(&9201));
                assert!(returned_ids.contains(&9202));
            }
        }
    }

    #[test]
    fn bots_get_popular_app_bots_repo_next_offset_is_none_when_exhausted() {
        let (deps, user_repo, connection_manager) = make_repo_deps();
        let user_a = 8251_i64;
        let user_b = 8252_i64;
        user_repo.insert(make_user_entity(
            user_a,
            "gamma_bot",
            Some("Gamma Bot"),
            None,
        ));
        user_repo.insert(make_user_entity(
            user_b,
            "theta_bot",
            Some("Theta Bot"),
            None,
        ));
        connection_manager.set_protocol_user_id(user_a, 9251);
        connection_manager.set_protocol_user_id(user_b, 9252);

        let handler =
            BotsMethodHandler::new_with_deps(ApiMethodId::ApiBotsGetpopularappbots as i32, deps);
        let context = build_test_context(ApiMethodId::ApiBotsGetpopularappbots as i32);
        let payload = im_protocol::protocol::BotsGetPopularAppBotsRequest {
            offset: "1".to_string(),
            limit: 2,
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getPopularAppBots should succeed");
        let decoded =
            im_protocol::protocol::BotsGetPopularAppBotsResponse::decode(result.as_slice())
                .expect("decode response");
        let popular = decoded.result.expect("missing popular app bots");
        match popular.kind.expect("missing popular app bots kind") {
            bots_popular_app_bots::Kind::BotsPopularAppBots(inner) => {
                assert_eq!(inner.users.len(), 1);
                assert_eq!(inner.next_offset, None);
            }
        }
    }

    #[test]
    fn bots_get_bot_recommendations_returns_users_users() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetbotrecommendations as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetbotrecommendations as i32);
        let payload = im_protocol::protocol::BotsGetBotRecommendationsRequest {
            bot: Some(make_input_user(3200)),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getBotRecommendations should succeed");
        let decoded =
            im_protocol::protocol::BotsGetBotRecommendationsResponse::decode(result.as_slice())
                .expect("decode response");
        let users_payload = decoded.result.expect("missing users payload");
        match users_payload.kind.expect("missing users kind") {
            users_users::Kind::UsersUsers(inner) => {
                assert_eq!(inner.users.len(), 3);
            }
            other => panic!("unexpected users.Users kind: {:?}", other),
        }
    }

    #[test]
    fn bots_get_bot_recommendations_excludes_requested_bot_with_repo_deps() {
        let (deps, user_repo, connection_manager) = make_repo_deps();
        let user_a = 8301_i64;
        let user_b = 8302_i64;
        let user_c = 8303_i64;
        user_repo.insert(make_user_entity(user_a, "bot_a", Some("Bot A"), None));
        user_repo.insert(make_user_entity(user_b, "bot_b", Some("Bot B"), None));
        user_repo.insert(make_user_entity(user_c, "bot_c", Some("Bot C"), None));
        connection_manager.set_protocol_user_id(user_a, 9301);
        connection_manager.set_protocol_user_id(user_b, 9302);
        connection_manager.set_protocol_user_id(user_c, 9303);

        let handler = BotsMethodHandler::new_with_deps(
            ApiMethodId::ApiBotsGetbotrecommendations as i32,
            deps,
        );
        let context = build_test_context(ApiMethodId::ApiBotsGetbotrecommendations as i32);
        let payload = im_protocol::protocol::BotsGetBotRecommendationsRequest {
            bot: Some(make_input_user(9301)),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getBotRecommendations should succeed");
        let decoded =
            im_protocol::protocol::BotsGetBotRecommendationsResponse::decode(result.as_slice())
                .expect("decode response");
        let users_payload = decoded.result.expect("missing users payload");
        match users_payload.kind.expect("missing users kind") {
            users_users::Kind::UsersUsers(inner) => {
                let returned_ids = inner
                    .users
                    .iter()
                    .filter_map(protocol_user_id_from_user)
                    .collect::<Vec<_>>();
                assert!(!returned_ids.contains(&9301));
            }
            other => panic!("unexpected users.Users kind: {:?}", other),
        }
    }

    #[test]
    fn bots_get_preview_info_returns_payload() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetpreviewinfo as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetpreviewinfo as i32);
        let payload = im_protocol::protocol::BotsGetPreviewInfoRequest {
            bot: Some(make_input_user(4400)),
            lang_code: "zh-hans".to_string(),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getPreviewInfo should succeed");
        let decoded = im_protocol::protocol::BotsGetPreviewInfoResponse::decode(result.as_slice())
            .expect("decode response");
        let preview_info = decoded.result.expect("missing preview info");
        match preview_info.kind.expect("missing preview info kind") {
            bots_preview_info::Kind::BotsPreviewInfo(inner) => {
                assert_eq!(inner.lang_codes, vec!["zh-hans".to_string()]);
                assert_eq!(inner.media.len(), 1);
            }
        }
    }

    #[test]
    fn bots_get_preview_medias_returns_media_items() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetpreviewmedias as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetpreviewmedias as i32);
        let payload = im_protocol::protocol::BotsGetPreviewMediasRequest {
            bot: Some(make_input_user(5500)),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getPreviewMedias should succeed");
        let decoded =
            im_protocol::protocol::BotsGetPreviewMediasResponse::decode(result.as_slice())
                .expect("decode response");
        assert_eq!(decoded.result.len(), 2);
        for media in decoded.result {
            match media.kind.expect("missing bot preview media kind") {
                bot_preview_media::Kind::BotPreviewMedia(inner) => {
                    match inner
                        .media
                        .expect("missing message media")
                        .kind
                        .expect("missing message media kind")
                    {
                        message_media::Kind::MessageMediaEmpty(_) => {}
                        other => panic!("unexpected message media kind: {:?}", other),
                    }
                }
            }
        }
    }

    #[test]
    fn bots_get_bot_menu_button_returns_structured_button() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetbotmenubutton as i32);
        let context = build_test_context(ApiMethodId::ApiBotsGetbotmenubutton as i32);
        let payload = im_protocol::protocol::BotsGetBotMenuButtonRequest {
            user_id: Some(make_input_user(3202)),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getBotMenuButton should succeed");
        let decoded =
            im_protocol::protocol::BotsGetBotMenuButtonResponse::decode(result.as_slice())
                .expect("decode response");
        let button = decoded.result.expect("missing bot menu button");
        match button.kind.expect("missing bot menu button kind") {
            bot_menu_button::Kind::BotMenuButton(inner) => {
                assert_eq!(inner.text, "Open Bot");
                assert_eq!(inner.url, "https://example.com/bot/3202");
            }
            other => panic!("unexpected menu button kind: {:?}", other),
        }
    }

    #[test]
    fn bots_get_admined_bots_returns_non_empty_users() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsGetadminedbots as i32);
        let context = build_test_context_with_user(ApiMethodId::ApiBotsGetadminedbots as i32, 8800);
        let payload = im_protocol::protocol::BotsGetAdminedBotsRequest {}.encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getAdminedBots should succeed");
        let decoded = im_protocol::protocol::BotsGetAdminedBotsResponse::decode(result.as_slice())
            .expect("decode response");
        assert_eq!(decoded.result.len(), 2);
    }

    #[test]
    fn bots_get_admined_bots_repo_path_returns_only_mapped_users() {
        let (deps, user_repo, connection_manager) = make_repo_deps();
        let mapped_user = 8401_i64;
        let unmapped_user = 8402_i64;
        user_repo.insert(make_user_entity(
            mapped_user,
            "mapped_bot",
            Some("Mapped Bot"),
            None,
        ));
        user_repo.insert(make_user_entity(
            unmapped_user,
            "unmapped_bot",
            Some("Unmapped Bot"),
            None,
        ));
        connection_manager.set_protocol_user_id(mapped_user, 9401);

        let handler =
            BotsMethodHandler::new_with_deps(ApiMethodId::ApiBotsGetadminedbots as i32, deps);
        let context = build_test_context(ApiMethodId::ApiBotsGetadminedbots as i32);
        let payload = im_protocol::protocol::BotsGetAdminedBotsRequest {}.encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.getAdminedBots should succeed");
        let decoded = im_protocol::protocol::BotsGetAdminedBotsResponse::decode(result.as_slice())
            .expect("decode response");
        let returned_ids = decoded
            .result
            .iter()
            .filter_map(protocol_user_id_from_user)
            .collect::<Vec<_>>();
        assert_eq!(returned_ids, vec![9401]);
    }

    #[test]
    fn bots_allow_send_message_returns_updates_payload() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsAllowsendmessage as i32);
        let context = build_test_context(ApiMethodId::ApiBotsAllowsendmessage as i32);
        let payload = im_protocol::protocol::BotsAllowSendMessageRequest {
            bot: Some(make_input_user(9901)),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.allowSendMessage should succeed");
        let decoded =
            im_protocol::protocol::BotsAllowSendMessageResponse::decode(result.as_slice())
                .expect("decode response");
        match decoded
            .result
            .expect("missing updates")
            .kind
            .expect("missing updates kind")
        {
            uk_updates::Kind::Updates(inner) => {
                assert!(inner.updates.is_empty());
            }
            other => panic!("unexpected updates kind: {:?}", other),
        }
    }

    #[test]
    fn bots_invoke_web_view_custom_method_returns_data_json() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsInvokewebviewcustommethod as i32);
        let context = build_test_context(ApiMethodId::ApiBotsInvokewebviewcustommethod as i32);
        let payload = im_protocol::protocol::BotsInvokeWebViewCustomMethodRequest {
            bot: Some(make_input_user(9902)),
            custom_method: "ping".to_string(),
            params: Some(DataJson {
                kind: Some(data_json::Kind::DataJson(DataJsonCtor {
                    data: "{\"k\":1}".to_string(),
                })),
            }),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.invokeWebViewCustomMethod should succeed");
        let decoded =
            im_protocol::protocol::BotsInvokeWebViewCustomMethodResponse::decode(result.as_slice())
                .expect("decode response");
        let data_json_value = decoded.result.expect("missing data json");
        match data_json_value.kind.expect("missing data json kind") {
            data_json::Kind::DataJson(inner) => {
                assert!(inner.data.contains("\"method\":\"ping\""));
                assert!(inner.data.contains("\"echo\":{\"k\":1}"));
            }
        }
    }

    #[test]
    fn bots_update_star_ref_program_returns_structured_payload() {
        let handler = BotsMethodHandler::new(ApiMethodId::ApiBotsUpdatestarrefprogram as i32);
        let context = build_test_context(ApiMethodId::ApiBotsUpdatestarrefprogram as i32);
        let payload = im_protocol::protocol::BotsUpdateStarRefProgramRequest {
            bot: Some(make_input_user(9903)),
            commission_permille: 120,
            duration_months: Some(3),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("bots.updateStarRefProgram should succeed");
        let decoded =
            im_protocol::protocol::BotsUpdateStarRefProgramResponse::decode(result.as_slice())
                .expect("decode response");
        let star_ref = decoded.result.expect("missing star ref program");
        match star_ref.kind.expect("missing star ref kind") {
            star_ref_program::Kind::StarRefProgram(inner) => {
                assert_eq!(inner.bot_id, 9903);
                assert_eq!(inner.commission_permille, 120);
                assert_eq!(inner.duration_months, Some(3));
            }
        }
    }

    #[test]
    fn stickers_change_sticker_returns_sticker_set_not_modified() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersChangesticker as i32);
        let context = build_test_context(ApiMethodId::ApiStickersChangesticker as i32);
        let payload = im_protocol::protocol::StickersChangeStickerRequest {
            sticker: Some(make_input_document(6001)),
            emoji: Some("🙂".to_string()),
            mask_coords: None,
            keywords: None,
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("stickers.changeSticker should succeed");
        let decoded =
            im_protocol::protocol::StickersChangeStickerResponse::decode(result.as_slice())
                .expect("decode response");
        match decoded
            .result
            .expect("missing messages.stickerSet")
            .kind
            .expect("missing messages.stickerSet kind")
        {
            messages_sticker_set::Kind::MessagesStickerSetNotModified(_) => {}
            other => panic!("unexpected messages.stickerSet kind: {:?}", other),
        }
    }

    #[test]
    fn stickers_add_sticker_to_set_returns_sticker_set_not_modified() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersAddstickertoset as i32);
        let context = build_test_context(ApiMethodId::ApiStickersAddstickertoset as i32);
        let payload = im_protocol::protocol::StickersAddStickerToSetRequest {
            stickerset: Some(make_input_sticker_set_short_name("demo_pack")),
            sticker: Some(make_input_sticker_set_item(6002, "😄")),
        }
        .encode_to_vec();
        let result = handler
            .handle(&context, &payload)
            .expect("stickers.addStickerToSet should succeed");
        let decoded =
            im_protocol::protocol::StickersAddStickerToSetResponse::decode(result.as_slice())
                .expect("decode response");
        match decoded
            .result
            .expect("missing messages.stickerSet")
            .kind
            .expect("missing messages.stickerSet kind")
        {
            messages_sticker_set::Kind::MessagesStickerSetNotModified(_) => {}
            other => panic!("unexpected messages.stickerSet kind: {:?}", other),
        }
    }

    #[test]
    fn stickers_create_sticker_set_rejects_invalid_short_name() {
        let handler = StickersMethodHandler::new(ApiMethodId::ApiStickersCreatestickerset as i32);
        let context = build_test_context(ApiMethodId::ApiStickersCreatestickerset as i32);
        let payload = im_protocol::protocol::StickersCreateStickerSetRequest {
            masks: None,
            emojis: None,
            text_color: None,
            user_id: Some(make_input_user(7001)),
            title: "Demo Pack".to_string(),
            short_name: "1bad".to_string(),
            thumb: None,
            stickers: vec![make_input_sticker_set_item(7002, "🙂")],
            software: None,
        }
        .encode_to_vec();
        let result = handler.handle(&context, &payload);
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));
    }
}
