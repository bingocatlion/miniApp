use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    encrypted_chat, encrypted_file, encrypted_message, input_encrypted_chat, input_encrypted_file,
    uk_update, ApiMethodId, EncryptedChat, EncryptedChatDiscardedCtor, EncryptedFile,
    EncryptedFileCtor, EncryptedMessage, EncryptedMessageCtor, EncryptedMessageServiceCtor,
    InputEncryptedChat, InputEncryptedFile, MessagesDiscardEncryptionRequest,
    MessagesDiscardEncryptionResponse, MessagesReadEncryptedHistoryRequest,
    MessagesReadEncryptedHistoryResponse, MessagesSendEncryptedFileRequest,
    MessagesSendEncryptedFileResponse, MessagesSendEncryptedRequest, MessagesSendEncryptedResponse,
    MessagesSendEncryptedServiceRequest, MessagesSendEncryptedServiceResponse,
    MessagesSentEncryptedFileCtor, MessagesSentEncryptedMessage, MessagesSentEncryptedMessageCtor,
    MessagesSetEncryptedTypingRequest, MessagesSetEncryptedTypingResponse, UkUpdate,
    UpdateEncryptedChatTypingCtor, UpdateEncryptedMessagesReadCtor, UpdateEncryptionCtor,
    UpdateNewEncryptedMessageCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::server::{RandomRecord, ServerStorage};
use prost::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn, Span};

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::monitoring::SharedSystemMetrics;
use crate::monitoring::SystemMetrics;
use crate::repository::dialog_repository::{DialogData, DialogRepository};
use crate::repository::{Pagination, TenantAppMappingFilter, TenantAppMappingRepository};
use crate::updates::manager::UpdatesManager;
use uuid::Uuid;

const LEGACY_SECRET_CHAT_SESSION_PREFIX: &str = "legacy_secret_chat:session:";
const LEGACY_SECRET_CHAT_MESSAGE_PREFIX: &str = "legacy_secret_chat:message:";
const SECRET_CHAT_PEER_TYPE: &str = "secret_chat";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
enum LegacySecretChatState {
    Requested,
    Active,
    Discarded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LegacySecretChatSession {
    chat_id: i32,
    access_hash: i64,
    admin_id: i64,
    participant_id: i64,
    state: LegacySecretChatState,
    g_a: Vec<u8>,
    g_b: Option<Vec<u8>>,
    key_fingerprint: Option<i64>,
    #[serde(default)]
    discard_history_deleted: Option<bool>,
    created_at: i64,
    updated_at: i64,
}

/// Persisted outcome for an encrypted message retry without retaining ciphertext.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LegacySecretChatMessageReplay {
    ciphertext_digest: String,
    service: bool,
    date: i32,
}

#[derive(Clone)]
struct LegacySecretChatDeps {
    storage: Arc<dyn ServerStorage>,
    updates_manager: Arc<UpdatesManager>,
    dialog_repo: Arc<dyn DialogRepository>,
    system_metrics: SharedSystemMetrics,
}

impl LegacySecretChatDeps {
    fn metrics(&self) -> Option<Arc<SystemMetrics>> {
        self.system_metrics.read().clone()
    }
}

fn empty_system_metrics_handle() -> SharedSystemMetrics {
    Arc::new(parking_lot::RwLock::new(None))
}

fn record_encrypted_message_metric(
    deps: &LegacySecretChatDeps,
    encrypted_file: bool,
    byte_len: usize,
) {
    if let Some(metrics) = deps.metrics() {
        metrics.record_e2ee_encrypted_message("secret", "sent");
        if encrypted_file {
            metrics.record_file_encrypted("upload", "true");
            metrics.record_file_bytes("upload", byte_len as u64);
        }
    }
}

fn record_member_check_failure_metric(deps: &LegacySecretChatDeps, reason: &str) {
    if let Some(metrics) = deps.metrics() {
        metrics.record_e2ee_member_check_failure(reason);
    }
}

fn secret_chat_scope(app_id: i64) -> &'static str {
    if app_id == crate::config::get_default_app_id() {
        "default"
    } else {
        "tenant"
    }
}

fn secret_chat_span(operation: &'static str, app_scope: &'static str) -> Span {
    tracing::info_span!(
        "backend.e2ee.secret_chat",
        chat_type = "secret",
        operation = %operation,
        app_scope = %app_scope,
        status = tracing::field::Empty,
        failure_reason = tracing::field::Empty,
    )
}

fn record_secret_chat_success(event: &'static str) {
    let span = Span::current();
    span.record("status", tracing::field::display("ok"));
    span.record("failure_reason", tracing::field::display("none"));
    info!(
        event = %event,
        chat_type = "secret",
        status = "ok",
        "secret chat operation completed"
    );
}

fn record_secret_chat_failure(event: &'static str, failure_reason: &'static str) {
    let span = Span::current();
    span.record("status", tracing::field::display("error"));
    span.record("failure_reason", tracing::field::display(failure_reason));
    warn!(
        event = %event,
        chat_type = "secret",
        status = "error",
        failure_reason = %failure_reason,
        "secret chat operation failed"
    );
}

fn ensure_secret_session_member_observed(
    deps: &LegacySecretChatDeps,
    session: &LegacySecretChatSession,
    caller_id: i64,
) -> ProtocolResult<()> {
    match ensure_session_member(session, caller_id) {
        Ok(()) => Ok(()),
        Err(error) => {
            record_member_check_failure_metric(deps, "permission_denied");
            record_secret_chat_failure("secret_chat.member_check_failed", "permission_denied");
            Err(error)
        }
    }
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "authentication required".to_string(),
    })
}

fn bad_request(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

fn forbidden(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 403,
        message: message.into(),
    }
}

fn not_found(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 404,
        message: message.into(),
    }
}

fn conflict(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 409,
        message: message.into(),
    }
}

fn stable_i64_hash(input: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    input.hash(&mut hasher);
    (hasher.finish() & i64::MAX as u64) as i64
}

fn decode_request<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|error| ProtocolError::DecodingError(error.to_string()))
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    if value > i32::MAX as i64 {
        i32::MAX
    } else if value < i32::MIN as i64 {
        i32::MIN
    } else {
        value as i32
    }
}

fn resolve_input_encrypted_chat(peer: &InputEncryptedChat) -> ProtocolResult<(i32, i64)> {
    match peer.kind.as_ref() {
        Some(input_encrypted_chat::Kind::InputEncryptedChat(value)) => {
            if value.chat_id <= 0 {
                return Err(bad_request("chat_id must be positive"));
            }
            Ok((value.chat_id, value.access_hash))
        }
        _ => Err(bad_request("invalid encrypted peer")),
    }
}

fn session_store_key(app_id: i64, chat_id: i32) -> String {
    format!("{LEGACY_SECRET_CHAT_SESSION_PREFIX}{app_id}:{chat_id}")
}

/// Scopes a client message id to one authenticated sender and encrypted chat.
fn message_store_key(app_id: i64, chat_id: i32, caller_id: i64, random_id: i64) -> String {
    format!("{LEGACY_SECRET_CHAT_MESSAGE_PREFIX}{app_id}:{chat_id}:{caller_id}:{random_id}")
}

fn random_record(value: Vec<u8>) -> RandomRecord {
    RandomRecord {
        value,
        device_id: None,
        created_at: now_ts(),
        expires_at: i64::MAX,
    }
}

fn block_on_storage<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = ProtocolResult<T>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| {
                ProtocolError::InternalError(format!("runtime build failed: {error}"))
            })?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "storage runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn load_json<T>(storage: &Arc<dyn ServerStorage>, key: &str) -> ProtocolResult<Option<T>>
where
    T: for<'de> Deserialize<'de> + Send,
{
    let key = key.to_string();
    let storage = Arc::clone(storage);
    block_on_storage(async move {
        let record = storage.get_random(&key).await?;
        match record {
            Some(value) => {
                let parsed = serde_json::from_slice::<T>(&value.value).map_err(|error| {
                    ProtocolError::InternalError(format!("deserialize key={key} failed: {error}"))
                })?;
                Ok(Some(parsed))
            }
            None => Ok(None),
        }
    })
}

fn save_json<T>(storage: &Arc<dyn ServerStorage>, key: &str, value: &T) -> ProtocolResult<()>
where
    T: Serialize,
{
    let payload = serde_json::to_vec(value).map_err(|error| {
        ProtocolError::InternalError(format!("serialize key={key} failed: {error}"))
    })?;
    let key = key.to_string();
    let storage = Arc::clone(storage);
    block_on_storage(async move { storage.store_random(&key, random_record(payload)).await })
}

fn load_session(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    chat_id: i32,
) -> ProtocolResult<LegacySecretChatSession> {
    let key = session_store_key(app_id, chat_id);
    load_json::<LegacySecretChatSession>(storage, &key)?
        .ok_or_else(|| not_found("encrypted chat not found"))
}

fn save_session(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    session: &LegacySecretChatSession,
) -> ProtocolResult<()> {
    let key = session_store_key(app_id, session.chat_id);
    save_json(storage, &key, session)
}

fn ciphertext_digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn load_replayed_message(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    chat_id: i32,
    caller_id: i64,
    random_id: i64,
    data: &[u8],
    service: bool,
) -> ProtocolResult<Option<LegacySecretChatMessageReplay>> {
    let key = message_store_key(app_id, chat_id, caller_id, random_id);
    let Some(replay) = load_json::<LegacySecretChatMessageReplay>(storage, &key)? else {
        return Ok(None);
    };
    if replay.service != service || replay.ciphertext_digest != ciphertext_digest(data) {
        return Err(conflict("encrypted message replay payload mismatch"));
    }
    Ok(Some(replay))
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
fn save_message_replay(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    chat_id: i32,
    caller_id: i64,
    random_id: i64,
    data: &[u8],
    service: bool,
    date: i32,
) -> ProtocolResult<()> {
    let key = message_store_key(app_id, chat_id, caller_id, random_id);
    save_json(
        storage,
        &key,
        &LegacySecretChatMessageReplay {
            ciphertext_digest: ciphertext_digest(data),
            service,
            date,
        },
    )
}

fn ensure_session_member(session: &LegacySecretChatSession, caller_id: i64) -> ProtocolResult<()> {
    if session.admin_id == caller_id || session.participant_id == caller_id {
        Ok(())
    } else {
        Err(forbidden("encrypted chat access denied"))
    }
}

fn session_other_user_id(session: &LegacySecretChatSession, caller_id: i64) -> ProtocolResult<i64> {
    if session.admin_id == caller_id {
        Ok(session.participant_id)
    } else if session.participant_id == caller_id {
        Ok(session.admin_id)
    } else {
        Err(forbidden("encrypted chat access denied"))
    }
}

fn upsert_secret_dialog_snapshot(
    dialog_repo: &Arc<dyn DialogRepository>,
    app_id: i64,
    owner_user_id: i64,
    chat_id: i32,
    top_message: i64,
    unread_increment: i32,
) -> ProtocolResult<()> {
    let existing = dialog_repo.get_dialog_for_owner(
        app_id,
        Some(owner_user_id),
        SECRET_CHAT_PEER_TYPE,
        chat_id as i64,
    )?;
    let now = chrono::Utc::now().timestamp();
    let dialog = DialogData {
        app_id,
        owner_user_id: Some(owner_user_id),
        peer_type: SECRET_CHAT_PEER_TYPE.to_string(),
        peer_id: chat_id as i64,
        top_message: existing
            .as_ref()
            .map(|dialog| dialog.top_message.max(top_message))
            .unwrap_or(top_message),
        read_inbox_max: existing
            .as_ref()
            .map(|dialog| dialog.read_inbox_max)
            .unwrap_or(0),
        unread_count: existing
            .as_ref()
            .map(|dialog| dialog.unread_count.saturating_add(unread_increment.max(0)))
            .unwrap_or(unread_increment.max(0)),
        pts: existing
            .as_ref()
            .map(|dialog| dialog.pts.max(top_message))
            .unwrap_or(top_message),
        folder_id: existing
            .as_ref()
            .map(|dialog| dialog.folder_id)
            .unwrap_or(0),
        pinned_order: existing.as_ref().and_then(|dialog| dialog.pinned_order),
        notify_settings: existing
            .as_ref()
            .and_then(|dialog| dialog.notify_settings.clone()),
        notify_settings_from: existing
            .as_ref()
            .and_then(|dialog| dialog.notify_settings_from),
        updated_at: now,
    };

    dialog_repo.upsert_dialog(&dialog)?;
    info!(
        event = "secret_chat.dialog_snapshot_upserted",
        peer_type = "secret_chat",
        status = "ok",
        "im secret dialog snapshot updated"
    );
    Ok(())
}

fn mark_secret_dialog_history_read(
    dialog_repo: &Arc<dyn DialogRepository>,
    app_id: i64,
    owner_user_id: i64,
    chat_id: i32,
    max_date: i32,
) -> ProtocolResult<bool> {
    let max_date = i64::from(max_date.max(0));
    let existing = dialog_repo.get_dialog_for_owner(
        app_id,
        Some(owner_user_id),
        SECRET_CHAT_PEER_TYPE,
        chat_id as i64,
    )?;
    let Some(existing) = existing else {
        return Ok(false);
    };
    if max_date <= existing.read_inbox_max {
        return Ok(false);
    };

    let now = chrono::Utc::now().timestamp();
    let dialog = DialogData {
        app_id,
        owner_user_id: Some(owner_user_id),
        peer_type: SECRET_CHAT_PEER_TYPE.to_string(),
        peer_id: chat_id as i64,
        top_message: existing.top_message,
        read_inbox_max: existing.read_inbox_max.max(max_date),
        unread_count: 0,
        pts: existing.pts.max(max_date),
        folder_id: existing.folder_id,
        pinned_order: existing.pinned_order,
        notify_settings: existing.notify_settings,
        notify_settings_from: existing.notify_settings_from,
        updated_at: now,
    };

    dialog_repo.upsert_dialog(&dialog)?;
    info!(
        event = "secret_chat.dialog_history_read",
        peer_type = "secret_chat",
        status = "ok",
        "im secret dialog history marked read"
    );
    Ok(true)
}

fn touch_secret_dialog_lifecycle_snapshots(
    dialog_repo: &Arc<dyn DialogRepository>,
    app_id: i64,
    session: &LegacySecretChatSession,
) -> ProtocolResult<()> {
    for owner_user_id in [session.admin_id, session.participant_id] {
        upsert_secret_dialog_snapshot(
            dialog_repo,
            app_id,
            owner_user_id,
            session.chat_id,
            session.updated_at,
            0,
        )?;
    }
    Ok(())
}

fn discard_secret_dialog_snapshots(
    dialog_repo: &Arc<dyn DialogRepository>,
    app_id: i64,
    session: &LegacySecretChatSession,
    delete_history: bool,
) -> ProtocolResult<()> {
    if !delete_history {
        return Ok(());
    }

    for owner_user_id in [session.admin_id, session.participant_id] {
        dialog_repo.delete_dialog_for_owner(
            app_id,
            Some(owner_user_id),
            SECRET_CHAT_PEER_TYPE,
            i64::from(session.chat_id),
        )?;
        info!(
            event = "secret_chat.dialog_snapshot_deleted",
            peer_type = "secret_chat",
            status = "ok",
            "im secret dialog snapshot deleted"
        );
    }
    Ok(())
}

fn to_discarded_chat(session: &LegacySecretChatSession, history_deleted: bool) -> EncryptedChat {
    EncryptedChat {
        kind: Some(encrypted_chat::Kind::EncryptedChatDiscarded(
            EncryptedChatDiscardedCtor {
                history_deleted: Some(history_deleted),
                id: session.chat_id,
            },
        )),
    }
}

fn enqueue_qts_update(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    user_id: i64,
    update_factory: impl Fn(i32) -> UkUpdate,
) {
    let state = updates_manager.next_qts_for_app_user(app_id, user_id);
    let qts = clamp_i64_to_i32(state.qts);
    let update = update_factory(qts);
    updates_manager.record_qts_update_for_app_device(app_id, user_id, 0, state.qts, 0, update);
}

fn convert_encrypted_file_from_input(input: Option<&InputEncryptedFile>) -> EncryptedFile {
    let Some(input) = input else {
        return EncryptedFile {
            kind: Some(encrypted_file::Kind::EncryptedFileEmpty(
                im_protocol::protocol::EncryptedFileEmptyCtor {},
            )),
        };
    };

    let ctor = match input.kind.as_ref() {
        Some(input_encrypted_file::Kind::InputEncryptedFileUploaded(value)) => EncryptedFileCtor {
            id: stable_i64_hash(value.id.as_str()),
            access_hash: stable_i64_hash(format!("{}:access", value.id).as_str()),
            size: 0,
            dc_id: 1,
            key_fingerprint: value.key_fingerprint,
        },
        Some(input_encrypted_file::Kind::InputEncryptedFile(value)) => {
            let access_hash = value
                .access_hash
                .parse::<i64>()
                .ok()
                .unwrap_or_else(|| stable_i64_hash(value.access_hash.as_str()));
            EncryptedFileCtor {
                id: stable_i64_hash(value.id.as_str()),
                access_hash,
                size: 0,
                dc_id: 1,
                key_fingerprint: 0,
            }
        }
        Some(input_encrypted_file::Kind::InputEncryptedFileBigUploaded(value)) => {
            EncryptedFileCtor {
                id: stable_i64_hash(value.id.as_str()),
                access_hash: stable_i64_hash(format!("{}:access", value.id).as_str()),
                size: 0,
                dc_id: 1,
                key_fingerprint: value.key_fingerprint,
            }
        }
        _ => EncryptedFileCtor {
            id: 0,
            access_hash: 0,
            size: 0,
            dc_id: 0,
            key_fingerprint: 0,
        },
    };

    if ctor.id <= 0 {
        EncryptedFile {
            kind: Some(encrypted_file::Kind::EncryptedFileEmpty(
                im_protocol::protocol::EncryptedFileEmptyCtor {},
            )),
        }
    } else {
        EncryptedFile {
            kind: Some(encrypted_file::Kind::EncryptedFile(ctor)),
        }
    }
}

struct MessagesDiscardEncryptionHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesDiscardEncryptionHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesDiscardEncryptionHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let _span = secret_chat_span("discard", secret_chat_scope(app_id)).entered();
        let result = (|| {
            let req: MessagesDiscardEncryptionRequest = decode_request(params)?;
            if req.chat_id <= 0 {
                record_secret_chat_failure("secret_chat.discard.invalid_chat_id", "bad_request");
                return Err(bad_request("chat_id must be positive"));
            }

            let mut session = load_session(&self.deps.storage, app_id, req.chat_id)?;
            ensure_secret_session_member_observed(&self.deps, &session, caller_id)?;
            let history_deleted = req.delete_history.unwrap_or(false);
            if session.state == LegacySecretChatState::Discarded {
                return match session.discard_history_deleted {
                    Some(previous) if previous == history_deleted => {
                        Ok(MessagesDiscardEncryptionResponse { result: true }.encode_to_vec())
                    }
                    Some(_) => Err(conflict("encrypted chat discard history policy mismatch")),
                    None => Err(conflict(
                        "encrypted chat discard history policy unavailable",
                    )),
                };
            }
            session.state = LegacySecretChatState::Discarded;
            session.discard_history_deleted = Some(history_deleted);
            session.updated_at = now_ts();
            save_session(&self.deps.storage, app_id, &session)?;

            if history_deleted {
                discard_secret_dialog_snapshots(
                    &self.deps.dialog_repo,
                    app_id,
                    &session,
                    history_deleted,
                )?;
            } else {
                touch_secret_dialog_lifecycle_snapshots(&self.deps.dialog_repo, app_id, &session)?;
            }
            let chat_update = to_discarded_chat(&session, history_deleted);
            let update_clone = chat_update.clone();
            let date = clamp_i64_to_i32(session.updated_at);
            let admin = session.admin_id;
            let participant = session.participant_id;
            enqueue_qts_update(&self.deps.updates_manager, app_id, admin, move |_qts| {
                UkUpdate {
                    kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
                        chat: Some(update_clone.clone()),
                        date,
                    })),
                }
            });
            enqueue_qts_update(
                &self.deps.updates_manager,
                app_id,
                participant,
                move |_qts| UkUpdate {
                    kind: Some(uk_update::Kind::UpdateEncryption(UpdateEncryptionCtor {
                        chat: Some(chat_update.clone()),
                        date,
                    })),
                },
            );

            info!(
                event = "secret_chat.discarded",
                chat_type = "secret",
                status = "ok",
                "secret chat discarded"
            );
            record_secret_chat_success("secret_chat.discarded");

            Ok(MessagesDiscardEncryptionResponse { result: true }.encode_to_vec())
        })();

        result
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesDiscardencryption as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct MessagesSetEncryptedTypingHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesSetEncryptedTypingHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesSetEncryptedTypingHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let req: MessagesSetEncryptedTypingRequest = decode_request(params)?;
        let peer = req
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let (chat_id, access_hash) = resolve_input_encrypted_chat(peer)?;

        let session = load_session(&self.deps.storage, app_id, chat_id)?;
        if session.access_hash != access_hash {
            return Err(forbidden("encrypted chat access hash mismatch"));
        }
        ensure_secret_session_member_observed(&self.deps, &session, caller_id)?;
        if session.state != LegacySecretChatState::Active {
            return Err(conflict("encrypted chat is not active"));
        }
        if !req.typing {
            return Ok(MessagesSetEncryptedTypingResponse { result: true }.encode_to_vec());
        }

        let target_user_id = session_other_user_id(&session, caller_id)?;
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateEncryptedChatTyping(
                UpdateEncryptedChatTypingCtor { chat_id },
            )),
        };
        let _ = self.deps.updates_manager.push_realtime_online_for_app(
            app_id,
            target_user_id,
            Some(context.device_id()),
            update,
        );

        debug!(
            app_id,
            caller_id, target_user_id, chat_id, "legacy encrypted typing pushed"
        );

        Ok(MessagesSetEncryptedTypingResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSetencryptedtyping as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct MessagesReadEncryptedHistoryHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

fn require_tenant_app_scope(
    context: &RpcContext,
    tenant_app_mappings: &Arc<dyn TenantAppMappingRepository>,
) -> ProtocolResult<(Uuid, i64)> {
    let app_id = context
        .app_id()
        .filter(|app_id| *app_id > 0)
        .ok_or_else(|| bad_request("APP_ID_REQUIRED"))?;
    let tenant_id = context
        .tenant_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("tenant required".to_string()))?
        .parse::<Uuid>()
        .map_err(|_| ProtocolError::AuthenticationFailed("invalid tenant".to_string()))?;
    ensure_tenant_app_mapping(tenant_app_mappings, tenant_id, app_id)?;
    Ok((tenant_id, app_id))
}

fn ensure_tenant_app_mapping(
    tenant_app_mappings: &Arc<dyn TenantAppMappingRepository>,
    tenant_id: Uuid,
    app_id: i64,
) -> ProtocolResult<()> {
    let mappings = block_on_report_repo(tenant_app_mappings.list(
        TenantAppMappingFilter {
            tenant_id: Some(tenant_id),
            app_id: Some(app_id),
            search: None,
        },
        Pagination::new(1, 1),
    ))?;
    if mappings.items.is_empty() {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(())
}

fn block_on_report_repo<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, crate::repository::RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| {
                ProtocolError::InternalError(format!("runtime build failed: {error}"))
            })?;
        runtime
            .block_on(future)
            .map_err(crate::messaging::account_handlers::map_repository_error)
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        joined.unwrap_or_else(|_| {
            Err(ProtocolError::InternalError(
                "report repository bridge thread panicked".to_string(),
            ))
        })
    } else {
        run()
    }
}

impl MessagesReadEncryptedHistoryHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesReadEncryptedHistoryHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let req: MessagesReadEncryptedHistoryRequest = decode_request(params)?;
        let peer = req
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let (chat_id, access_hash) = resolve_input_encrypted_chat(peer)?;
        if req.max_date < 0 {
            return Err(bad_request("max_date cannot be negative"));
        }

        let session = load_session(&self.deps.storage, app_id, chat_id)?;
        if session.access_hash != access_hash {
            return Err(forbidden("encrypted chat access hash mismatch"));
        }
        ensure_secret_session_member_observed(&self.deps, &session, caller_id)?;
        if session.state == LegacySecretChatState::Discarded {
            return Err(conflict("encrypted chat is discarded"));
        }
        let read_watermark_advanced = mark_secret_dialog_history_read(
            &self.deps.dialog_repo,
            app_id,
            caller_id,
            chat_id,
            req.max_date,
        )?;
        if !read_watermark_advanced {
            return Ok(MessagesReadEncryptedHistoryResponse { result: true }.encode_to_vec());
        }

        let now = clamp_i64_to_i32(now_ts());
        let max_date = req.max_date;
        let admin = session.admin_id;
        let participant = session.participant_id;
        enqueue_qts_update(&self.deps.updates_manager, app_id, admin, move |_qts| {
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateEncryptedMessagesRead(
                    UpdateEncryptedMessagesReadCtor {
                        chat_id,
                        max_date,
                        date: now,
                    },
                )),
            }
        });
        enqueue_qts_update(
            &self.deps.updates_manager,
            app_id,
            participant,
            move |_qts| UkUpdate {
                kind: Some(uk_update::Kind::UpdateEncryptedMessagesRead(
                    UpdateEncryptedMessagesReadCtor {
                        chat_id,
                        max_date,
                        date: now,
                    },
                )),
            },
        );

        Ok(MessagesReadEncryptedHistoryResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReadencryptedhistory as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

fn build_encrypted_message(
    chat_id: i32,
    random_id: i64,
    date: i32,
    data: &[u8],
    file: Option<EncryptedFile>,
    service: bool,
) -> EncryptedMessage {
    if service {
        EncryptedMessage {
            kind: Some(encrypted_message::Kind::EncryptedMessageService(
                EncryptedMessageServiceCtor {
                    random_id,
                    chat_id,
                    date,
                    bytes: data.to_vec(),
                },
            )),
        }
    } else {
        EncryptedMessage {
            kind: Some(encrypted_message::Kind::EncryptedMessage(
                EncryptedMessageCtor {
                    random_id,
                    chat_id,
                    date,
                    bytes: data.to_vec(),
                    file: Some(file.unwrap_or(EncryptedFile {
                        kind: Some(encrypted_file::Kind::EncryptedFileEmpty(
                            im_protocol::protocol::EncryptedFileEmptyCtor {},
                        )),
                    })),
                },
            )),
        }
    }
}

fn emit_encrypted_message_updates(
    updates_manager: &Arc<UpdatesManager>,
    app_id: i64,
    target_users: [i64; 2],
    message: EncryptedMessage,
) {
    for user_id in target_users {
        let update_message = message.clone();
        enqueue_qts_update(updates_manager, app_id, user_id, move |qts| UkUpdate {
            kind: Some(uk_update::Kind::UpdateNewEncryptedMessage(
                UpdateNewEncryptedMessageCtor {
                    message: Some(update_message.clone()),
                    qts,
                },
            )),
        });
    }
}

struct MessagesSendEncryptedHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesSendEncryptedHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }

    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn handle_send(
        &self,
        context: &RpcContext,
        app_id: i64,
        peer: &InputEncryptedChat,
        random_id: i64,
        data: &[u8],
        input_file: Option<&InputEncryptedFile>,
        service: bool,
    ) -> ProtocolResult<MessagesSentEncryptedMessage> {
        let caller_id = require_user_id(context)?;
        let _span = secret_chat_span(
            if service {
                "send_service"
            } else if input_file.is_some() {
                "send_file"
            } else {
                "send_message"
            },
            secret_chat_scope(app_id),
        )
        .entered();
        let (chat_id, access_hash) = resolve_input_encrypted_chat(peer)?;
        if random_id == 0 {
            record_secret_chat_failure("secret_chat.send.invalid_random_id", "bad_request");
            return Err(bad_request("random_id cannot be zero"));
        }
        if data.is_empty() {
            record_secret_chat_failure("secret_chat.send.empty_payload", "bad_request");
            return Err(bad_request("data cannot be empty"));
        }

        let session = load_session(&self.deps.storage, app_id, chat_id)?;
        if session.access_hash != access_hash {
            record_secret_chat_failure("secret_chat.send.access_hash_mismatch", "forbidden");
            return Err(forbidden("encrypted chat access hash mismatch"));
        }
        ensure_secret_session_member_observed(&self.deps, &session, caller_id)?;
        if session.state != LegacySecretChatState::Active {
            record_secret_chat_failure("secret_chat.send.bad_state", "conflict");
            return Err(conflict("encrypted chat is not active"));
        }
        if input_file.is_none() {
            if let Some(replay) = load_replayed_message(
                &self.deps.storage,
                app_id,
                chat_id,
                caller_id,
                random_id,
                data,
                service,
            )? {
                return Ok(sent_encrypted_message_response(replay.date, None));
            }
        }

        let date = clamp_i64_to_i32(now_ts());
        let file = input_file.map(|value| convert_encrypted_file_from_input(Some(value)));
        let encrypted_message =
            build_encrypted_message(chat_id, random_id, date, data, file.clone(), service);
        upsert_secret_dialog_snapshot(
            &self.deps.dialog_repo,
            app_id,
            session.admin_id,
            chat_id,
            date as i64,
            if caller_id == session.admin_id { 0 } else { 1 },
        )?;
        upsert_secret_dialog_snapshot(
            &self.deps.dialog_repo,
            app_id,
            session.participant_id,
            chat_id,
            date as i64,
            if caller_id == session.participant_id {
                0
            } else {
                1
            },
        )?;
        emit_encrypted_message_updates(
            &self.deps.updates_manager,
            app_id,
            [session.admin_id, session.participant_id],
            encrypted_message,
        );

        if input_file.is_none() {
            save_message_replay(
                &self.deps.storage,
                app_id,
                chat_id,
                caller_id,
                random_id,
                data,
                service,
                date,
            )?;
        }

        let result = sent_encrypted_message_response(date, file);
        record_encrypted_message_metric(&self.deps, input_file.is_some(), data.len());
        let event_name = if service {
            "secret_chat.send_service"
        } else if input_file.is_some() {
            "secret_chat.send_file"
        } else {
            "secret_chat.send_message"
        };
        info!(
            event = %event_name,
            chat_type = "secret",
            status = "ok",
            "secret chat message sent"
        );
        record_secret_chat_success("secret_chat.send");
        Ok(result)
    }
}

fn sent_encrypted_message_response(
    date: i32,
    file: Option<EncryptedFile>,
) -> MessagesSentEncryptedMessage {
    match file {
        Some(encrypted_file) => MessagesSentEncryptedMessage {
            kind: Some(im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedFile(
                MessagesSentEncryptedFileCtor {
                    date,
                    file: Some(encrypted_file),
                },
            )),
        },
        None => MessagesSentEncryptedMessage {
            kind: Some(im_protocol::protocol::messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(
                MessagesSentEncryptedMessageCtor { date },
            )),
        },
    }
}

impl RpcHandler for MessagesSendEncryptedHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let req: MessagesSendEncryptedRequest = decode_request(params)?;
        let peer = req
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let result =
            self.handle_send(context, app_id, peer, req.random_id, &req.data, None, false)?;
        Ok(MessagesSendEncryptedResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendencrypted as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct MessagesSendEncryptedFileHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesSendEncryptedFileHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesSendEncryptedFileHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let req: MessagesSendEncryptedFileRequest = decode_request(params)?;
        let peer = req
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let file = req
            .file
            .as_ref()
            .ok_or_else(|| bad_request("file is required"))?;
        let result = MessagesSendEncryptedHandler::new(
            self.deps.clone(),
            Arc::clone(&self.tenant_app_mappings),
        )
        .handle_send(
            context,
            app_id,
            peer,
            req.random_id,
            &req.data,
            Some(file),
            false,
        )?;
        Ok(MessagesSendEncryptedFileResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendencryptedfile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct MessagesSendEncryptedServiceHandler {
    deps: LegacySecretChatDeps,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl MessagesSendEncryptedServiceHandler {
    fn new(
        deps: LegacySecretChatDeps,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            deps,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for MessagesSendEncryptedServiceHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let (_, app_id) = require_tenant_app_scope(context, &self.tenant_app_mappings)?;
        let req: MessagesSendEncryptedServiceRequest = decode_request(params)?;
        let peer = req
            .peer
            .as_ref()
            .ok_or_else(|| bad_request("peer is required"))?;
        let result = MessagesSendEncryptedHandler::new(
            self.deps.clone(),
            Arc::clone(&self.tenant_app_mappings),
        )
        .handle_send(context, app_id, peer, req.random_id, &req.data, None, true)?;
        Ok(MessagesSendEncryptedServiceResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSendencryptedservice as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub fn register_legacy_secret_chat_handlers(
    registry: &mut MethodRegistry,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Arc<UpdatesManager>,
    dialog_repo: Arc<dyn DialogRepository>,
) {
    register_legacy_secret_chat_handlers_with_metrics(
        registry,
        storage,
        updates_manager,
        dialog_repo,
        None,
        empty_system_metrics_handle(),
    );
}

pub fn register_legacy_secret_chat_handlers_with_metrics(
    registry: &mut MethodRegistry,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Arc<UpdatesManager>,
    dialog_repo: Arc<dyn DialogRepository>,
    tenant_app_mappings: Option<Arc<dyn TenantAppMappingRepository>>,
    system_metrics: SharedSystemMetrics,
) {
    let deps = LegacySecretChatDeps {
        storage,
        updates_manager,
        dialog_repo,
        system_metrics,
    };

    let mut handlers: Vec<(MethodMeta, Box<dyn RpcHandler>)> = Vec::new();
    if let Some(tenant_app_mappings) = tenant_app_mappings {
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesDiscardencryption as i32,
                name: "messages.discardEncryption".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesDiscardEncryptionHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesSetencryptedtyping as i32,
                name: "messages.setEncryptedTyping".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesSetEncryptedTypingHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesReadencryptedhistory as i32,
                name: "messages.readEncryptedHistory".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesReadEncryptedHistoryHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesSendencrypted as i32,
                name: "messages.sendEncrypted".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesSendEncryptedHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesSendencryptedfile as i32,
                name: "messages.sendEncryptedFile".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesSendEncryptedFileHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
        handlers.push((
            MethodMeta {
                method_id: ApiMethodId::ApiMessagesSendencryptedservice as i32,
                name: "messages.sendEncryptedService".to_string(),
                mutating: true,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(MessagesSendEncryptedServiceHandler::new(
                deps.clone(),
                Arc::clone(&tenant_app_mappings),
            )),
        ));
    }

    for (meta, handler) in handlers {
        registry.register(meta, handler);
    }
    warn!("legacy secret chat handlers registered");
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        input_encrypted_chat, messages_sent_encrypted_message, InputEncryptedChatCtor,
    };
    use im_protocol::server::InMemoryServerStorage;
    use im_protocol::ProtocolResult;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, RwLock};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::Subscriber;
    use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
    use tracing_subscriber::Layer;

    use crate::messaging::update_state::UpdateStateManager;
    use crate::monitoring::SystemMetrics;
    use crate::repository::{
        PagedResult, Pagination, RepositoryError, TenantAppMappingEntity, TenantAppMappingFilter,
        TenantAppMappingRepository,
    };
    use uuid::Uuid;

    struct TestTenantAppMappingRepository {
        mapped: bool,
    }

    #[async_trait::async_trait]
    impl TenantAppMappingRepository for TestTenantAppMappingRepository {
        async fn list(
            &self,
            filter: TenantAppMappingFilter,
            pagination: Pagination,
        ) -> Result<PagedResult<TenantAppMappingEntity>, RepositoryError> {
            let items = self
                .mapped
                .then(|| TenantAppMappingEntity {
                    tenant_id: filter.tenant_id.expect("test mapping tenant id"),
                    tenant_name: "test-tenant".to_string(),
                    tenant_domain: "test.invalid".to_string(),
                    tenant_status: "active".to_string(),
                    app_id: filter.app_id.expect("test mapping app id"),
                    label: None,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                })
                .into_iter()
                .collect::<Vec<_>>();
            Ok(PagedResult::new(
                items.clone(),
                items.len() as i64,
                &pagination,
            ))
        }

        async fn upsert(
            &self,
            _tenant_id: Uuid,
            _app_id: i64,
            _label: Option<String>,
        ) -> Result<(), RepositoryError> {
            unreachable!("encrypted spam report tests only read tenant app mappings")
        }

        async fn delete(&self, _tenant_id: Uuid, _app_id: i64) -> Result<usize, RepositoryError> {
            unreachable!("encrypted spam report tests only read tenant app mappings")
        }

        async fn list_negative_app_ids(&self) -> Result<Vec<i64>, RepositoryError> {
            unreachable!("encrypted spam report tests only read tenant app mappings")
        }
    }

    fn mapped_tenant_app_mappings() -> Arc<dyn TenantAppMappingRepository> {
        Arc::new(TestTenantAppMappingRepository { mapped: true })
    }

    type DialogKey = (i64, Option<i64>, String, i64);

    #[derive(Default)]
    struct StubDialogRepo {
        dialogs: RwLock<HashMap<DialogKey, DialogData>>,
    }

    impl DialogRepository for StubDialogRepo {
        fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()> {
            self.dialogs.write().expect("lock poisoned").insert(
                (
                    dialog.app_id,
                    dialog.owner_user_id,
                    dialog.peer_type.clone(),
                    dialog.peer_id,
                ),
                dialog.clone(),
            );
            Ok(())
        }

        fn get_dialog(
            &self,
            app_id: i64,
            peer_type: &str,
            peer_id: i64,
        ) -> ProtocolResult<Option<DialogData>> {
            Ok(self
                .dialogs
                .read()
                .expect("lock poisoned")
                .values()
                .find(|dialog| {
                    dialog.app_id == app_id
                        && dialog.peer_type == peer_type
                        && dialog.peer_id == peer_id
                })
                .cloned())
        }

        fn get_dialog_for_owner(
            &self,
            app_id: i64,
            owner_user_id: Option<i64>,
            peer_type: &str,
            peer_id: i64,
        ) -> ProtocolResult<Option<DialogData>> {
            Ok(self
                .dialogs
                .read()
                .expect("lock poisoned")
                .get(&(app_id, owner_user_id, peer_type.to_string(), peer_id))
                .cloned())
        }

        fn get_pinned_dialogs(&self, _app_id: i64, _limit: i32) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_dialogs_by_folder(
            &self,
            _app_id: i64,
            _folder_id: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_all_dialogs(
            &self,
            _app_id: i64,
            _offset: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn list_all_dialogs_for_owner(
            &self,
            _app_id: i64,
            _owner_user_id: i64,
            _offset: i32,
            _limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            Ok(Vec::new())
        }

        fn update_pinned_order(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
            _pinned_order: Option<i32>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn bulk_update_pinned_orders(
            &self,
            _app_id: i64,
            _updates: Vec<(String, i64, i32)>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn update_dialog_fields(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
            _unread_count: Option<i32>,
            _read_inbox_max: Option<i64>,
            _pts: Option<i64>,
            _folder_id: Option<i32>,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn delete_dialog(
            &self,
            _app_id: i64,
            _peer_type: &str,
            _peer_id: i64,
        ) -> ProtocolResult<()> {
            Ok(())
        }

        fn delete_dialog_for_owner(
            &self,
            app_id: i64,
            owner_user_id: Option<i64>,
            peer_type: &str,
            peer_id: i64,
        ) -> ProtocolResult<()> {
            self.dialogs.write().expect("lock poisoned").remove(&(
                app_id,
                owner_user_id,
                peer_type.to_string(),
                peer_id,
            ));
            Ok(())
        }

        fn get_next_pinned_order(&self, _app_id: i64) -> ProtocolResult<i32> {
            Ok(1)
        }

        fn count_dialogs(&self, _app_id: i64) -> ProtocolResult<i64> {
            Ok(0)
        }
    }

    fn test_context(user_id: i64, method_id: ApiMethodId) -> RpcContext {
        RpcContext::builder()
            .connection_id(format!("secret-chat-test-{user_id}"))
            .session_id(1)
            .device_id(0)
            .user_id(Some(user_id))
            .app_id(Some(9))
            .tenant_id(Some(Uuid::nil().to_string()))
            .request_id(1)
            .method_id(method_id as i32)
            .build()
    }

    fn secret_chat_write_context(
        user_id: i64,
        app_id: Option<i64>,
        method_id: ApiMethodId,
    ) -> RpcContext {
        RpcContext::builder()
            .connection_id(format!("secret-chat-write-scope-test-{user_id}"))
            .session_id(1)
            .device_id(0)
            .user_id(Some(user_id))
            .app_id(app_id)
            .tenant_id(Some(Uuid::new_v4().to_string()))
            .request_id(1)
            .method_id(method_id as i32)
            .build()
    }

    #[test]
    fn remaining_secret_chat_state_handlers_reject_missing_or_unmapped_scope_before_decoding() {
        let deps = LegacySecretChatDeps {
            storage: Arc::new(InMemoryServerStorage::new()),
            updates_manager: Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                UpdateStateManager::new(),
            ))),
            dialog_repo: Arc::new(StubDialogRepo::default()),
            system_metrics: empty_system_metrics_handle(),
        };

        let handlers: Vec<(ApiMethodId, Box<dyn RpcHandler>)> = vec![
            (
                ApiMethodId::ApiMessagesDiscardencryption,
                Box::new(MessagesDiscardEncryptionHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
            (
                ApiMethodId::ApiMessagesSetencryptedtyping,
                Box::new(MessagesSetEncryptedTypingHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
            (
                ApiMethodId::ApiMessagesReadencryptedhistory,
                Box::new(MessagesReadEncryptedHistoryHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
            (
                ApiMethodId::ApiMessagesSendencrypted,
                Box::new(MessagesSendEncryptedHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
            (
                ApiMethodId::ApiMessagesSendencryptedfile,
                Box::new(MessagesSendEncryptedFileHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
            (
                ApiMethodId::ApiMessagesSendencryptedservice,
                Box::new(MessagesSendEncryptedServiceHandler::new(
                    deps.clone(),
                    Arc::new(TestTenantAppMappingRepository { mapped: false }),
                )),
            ),
        ];

        for (method_id, handler) in handlers {
            let missing_app_error = handler
                .handle(&secret_chat_write_context(42, None, method_id), &[])
                .expect_err("missing app scope must be rejected before protobuf decoding");
            assert!(matches!(
                missing_app_error,
                ProtocolError::RpcError { code: 400, message } if message == "APP_ID_REQUIRED"
            ));

            let unmapped_error = handler
                .handle(&secret_chat_write_context(42, Some(9), method_id), &[])
                .expect_err("unmapped tenant app must be rejected before protobuf decoding");
            assert!(matches!(
                unmapped_error,
                ProtocolError::AuthenticationFailed(message)
                    if message == "TENANT_APP_SCOPE_MISMATCH"
            ));
        }
    }

    fn test_registry(
        dialog_repo: Arc<dyn DialogRepository>,
        updates_manager: Arc<UpdatesManager>,
    ) -> MethodRegistry {
        test_registry_with_metrics(dialog_repo, updates_manager, None)
    }

    fn test_registry_with_metrics(
        dialog_repo: Arc<dyn DialogRepository>,
        updates_manager: Arc<UpdatesManager>,
        metrics: Option<Arc<SystemMetrics>>,
    ) -> MethodRegistry {
        let mut registry = MethodRegistry::new(
            Arc::new(crate::messaging::gateway::rate_limiter::RateLimiter::new(
                crate::messaging::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            Arc::new(crate::messaging::gateway::audit::GatewayAuditLogger::new()),
        );
        let system_metrics = empty_system_metrics_handle();
        if let Some(metrics) = metrics.clone() {
            *system_metrics.write() = Some(metrics);
        }
        let storage: Arc<dyn ServerStorage> = Arc::new(InMemoryServerStorage::new());
        let _ = active_test_session(&storage, &dialog_repo);
        register_legacy_secret_chat_handlers_with_metrics(
            &mut registry,
            storage,
            updates_manager,
            dialog_repo,
            Some(mapped_tenant_app_mappings()),
            system_metrics,
        );
        if let Some(metrics) = metrics {
            registry.set_system_metrics(metrics);
        }
        registry
    }

    /// Prepares storage for tests of the still-registered encrypted-message routes.
    fn active_test_session(
        storage: &Arc<dyn ServerStorage>,
        dialog_repo: &Arc<dyn DialogRepository>,
    ) -> InputEncryptedChat {
        let session = LegacySecretChatSession {
            chat_id: 7001,
            access_hash: 7001001,
            admin_id: 42,
            participant_id: 77,
            state: LegacySecretChatState::Active,
            g_a: vec![1, 2, 3],
            g_b: Some(vec![4, 5, 6]),
            key_fingerprint: Some(99),
            discard_history_deleted: None,
            created_at: 1,
            updated_at: 2,
        };
        save_session(storage, 9, &session).expect("test active session should persist");
        touch_secret_dialog_lifecycle_snapshots(dialog_repo, 9, &session)
            .expect("test active session snapshots should persist");
        encrypted_peer(session.chat_id, session.access_hash)
    }

    #[test]
    fn secret_chat_state_handlers_are_not_registered_without_tenant_app_mapping() {
        let mut registry = MethodRegistry::new(
            Arc::new(crate::messaging::gateway::rate_limiter::RateLimiter::new(
                crate::messaging::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            Arc::new(crate::messaging::gateway::audit::GatewayAuditLogger::new()),
        );
        register_legacy_secret_chat_handlers_with_metrics(
            &mut registry,
            Arc::new(InMemoryServerStorage::new()),
            Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
                UpdateStateManager::new(),
            ))),
            Arc::new(StubDialogRepo::default()),
            None,
            empty_system_metrics_handle(),
        );

        for method_id in [
            ApiMethodId::ApiMessagesDiscardencryption,
            ApiMethodId::ApiMessagesSetencryptedtyping,
            ApiMethodId::ApiMessagesReadencryptedhistory,
            ApiMethodId::ApiMessagesSendencrypted,
            ApiMethodId::ApiMessagesSendencryptedfile,
            ApiMethodId::ApiMessagesSendencryptedservice,
        ] {
            assert!(registry.get_meta(method_id as i32).is_none());
        }
    }

    #[derive(Debug, Clone, Default)]
    struct CapturedSpan {
        name: String,
        fields: HashMap<String, String>,
    }

    #[derive(Debug, Clone, Default)]
    struct CapturedEvent {
        fields: HashMap<String, String>,
    }

    #[derive(Clone, Default)]
    struct CaptureLayer {
        spans: Arc<RwLock<HashMap<Id, CapturedSpan>>>,
        events: Arc<RwLock<Vec<CapturedEvent>>>,
    }

    impl CaptureLayer {
        fn spans(&self) -> Vec<CapturedSpan> {
            self.spans
                .read()
                .expect("span capture poisoned")
                .values()
                .cloned()
                .collect()
        }

        fn events(&self) -> Vec<CapturedEvent> {
            self.events.read().expect("event capture poisoned").clone()
        }
    }

    impl<S> Layer<S> for CaptureLayer
    where
        S: Subscriber,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: LayerContext<'_, S>) {
            let mut visitor = CaptureVisitor::default();
            attrs.record(&mut visitor);
            self.spans.write().expect("span capture poisoned").insert(
                _id.clone(),
                CapturedSpan {
                    name: attrs.metadata().name().to_string(),
                    fields: visitor.fields,
                },
            );
        }

        fn on_record(&self, id: &Id, values: &Record<'_>, _ctx: LayerContext<'_, S>) {
            let mut visitor = CaptureVisitor::default();
            values.record(&mut visitor);
            if visitor.fields.is_empty() {
                return;
            }
            if let Some(span) = self
                .spans
                .write()
                .expect("span capture poisoned")
                .get_mut(id)
            {
                span.fields.extend(visitor.fields);
            }
        }

        fn on_event(&self, event: &tracing::Event<'_>, _ctx: LayerContext<'_, S>) {
            let mut visitor = CaptureVisitor::default();
            event.record(&mut visitor);
            self.events
                .write()
                .expect("event capture poisoned")
                .push(CapturedEvent {
                    fields: visitor.fields,
                });
        }
    }

    #[derive(Default)]
    struct CaptureVisitor {
        fields: HashMap<String, String>,
    }

    impl Visit for CaptureVisitor {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.fields
                .insert(field.name().to_string(), format!("{value:?}"));
        }

        fn record_i64(&mut self, field: &Field, value: i64) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }

        fn record_bool(&mut self, field: &Field, value: bool) {
            self.fields
                .insert(field.name().to_string(), value.to_string());
        }
    }

    fn tracing_capture_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn encrypted_peer(chat_id: i32, access_hash: i64) -> InputEncryptedChat {
        InputEncryptedChat {
            kind: Some(input_encrypted_chat::Kind::InputEncryptedChat(
                InputEncryptedChatCtor {
                    chat_id,
                    access_hash,
                },
            )),
        }
    }

    fn assert_rpc_code(result: ProtocolResult<Vec<u8>>, expected_code: i32) {
        match result {
            Err(ProtocolError::RpcError { code, .. }) => assert_eq!(code, expected_code),
            other => panic!("expected RPC error code {expected_code}, got {other:?}"),
        }
    }

    fn last_discarded_update(
        legacy_state: &UpdateStateManager,
        user_id: i64,
    ) -> EncryptedChatDiscardedCtor {
        let slice = legacy_state.qts_updates_since_for_app_device(9, user_id, 0, 0);
        slice
            .updates
            .iter()
            .rev()
            .find_map(|update| match update.kind.as_ref()? {
                uk_update::Kind::UpdateEncryption(value) => {
                    match value.chat.as_ref()?.kind.as_ref()? {
                        encrypted_chat::Kind::EncryptedChatDiscarded(discarded) => {
                            Some(discarded.clone())
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("discard tombstone update should exist")
    }

    #[actix_rt::test]
    async fn send_encrypted_replay_reuses_the_original_response_without_new_qts() {
        let dialog_repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;
        let legacy_state = Arc::new(UpdateStateManager::new());
        let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::clone(&legacy_state)));
        let registry = test_registry(dialog_repo, Arc::clone(&updates_manager));
        let payload = MessagesSendEncryptedRequest {
            silent: Some(false),
            peer: Some(encrypted_peer(7001, 7001001)),
            random_id: 103,
            data: b"ciphertext".to_vec(),
        }
        .encode_to_vec();

        let first = registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &payload,
            )
            .expect("initial send must succeed");
        let second = registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &payload,
            )
            .expect("sequential send replay must succeed");

        let date = |bytes: &[u8]| {
            let response = MessagesSendEncryptedResponse::decode(bytes).expect("decode");
            match response.result.expect("sent").kind.expect("constructor") {
                messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(sent) => {
                    sent.date
                }
                other => panic!("expected encrypted message response, got {other:?}"),
            }
        };
        assert_eq!(date(&first), date(&second));
        for user_id in [42, 77] {
            assert_eq!(
                legacy_state
                    .qts_updates_since_for_app_device(9, user_id, 0, 0)
                    .updates
                    .len(),
                1,
                "send replay must not enqueue another QTS update"
            );
        }
    }

    #[actix_rt::test]
    async fn read_encrypted_history_replay_does_not_enqueue_duplicate_qts() {
        let dialog_repo = Arc::new(StubDialogRepo::default());
        let dialog_repo_trait = Arc::clone(&dialog_repo) as Arc<dyn DialogRepository>;
        let legacy_state = Arc::new(UpdateStateManager::new());
        let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::clone(&legacy_state)));
        let registry = test_registry(Arc::clone(&dialog_repo_trait), Arc::clone(&updates_manager));
        let peer = encrypted_peer(7001, 7001001);
        let payload = MessagesReadEncryptedHistoryRequest {
            peer: Some(peer),
            max_date: 123,
        }
        .encode_to_vec();

        for attempt in 0..2 {
            registry
                .handle_request(
                    &test_context(42, ApiMethodId::ApiMessagesReadencryptedhistory),
                    ApiMethodId::ApiMessagesReadencryptedhistory as i32,
                    &payload,
                )
                .unwrap_or_else(|error| panic!("read attempt {attempt} failed: {error:?}"));
        }

        for user_id in [42, 77] {
            assert_eq!(
                legacy_state
                    .qts_updates_since_for_app_device(9, user_id, 0, 0)
                    .updates
                    .len(),
                1,
                "replay must not enqueue another read QTS update"
            );
        }
        let dialog = dialog_repo_trait
            .get_dialog_for_owner(9, Some(42), SECRET_CHAT_PEER_TYPE, 7001)
            .expect("read watermark lookup must succeed")
            .expect("caller dialog must exist");
        assert_eq!(dialog.read_inbox_max, 123);
    }

    #[test]
    fn secret_dialog_snapshot_keeps_sender_read_and_increments_recipient_unread() {
        let repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;

        upsert_secret_dialog_snapshot(&repo, 9, 42, 7001, 100, 0)
            .expect("sender snapshot should be stored");
        upsert_secret_dialog_snapshot(&repo, 9, 77, 7001, 100, 1)
            .expect("recipient snapshot should be stored");
        upsert_secret_dialog_snapshot(&repo, 9, 77, 7001, 90, 1)
            .expect("older recipient snapshot should merge");

        let sender = repo
            .get_dialog_for_owner(9, Some(42), "secret_chat", 7001)
            .expect("sender lookup should work")
            .expect("sender dialog should exist");
        let recipient = repo
            .get_dialog_for_owner(9, Some(77), "secret_chat", 7001)
            .expect("recipient lookup should work")
            .expect("recipient dialog should exist");

        assert_eq!(sender.peer_type, "secret_chat");
        assert_eq!(sender.top_message, 100);
        assert_eq!(sender.unread_count, 0);
        assert_eq!(recipient.top_message, 100);
        assert_eq!(recipient.unread_count, 2);
    }

    #[test]
    fn secret_dialog_read_history_clears_owner_unread_without_rewinding_top_message() {
        let repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;

        upsert_secret_dialog_snapshot(&repo, 9, 77, 7001, 100, 2)
            .expect("recipient snapshot should be stored");
        assert!(mark_secret_dialog_history_read(&repo, 9, 77, 7001, 90)
            .expect("older read should update read watermark"));
        assert!(mark_secret_dialog_history_read(&repo, 9, 77, 7001, 120)
            .expect("newer read should update read watermark"));
        assert!(!mark_secret_dialog_history_read(&repo, 9, 77, 7001, 120)
            .expect("same watermark should be a replay"));

        let dialog = repo
            .get_dialog_for_owner(9, Some(77), "secret_chat", 7001)
            .expect("recipient lookup should work")
            .expect("recipient dialog should exist");

        assert_eq!(dialog.top_message, 100);
        assert_eq!(dialog.read_inbox_max, 120);
        assert_eq!(dialog.unread_count, 0);
        assert_eq!(dialog.pts, 120);
    }

    #[test]
    fn secret_dialog_discard_with_history_deletes_both_owner_snapshots() {
        let repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;
        let session = LegacySecretChatSession {
            chat_id: 7001,
            access_hash: 1,
            admin_id: 42,
            participant_id: 77,
            state: LegacySecretChatState::Active,
            g_a: vec![1],
            g_b: Some(vec![2]),
            key_fingerprint: Some(3),
            discard_history_deleted: None,
            created_at: 10,
            updated_at: 20,
        };

        upsert_secret_dialog_snapshot(&repo, 9, 42, 7001, 100, 0)
            .expect("admin snapshot should be stored");
        upsert_secret_dialog_snapshot(&repo, 9, 77, 7001, 100, 1)
            .expect("participant snapshot should be stored");
        discard_secret_dialog_snapshots(&repo, 9, &session, true)
            .expect("discard should delete snapshots");

        assert!(repo
            .get_dialog_for_owner(9, Some(42), "secret_chat", 7001)
            .expect("admin lookup should work")
            .is_none());
        assert!(repo
            .get_dialog_for_owner(9, Some(77), "secret_chat", 7001)
            .expect("participant lookup should work")
            .is_none());
    }

    #[test]
    fn secret_dialog_lifecycle_touch_keeps_both_owner_snapshots_visible() {
        let repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;
        let mut session = LegacySecretChatSession {
            chat_id: 7001,
            access_hash: 1,
            admin_id: 42,
            participant_id: 77,
            state: LegacySecretChatState::Requested,
            g_a: vec![1],
            g_b: None,
            key_fingerprint: None,
            discard_history_deleted: None,
            created_at: 10,
            updated_at: 100,
        };

        touch_secret_dialog_lifecycle_snapshots(&repo, 9, &session)
            .expect("request lifecycle should create snapshots");
        session.state = LegacySecretChatState::Active;
        session.updated_at = 120;
        touch_secret_dialog_lifecycle_snapshots(&repo, 9, &session)
            .expect("accept lifecycle should update snapshots");
        session.state = LegacySecretChatState::Discarded;
        session.updated_at = 110;
        touch_secret_dialog_lifecycle_snapshots(&repo, 9, &session)
            .expect("older discard lifecycle should not rewind snapshots");

        let admin = repo
            .get_dialog_for_owner(9, Some(42), "secret_chat", 7001)
            .expect("admin lookup should work")
            .expect("admin dialog should exist");
        let participant = repo
            .get_dialog_for_owner(9, Some(77), "secret_chat", 7001)
            .expect("participant lookup should work")
            .expect("participant dialog should exist");

        assert_eq!(admin.owner_user_id, Some(42));
        assert_eq!(participant.owner_user_id, Some(77));
        assert_eq!(admin.top_message, 120);
        assert_eq!(participant.top_message, 120);
        assert_eq!(admin.unread_count, 0);
        assert_eq!(participant.unread_count, 0);
        assert_eq!(admin.read_inbox_max, 0);
        assert_eq!(participant.read_inbox_max, 0);
    }

    #[actix_rt::test]
    async fn secret_chat_discard_delete_history_emits_tombstone_and_blocks_later_history_ops() {
        let dialog_repo = Arc::new(StubDialogRepo::default());
        let dialog_repo_trait = Arc::clone(&dialog_repo) as Arc<dyn DialogRepository>;
        let legacy_state = Arc::new(UpdateStateManager::new());
        let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::clone(&legacy_state)));
        let registry = test_registry(Arc::clone(&dialog_repo_trait), Arc::clone(&updates_manager));
        let peer = encrypted_peer(7001, 7001001);

        let send_raw = registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &MessagesSendEncryptedRequest {
                    silent: Some(false),
                    peer: Some(peer.clone()),
                    random_id: 101,
                    data: b"ciphertext".to_vec(),
                }
                .encode_to_vec(),
            )
            .expect("sendEncrypted should succeed");
        let sent = MessagesSendEncryptedResponse::decode(send_raw.as_slice())
            .expect("sendEncrypted response should decode");
        assert!(matches!(
            sent.result.and_then(|value| value.kind),
            Some(messages_sent_encrypted_message::Kind::MessagesSentEncryptedMessage(_))
        ));

        registry
            .handle_request(
                &test_context(77, ApiMethodId::ApiMessagesReadencryptedhistory),
                ApiMethodId::ApiMessagesReadencryptedhistory as i32,
                &MessagesReadEncryptedHistoryRequest {
                    peer: Some(peer.clone()),
                    max_date: i32::MAX,
                }
                .encode_to_vec(),
            )
            .expect("readEncryptedHistory should succeed before discard");

        let discard_raw = registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesDiscardencryption),
                ApiMethodId::ApiMessagesDiscardencryption as i32,
                &MessagesDiscardEncryptionRequest {
                    chat_id: 7001,
                    delete_history: Some(true),
                }
                .encode_to_vec(),
            )
            .expect("discardEncryption should succeed");
        let discard = MessagesDiscardEncryptionResponse::decode(discard_raw.as_slice())
            .expect("discardEncryption response should decode");
        assert!(discard.result);
        let qts_before_replay: Vec<_> = [42, 77]
            .into_iter()
            .map(|user_id| {
                legacy_state
                    .qts_updates_since_for_app_device(9, user_id, 0, 0)
                    .updates
                    .len()
            })
            .collect();

        registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesDiscardencryption),
                ApiMethodId::ApiMessagesDiscardencryption as i32,
                &MessagesDiscardEncryptionRequest {
                    chat_id: 7001,
                    delete_history: Some(true),
                }
                .encode_to_vec(),
            )
            .expect("same discard must replay successfully");
        for (index, user_id) in [42, 77].into_iter().enumerate() {
            assert_eq!(
                legacy_state
                    .qts_updates_since_for_app_device(9, user_id, 0, 0)
                    .updates
                    .len(),
                qts_before_replay[index],
                "discard replay must not enqueue another QTS update"
            );
        }
        assert_rpc_code(
            registry.handle_request(
                &test_context(42, ApiMethodId::ApiMessagesDiscardencryption),
                ApiMethodId::ApiMessagesDiscardencryption as i32,
                &MessagesDiscardEncryptionRequest {
                    chat_id: 7001,
                    delete_history: Some(false),
                }
                .encode_to_vec(),
            ),
            409,
        );

        for owner in [42, 77] {
            assert!(dialog_repo_trait
                .get_dialog_for_owner(9, Some(owner), "secret_chat", 7001)
                .expect("secret chat lookup should work")
                .is_none());
            assert!(dialog_repo_trait
                .get_dialog_for_owner(9, Some(owner), "user", 7001)
                .expect("user peer lookup should work")
                .is_none());
        }

        for owner in [42, 77] {
            let discarded = last_discarded_update(&legacy_state, owner);
            assert_eq!(discarded.id, 7001);
            assert_eq!(discarded.history_deleted, Some(true));
        }

        assert_rpc_code(
            registry.handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &MessagesSendEncryptedRequest {
                    silent: Some(false),
                    peer: Some(peer.clone()),
                    random_id: 102,
                    data: b"after-discard".to_vec(),
                }
                .encode_to_vec(),
            ),
            409,
        );
        assert_rpc_code(
            registry.handle_request(
                &test_context(77, ApiMethodId::ApiMessagesReadencryptedhistory),
                ApiMethodId::ApiMessagesReadencryptedhistory as i32,
                &MessagesReadEncryptedHistoryRequest {
                    peer: Some(peer),
                    max_date: i32::MAX,
                }
                .encode_to_vec(),
            ),
            409,
        );
    }

    #[actix_rt::test]
    async fn secret_chat_handlers_record_e2ee_metrics_on_real_rpc_path() {
        let dialog_repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;
        let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
            UpdateStateManager::new(),
        )));
        let metrics = Arc::new(SystemMetrics::default());
        let registry = test_registry_with_metrics(
            Arc::clone(&dialog_repo),
            Arc::clone(&updates_manager),
            Some(Arc::clone(&metrics)),
        );

        let peer = encrypted_peer(7001, 7001001);

        registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &MessagesSendEncryptedRequest {
                    silent: Some(false),
                    peer: Some(peer.clone()),
                    random_id: 101,
                    data: b"ciphertext".to_vec(),
                }
                .encode_to_vec(),
            )
            .expect("sendEncrypted should succeed");

        registry
            .handle_request(
                &test_context(42, ApiMethodId::ApiMessagesSendencryptedfile),
                ApiMethodId::ApiMessagesSendencryptedfile as i32,
                &MessagesSendEncryptedFileRequest {
                    silent: Some(false),
                    peer: Some(peer),
                    random_id: 102,
                    data: b"file-ciphertext".to_vec(),
                    file: Some(InputEncryptedFile {
                        kind: Some(input_encrypted_file::Kind::InputEncryptedFileUploaded(
                            im_protocol::protocol::InputEncryptedFileUploadedCtor {
                                id: "upload-1".to_string(),
                                parts: 1,
                                md5_checksum: "checksum".to_string(),
                                key_fingerprint: 99,
                            },
                        )),
                    }),
                }
                .encode_to_vec(),
            )
            .expect("sendEncryptedFile should succeed");

        let response = metrics.metrics_endpoint().await;
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .expect("metrics response body should be readable");
        let text = std::str::from_utf8(&body).expect("metrics body should be utf8");
        assert!(text.contains(
            "backend_e2ee_encrypted_messages_total{chat_type=\"secret\",direction=\"sent\"} 2"
        ));
        assert!(text
            .contains("backend_file_encrypted_total{operation=\"upload\",encrypted=\"true\"} 1"));
        assert!(!text.contains("g_a"));
        assert!(!text.contains("g_b"));
        assert!(!text.contains("key_fingerprint"));
        assert!(!text.contains("upload-1"));
    }

    #[actix_rt::test]
    async fn secret_chat_non_member_records_member_check_failure_metric_on_real_rpc_path() {
        let dialog_repo = Arc::new(StubDialogRepo::default()) as Arc<dyn DialogRepository>;
        let updates_manager = Arc::new(UpdatesManager::in_memory_legacy(Arc::new(
            UpdateStateManager::new(),
        )));
        let metrics = Arc::new(SystemMetrics::default());
        let registry = test_registry_with_metrics(
            Arc::clone(&dialog_repo),
            Arc::clone(&updates_manager),
            Some(Arc::clone(&metrics)),
        );

        let peer = encrypted_peer(7001, 7001001);

        assert_rpc_code(
            registry.handle_request(
                &test_context(88, ApiMethodId::ApiMessagesSendencrypted),
                ApiMethodId::ApiMessagesSendencrypted as i32,
                &MessagesSendEncryptedRequest {
                    silent: Some(false),
                    peer: Some(peer),
                    random_id: 101,
                    data: b"ciphertext".to_vec(),
                }
                .encode_to_vec(),
            ),
            403,
        );

        let response = metrics.metrics_endpoint().await;
        let body = actix_web::body::to_bytes(response.into_body())
            .await
            .expect("metrics response body should be readable");
        let text = std::str::from_utf8(&body).expect("metrics body should be utf8");
        assert!(text
            .contains("backend_e2ee_member_check_failures_total{reason=\"permission_denied\"} 1"));
        assert!(!text.contains("user_id"));
        assert!(!text.contains("key_fingerprint"));
    }

    #[test]
    fn secret_chat_span_contract_stays_low_cardinality() {
        let _guard = tracing_capture_test_lock();
        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());

        tracing::subscriber::with_default(subscriber, || {
            let span = secret_chat_span("create", "tenant");
            let _entered = span.enter();
            record_secret_chat_success("secret_chat.requested");
        });

        let spans = capture.spans();
        assert!(
            spans
                .iter()
                .any(|span| span.name == "backend.e2ee.secret_chat"
                    && span.fields.get("operation").map(String::as_str) == Some("create")
                    && span.fields.get("app_scope").map(String::as_str) == Some("tenant")
                    && span.fields.get("status").map(String::as_str) == Some("ok")
                    && span.fields.get("failure_reason").map(String::as_str) == Some("none")),
            "secret_chat_span must expose the low-cardinality E2EE span contract, captured spans: {spans:?}"
        );
        let secret_chat_spans = spans
            .iter()
            .filter(|span| span.name == "backend.e2ee.secret_chat")
            .collect::<Vec<_>>();
        assert!(
            secret_chat_spans.iter().all(|span| {
                !span.fields.values().any(|value| {
                    value.contains("g_a")
                        || value.contains("g_b")
                        || value.contains("key_fingerprint")
                        || value.contains("upload-1")
                        || value.contains("77")
                        || value.contains("42")
                        || value.contains("88")
                        || value.contains("100")
                        || value.contains("101")
                        || value.contains("102")
                        || value.contains("103")
                        || value.contains("secret-chat")
                })
            }),
            "secret-chat spans must stay low-cardinality"
        );
    }

    #[test]
    fn secret_chat_events_stay_low_cardinality() {
        let _guard = tracing_capture_test_lock();
        let capture = CaptureLayer::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());

        tracing::subscriber::with_default(subscriber, || {
            // Callsite interest is cached process-wide: a parallel test may have registered the `info!` callsite
            // while no capturing subscriber was live (cached as never). Recompute it now that ours is installed.
            tracing::callsite::rebuild_interest_cache();
            record_secret_chat_success("secret_chat.requested");
            record_secret_chat_success("secret_chat.accepted");
            record_secret_chat_success("secret_chat.send_message");
            record_secret_chat_success("secret_chat.send_file");
            record_secret_chat_failure("secret_chat.member_check_failed", "permission_denied");
        });

        let events = capture.events();
        assert!(events.iter().any(|event| {
            event.fields.get("event").map(String::as_str) == Some("secret_chat.requested")
        }));
        assert!(events.iter().any(|event| {
            event.fields.get("event").map(String::as_str) == Some("secret_chat.accepted")
        }));
        assert!(events.iter().any(|event| {
            event.fields.get("event").map(String::as_str) == Some("secret_chat.send_message")
                || event.fields.get("event").map(String::as_str) == Some("secret_chat.send_file")
        }));
        let secret_chat_events = events
            .iter()
            .filter(|event| {
                event
                    .fields
                    .get("event")
                    .is_some_and(|name| name.starts_with("secret_chat."))
            })
            .collect::<Vec<_>>();
        assert!(
            secret_chat_events.iter().all(|event| {
                !event.fields.values().any(|value| {
                    value.contains("g_a")
                        || value.contains("g_b")
                        || value.contains("key_fingerprint")
                        || value.contains("upload-1")
                        || value.contains("caller_id")
                        || value.contains("chat_id")
                        || value.contains("target_user_id")
                        || value.contains("app_id")
                })
            }),
            "secret-chat events must not leak sensitive identifiers"
        );
    }
}
