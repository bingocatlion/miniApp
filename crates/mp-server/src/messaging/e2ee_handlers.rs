//! E2EE key-management RPC handlers
//!
//! Implements `e2ee.*` protocol methods on top of `ServerStorage::store_random` key-value
//! persistence so handlers work across process restarts when backed by redb/postgres storage.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    message_media, uk_update, ApiMethodId, E2eeCheckIdentityKeyRequest,
    E2eeCheckIdentityKeyResponse, E2eeDeviceInfo, E2eeGetDevicesRequest, E2eeGetDevicesResponse,
    E2eeGetKeyBundleRequest, E2eeGetKeyBundleResponse, E2eeGetPreKeyCountRequest,
    E2eeGetPreKeyCountResponse, E2eeIdentityKey, E2eeKeyBundle, E2eeOneTimePreKey,
    E2eeSignedPreKey, E2eeUploadIdentityKeyRequest, E2eeUploadIdentityKeyResponse,
    E2eeUploadOneTimePreKeysRequest, E2eeUploadOneTimePreKeysResponse,
    E2eeUploadSignedPreKeyRequest, E2eeUploadSignedPreKeyResponse, MessageMedia,
    MessageMediaEmptyCtor, UkUpdate, UpdateServiceNotificationCtor,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use im_protocol::server::{RandomRecord, ServerStorage};
use prost::Message;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::repository::dialog_repository::{DialogData, DialogRepository};
use crate::updates::manager::UpdatesManager;

const E2EE_IDK_KEY_PREFIX: &str = "e2ee:idk:";
const E2EE_SPK_KEY_PREFIX: &str = "e2ee:spk:";
const E2EE_OPK_KEY_PREFIX: &str = "e2ee:opk:";
const E2EE_DEVICES_KEY_PREFIX: &str = "e2ee:devices:";
const DEFAULT_E2EE_OPK_LOW_THRESHOLD: usize = 25;
const DEFAULT_E2EE_MAX_OPK_PER_DEVICE: usize = 200;
const DEFAULT_E2EE_UPLOAD_RATE_LIMIT_PER_MINUTE: usize = 5;
const DEFAULT_E2EE_IDK_REPLACEMENT_COOLDOWN_SECS: i64 = 86400;
const SERVICE_NOTIFICATION_PEER_TYPE: &str = "user";
const SERVICE_NOTIFICATION_PEER_ID: i64 = 777_000;

fn mask_device_id_for_log(device_id: &str) -> String {
    let chars: Vec<char> = device_id.chars().collect();
    if chars.len() <= 4 {
        return "***".to_string();
    }
    let head: String = chars.iter().take(2).collect();
    let tail: String = chars.iter().skip(chars.len().saturating_sub(2)).collect();
    format!("{head}***{tail}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredIdentityKey {
    ed25519_public_key: Vec<u8>,
    x25519_public_key: Vec<u8>,
    registration_id: u32,
    updated_at: i64,
    /// Timestamp when the identity key was last replaced via force_replace.
    /// Used to enforce the replacement cooldown period.
    #[serde(default)]
    replaced_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSignedPreKey {
    key_id: u32,
    public_key: Vec<u8>,
    signature: Vec<u8>,
    timestamp: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredOneTimePreKey {
    key_id: u32,
    public_key: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredOneTimePreKeySet {
    prekeys: Vec<StoredOneTimePreKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredDeviceMeta {
    device_id: String,
    last_active: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredDeviceList {
    devices: Vec<StoredDeviceMeta>,
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn opk_low_threshold_from_env() -> usize {
    std::env::var("E2EE_OPK_LOW_THRESHOLD")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_E2EE_OPK_LOW_THRESHOLD)
}

fn max_opk_per_device_from_env() -> usize {
    std::env::var("E2EE_MAX_OPK_PER_DEVICE")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_E2EE_MAX_OPK_PER_DEVICE)
}

fn upload_rate_limit_per_minute_from_env() -> usize {
    std::env::var("E2EE_UPLOAD_RATE_LIMIT_PER_MINUTE")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_E2EE_UPLOAD_RATE_LIMIT_PER_MINUTE)
}

fn idk_replacement_cooldown_secs_from_env() -> i64 {
    std::env::var("E2EE_IDK_REPLACEMENT_COOLDOWN_SECS")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value >= 0)
        .unwrap_or(DEFAULT_E2EE_IDK_REPLACEMENT_COOLDOWN_SECS)
}

fn bad_request(message: impl Into<String>) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

fn require_user_id(context: &RpcContext) -> ProtocolResult<i64> {
    context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "authentication required".to_string(),
    })
}

fn resolve_app_id(context: &RpcContext) -> i64 {
    context
        .app_id()
        .filter(|value| *value > 0)
        .unwrap_or_else(crate::config::get_default_app_id)
}

fn decode_request<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

fn normalize_device_id(raw: &str) -> ProtocolResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(bad_request("device_id must not be empty"));
    }
    if trimmed.len() > 128 {
        return Err(bad_request("device_id too long"));
    }
    Ok(trimmed.to_string())
}

fn numeric_device_id_from_string(device_id: &str) -> i64 {
    if let Ok(parsed) = device_id.parse::<i64>() {
        if parsed > 0 {
            return parsed;
        }
    }

    // Stable FNV-1a hash so non-numeric device IDs still map to a non-zero numeric scope.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in device_id.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let mapped = (hash & i64::MAX as u64) as i64;
    mapped.max(1)
}

fn validate_identity_key(identity_key: &E2eeIdentityKey) -> ProtocolResult<()> {
    if identity_key.ed25519_public_key.len() != 32 {
        return Err(bad_request(
            "identity_key.ed25519_public_key must be 32 bytes",
        ));
    }
    if identity_key.x25519_public_key.len() != 32 {
        return Err(bad_request(
            "identity_key.x25519_public_key must be 32 bytes",
        ));
    }
    if identity_key.registration_id == 0 {
        return Err(bad_request("identity_key.registration_id must be > 0"));
    }
    Ok(())
}

fn validate_signed_prekey(spk: &E2eeSignedPreKey) -> ProtocolResult<()> {
    if spk.public_key.len() != 32 {
        return Err(bad_request("signed_prekey.public_key must be 32 bytes"));
    }
    if spk.signature.len() != 64 {
        return Err(bad_request("signed_prekey.signature must be 64 bytes"));
    }
    Ok(())
}

fn validate_one_time_prekey(opk: &E2eeOneTimePreKey) -> ProtocolResult<()> {
    if opk.public_key.len() != 32 {
        return Err(bad_request("one_time_prekey.public_key must be 32 bytes"));
    }
    Ok(())
}

fn identity_store_key(app_id: i64, user_id: i64) -> String {
    format!("{E2EE_IDK_KEY_PREFIX}{app_id}:{user_id}")
}

fn signed_prekey_store_key(app_id: i64, user_id: i64, device_id: &str) -> String {
    format!("{E2EE_SPK_KEY_PREFIX}{app_id}:{user_id}:{device_id}")
}

fn one_time_prekey_store_key(app_id: i64, user_id: i64, device_id: &str) -> String {
    format!("{E2EE_OPK_KEY_PREFIX}{app_id}:{user_id}:{device_id}")
}

fn devices_store_key(app_id: i64, user_id: i64) -> String {
    format!("{E2EE_DEVICES_KEY_PREFIX}{app_id}:{user_id}")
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
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {e}")))?;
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
                let parsed = serde_json::from_slice::<T>(&value.value).map_err(|e| {
                    ProtocolError::InternalError(format!("deserialize key={key} failed: {e}"))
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
    let payload = serde_json::to_vec(value)
        .map_err(|e| ProtocolError::InternalError(format!("serialize key={key} failed: {e}")))?;
    let key = key.to_string();
    let storage = Arc::clone(storage);
    block_on_storage(async move { storage.store_random(&key, random_record(payload)).await })
}

fn delete_key(storage: &Arc<dyn ServerStorage>, key: &str) -> ProtocolResult<()> {
    let key = key.to_string();
    let storage = Arc::clone(storage);
    block_on_storage(async move { storage.delete_random(&key).await })
}

fn touch_device(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    user_id: i64,
    device_id: &str,
) -> ProtocolResult<()> {
    let key = devices_store_key(app_id, user_id);
    let mut devices = load_json::<StoredDeviceList>(storage, &key)?.unwrap_or_default();
    let now = now_ts();

    if let Some(existing) = devices
        .devices
        .iter_mut()
        .find(|d| d.device_id == device_id)
    {
        existing.last_active = now;
    } else {
        devices.devices.push(StoredDeviceMeta {
            device_id: device_id.to_string(),
            last_active: now,
        });
    }

    devices
        .devices
        .sort_by(|a, b| a.device_id.as_str().cmp(b.device_id.as_str()));
    save_json(storage, &key, &devices)
}

fn load_device_list(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    user_id: i64,
) -> ProtocolResult<StoredDeviceList> {
    Ok(
        load_json::<StoredDeviceList>(storage, &devices_store_key(app_id, user_id))?
            .unwrap_or_default(),
    )
}

fn clear_user_device_records(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    user_id: i64,
) -> ProtocolResult<()> {
    let devices = load_device_list(storage, app_id, user_id)?;
    for device in devices.devices {
        delete_key(
            storage,
            &signed_prekey_store_key(app_id, user_id, &device.device_id),
        )?;
        delete_key(
            storage,
            &one_time_prekey_store_key(app_id, user_id, &device.device_id),
        )?;
    }
    delete_key(storage, &devices_store_key(app_id, user_id))
}

fn stored_identity_to_proto(value: &StoredIdentityKey) -> E2eeIdentityKey {
    E2eeIdentityKey {
        ed25519_public_key: value.ed25519_public_key.clone(),
        x25519_public_key: value.x25519_public_key.clone(),
        registration_id: value.registration_id,
    }
}

fn stored_signed_prekey_to_proto(value: &StoredSignedPreKey) -> E2eeSignedPreKey {
    E2eeSignedPreKey {
        key_id: value.key_id,
        public_key: value.public_key.clone(),
        signature: value.signature.clone(),
        timestamp: value.timestamp,
    }
}

fn stored_one_time_prekey_to_proto(value: StoredOneTimePreKey) -> E2eeOneTimePreKey {
    E2eeOneTimePreKey {
        key_id: value.key_id,
        public_key: value.public_key,
    }
}

fn take_one_time_prekey(
    storage: &Arc<dyn ServerStorage>,
    app_id: i64,
    user_id: i64,
    device_id: &str,
) -> ProtocolResult<(Option<StoredOneTimePreKey>, usize, usize)> {
    let key = one_time_prekey_store_key(app_id, user_id, device_id);
    let mut set = load_json::<StoredOneTimePreKeySet>(storage, &key)?.unwrap_or_default();
    let before_count = set.prekeys.len();
    if before_count == 0 {
        return Ok((None, 0, 0));
    }

    set.prekeys.sort_by_key(|item| item.key_id);
    let selected = set.prekeys.remove(0);
    let remaining_count = set.prekeys.len();
    save_json(storage, &key, &set)?;
    Ok((Some(selected), remaining_count, before_count))
}

#[derive(Debug)]
struct UploadWindowRateLimiter {
    limit_per_minute: usize,
    windows: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl UploadWindowRateLimiter {
    fn new(limit_per_minute: usize) -> Self {
        Self {
            limit_per_minute,
            windows: Mutex::new(HashMap::new()),
        }
    }

    fn check_and_record(&self, key: &str, now: i64) -> bool {
        let window_start = now.saturating_sub(60);
        let mut guard = self.windows.lock().expect("upload limiter mutex poisoned");
        let entries = guard.entry(key.to_string()).or_default();
        while let Some(ts) = entries.front().copied() {
            if ts <= window_start {
                entries.pop_front();
            } else {
                break;
            }
        }

        if entries.len() >= self.limit_per_minute {
            return false;
        }
        entries.push_back(now);
        true
    }
}

#[derive(Clone)]
struct E2eeMethodHandler {
    method_id: i32,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Option<Arc<UpdatesManager>>,
    dialog_repo: Option<Arc<dyn DialogRepository>>,
    opk_low_threshold: usize,
    max_opk_per_device: usize,
    upload_rate_limiter: Arc<UploadWindowRateLimiter>,
    /// Identity key replacement cooldown in seconds (0 = disabled).
    idk_replacement_cooldown_secs: i64,
}

impl E2eeMethodHandler {
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn new(
        method_id: i32,
        storage: Arc<dyn ServerStorage>,
        updates_manager: Option<Arc<UpdatesManager>>,
        dialog_repo: Option<Arc<dyn DialogRepository>>,
        opk_low_threshold: usize,
        max_opk_per_device: usize,
        upload_rate_limiter: Arc<UploadWindowRateLimiter>,
        idk_replacement_cooldown_secs: i64,
    ) -> Self {
        Self {
            method_id,
            storage,
            updates_manager,
            dialog_repo,
            opk_low_threshold,
            max_opk_per_device,
            upload_rate_limiter,
            idk_replacement_cooldown_secs,
        }
    }

    fn emit_opk_low_update(
        &self,
        app_id: i64,
        target_user_id: i64,
        device_id: &str,
        remaining_count: u32,
    ) {
        let Some(updates_manager) = &self.updates_manager else {
            return;
        };
        let qts_snapshot = updates_manager.next_qts_for_app_user(app_id, target_user_id);
        let update = UkUpdate {
            kind: Some(uk_update::Kind::UpdateServiceNotification(
                UpdateServiceNotificationCtor {
                    popup: Some(false),
                    invert_media: None,
                    inbox_date: Some(now_ts() as i32),
                    r#type: "e2ee.opk_low".to_string(),
                    message: format!(
                        "{{\"event\":\"updateOPKLow\",\"app_id\":{},\"device_id\":\"{}\",\"remaining_count\":{}}}",
                        app_id, device_id, remaining_count
                    ),
                    media: Some(MessageMedia {
                        kind: Some(message_media::Kind::MessageMediaEmpty(
                            MessageMediaEmptyCtor {},
                        )),
                    }),
                    entities: Vec::new(),
                },
            )),
        };
        let parsed_device_id = numeric_device_id_from_string(device_id);
        updates_manager.record_qts_update_and_push_for_app_device(
            app_id,
            target_user_id,
            parsed_device_id,
            qts_snapshot.qts,
            0,
            update,
        );
        self.upsert_service_notification_dialog(app_id, target_user_id, qts_snapshot.qts);
        info!(
            app_id,
            user_id = target_user_id,
            device_id = %mask_device_id_for_log(device_id),
            numeric_device_id = parsed_device_id,
            qts = qts_snapshot.qts,
            remaining_count,
            "e2ee.opk_low update queued"
        );
    }

    fn upsert_service_notification_dialog(&self, app_id: i64, owner_user_id: i64, qts: i64) {
        let Some(dialog_repo) = &self.dialog_repo else {
            return;
        };
        let now = now_ts();
        let existing = match dialog_repo.get_dialog_for_owner(
            app_id,
            Some(owner_user_id),
            SERVICE_NOTIFICATION_PEER_TYPE,
            SERVICE_NOTIFICATION_PEER_ID,
        ) {
            Ok(value) => value,
            Err(err) => {
                warn!(
                    app_id,
                    owner_user_id,
                    peer_id = SERVICE_NOTIFICATION_PEER_ID,
                    error = %err,
                    "failed to load e2ee service notification dialog"
                );
                return;
            }
        };
        let mut dialog = existing.unwrap_or(DialogData {
            app_id,
            owner_user_id: Some(owner_user_id),
            peer_type: SERVICE_NOTIFICATION_PEER_TYPE.to_string(),
            peer_id: SERVICE_NOTIFICATION_PEER_ID,
            top_message: 0,
            read_inbox_max: 0,
            unread_count: 0,
            pts: 0,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            updated_at: now,
        });
        dialog.top_message = dialog.top_message.max(qts);
        dialog.pts = dialog.pts.max(qts);
        dialog.unread_count = dialog.unread_count.saturating_add(1);
        dialog.updated_at = now;
        if let Err(err) = dialog_repo.upsert_dialog(&dialog) {
            warn!(
                app_id,
                owner_user_id,
                peer_id = SERVICE_NOTIFICATION_PEER_ID,
                error = %err,
                "failed to upsert e2ee service notification dialog"
            );
        }
    }

    fn handle_upload_identity_key(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let user_id = require_user_id(context)?;
        let req: E2eeUploadIdentityKeyRequest = decode_request(params)?;
        debug!(
            app_id,
            user_id,
            force_replace = req.force_replace,
            "e2ee.uploadIdentityKey request received"
        );
        let identity_key = req
            .identity_key
            .ok_or_else(|| bad_request("identity_key is required"))?;
        validate_identity_key(&identity_key)?;

        let key = identity_store_key(app_id, user_id);
        let existing = load_json::<StoredIdentityKey>(&self.storage, &key)?;
        if existing.is_some() && !req.force_replace {
            return Err(ProtocolError::RpcError {
                code: 409,
                message: "identity key already exists".to_string(),
            });
        }

        // Enforce replacement cooldown: prevent rapid force_replace attacks (G-01)
        if let Some(ref existing_key) = existing {
            if req.force_replace && self.idk_replacement_cooldown_secs > 0 {
                let now = now_ts();
                let cooldown_until = existing_key.replaced_at + self.idk_replacement_cooldown_secs;
                if existing_key.replaced_at > 0 && now < cooldown_until {
                    let remaining = cooldown_until - now;
                    warn!(
                        app_id,
                        user_id,
                        cooldown_remaining = remaining,
                        "e2ee.uploadIdentityKey replacement cooldown active"
                    );
                    return Err(ProtocolError::RpcError {
                        code: 429,
                        message: format!("E2EE_IDK_REPLACEMENT_FLOOD_WAIT_{}", remaining),
                    });
                }
            }
        }

        let replaced_existing = existing.is_some() && req.force_replace;
        if replaced_existing {
            clear_user_device_records(&self.storage, app_id, user_id)?;
        }

        let record = StoredIdentityKey {
            ed25519_public_key: identity_key.ed25519_public_key,
            x25519_public_key: identity_key.x25519_public_key,
            registration_id: identity_key.registration_id,
            updated_at: now_ts(),
            replaced_at: if replaced_existing { now_ts() } else { 0 },
        };
        save_json(&self.storage, &key, &record)?;

        info!(
            app_id,
            user_id,
            replaced_existing,
            registration_id = record.registration_id,
            "e2ee.uploadIdentityKey success"
        );
        Ok(E2eeUploadIdentityKeyResponse {
            success: true,
            replaced_existing,
        }
        .encode_to_vec())
    }

    fn handle_check_identity_key(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let user_id = require_user_id(context)?;
        let _: E2eeCheckIdentityKeyRequest = decode_request(params)?;
        debug!(app_id, user_id, "e2ee.checkIdentityKey request received");

        let record =
            load_json::<StoredIdentityKey>(&self.storage, &identity_store_key(app_id, user_id))?;
        let response = match record {
            Some(identity_key) => E2eeCheckIdentityKeyResponse {
                exists: true,
                registration_id: identity_key.registration_id,
            },
            None => E2eeCheckIdentityKeyResponse {
                exists: false,
                registration_id: 0,
            },
        };
        info!(
            app_id,
            user_id,
            exists = response.exists,
            registration_id = response.registration_id,
            "e2ee.checkIdentityKey success"
        );

        Ok(response.encode_to_vec())
    }

    fn handle_upload_signed_prekey(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let user_id = require_user_id(context)?;
        let req: E2eeUploadSignedPreKeyRequest = decode_request(params)?;
        let device_id = normalize_device_id(&req.device_id)?;
        let masked_device_id = mask_device_id_for_log(&device_id);
        debug!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            "e2ee.uploadSignedPreKey request received"
        );

        if load_json::<StoredIdentityKey>(&self.storage, &identity_store_key(app_id, user_id))?
            .is_none()
        {
            return Err(ProtocolError::RpcError {
                code: 412,
                message: "identity key not uploaded".to_string(),
            });
        }

        let signed_prekey = req
            .signed_prekey
            .ok_or_else(|| bad_request("signed_prekey is required"))?;
        validate_signed_prekey(&signed_prekey)?;

        let record = StoredSignedPreKey {
            key_id: signed_prekey.key_id,
            public_key: signed_prekey.public_key,
            signature: signed_prekey.signature,
            timestamp: signed_prekey.timestamp,
            updated_at: now_ts(),
        };

        save_json(
            &self.storage,
            &signed_prekey_store_key(app_id, user_id, &device_id),
            &record,
        )?;
        touch_device(&self.storage, app_id, user_id, &device_id)?;

        debug!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            key_id = record.key_id,
            "e2ee.uploadSignedPreKey success"
        );
        Ok(E2eeUploadSignedPreKeyResponse { success: true }.encode_to_vec())
    }

    fn handle_upload_one_time_prekeys(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let user_id = require_user_id(context)?;
        let req: E2eeUploadOneTimePreKeysRequest = decode_request(params)?;
        let device_id = normalize_device_id(&req.device_id)?;
        let masked_device_id = mask_device_id_for_log(&device_id);
        debug!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            incoming_prekeys = req.prekeys.len(),
            "e2ee.uploadOneTimePreKeys request received"
        );

        if load_json::<StoredIdentityKey>(&self.storage, &identity_store_key(app_id, user_id))?
            .is_none()
        {
            return Err(ProtocolError::RpcError {
                code: 412,
                message: "identity key not uploaded".to_string(),
            });
        }

        let rate_limit_key = format!("{app_id}:{user_id}:{device_id}:upload_opk");
        let now = now_ts();
        if !self
            .upload_rate_limiter
            .check_and_record(rate_limit_key.as_str(), now)
        {
            warn!(
                app_id,
                user_id,
                device_id = %masked_device_id,
                "e2ee.uploadOneTimePreKeys rate limited"
            );
            return Err(ProtocolError::RpcError {
                code: 429,
                message: "E2EE_UPLOAD_OPK_FLOOD_WAIT_60".to_string(),
            });
        }

        let key = one_time_prekey_store_key(app_id, user_id, &device_id);
        let existing =
            load_json::<StoredOneTimePreKeySet>(&self.storage, &key)?.unwrap_or_default();
        let mut by_key_id: BTreeMap<u32, Vec<u8>> = existing
            .prekeys
            .into_iter()
            .map(|item| (item.key_id, item.public_key))
            .collect();

        for prekey in req.prekeys {
            validate_one_time_prekey(&prekey)?;
            by_key_id.entry(prekey.key_id).or_insert(prekey.public_key);
        }
        if by_key_id.len() > self.max_opk_per_device {
            return Err(bad_request(format!(
                "one_time_prekeys exceed max_opk_per_device ({})",
                self.max_opk_per_device
            )));
        }

        let merged = StoredOneTimePreKeySet {
            prekeys: by_key_id
                .into_iter()
                .map(|(key_id, public_key)| StoredOneTimePreKey { key_id, public_key })
                .collect(),
        };
        let total_remaining = merged.prekeys.len() as u32;

        save_json(&self.storage, &key, &merged)?;
        touch_device(&self.storage, app_id, user_id, &device_id)?;

        debug!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            total_remaining,
            "e2ee.uploadOneTimePreKeys success"
        );
        Ok(E2eeUploadOneTimePreKeysResponse {
            success: true,
            total_remaining,
        }
        .encode_to_vec())
    }

    fn handle_get_key_bundle(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let caller_id = require_user_id(context)?;
        let req: E2eeGetKeyBundleRequest = decode_request(params)?;
        debug!(
            app_id,
            caller_id,
            target_user_id = req.user_id,
            requested_device = %mask_device_id_for_log(req.device_id.as_str()),
            "e2ee.getKeyBundle request received"
        );

        if req.user_id <= 0 {
            return Err(bad_request("user_id must be positive"));
        }

        let target_user_id = req.user_id;
        let identity = match load_json::<StoredIdentityKey>(
            &self.storage,
            &identity_store_key(app_id, target_user_id),
        )? {
            Some(value) => value,
            None => {
                return Ok(E2eeGetKeyBundleResponse { bundles: vec![] }.encode_to_vec());
            }
        };

        let selected_device = req.device_id.trim().to_string();
        let caller_device_id = context.device_id().to_string();
        let target_devices = if selected_device.is_empty() {
            load_device_list(&self.storage, app_id, target_user_id)?
                .devices
                .into_iter()
                .map(|item| item.device_id)
                .collect::<Vec<_>>()
        } else {
            vec![selected_device]
        };

        let mut bundles = Vec::new();
        for device_id in target_devices {
            // G-02: Skip caller's own device when requesting own user's bundles
            if target_user_id == caller_id && device_id == caller_device_id {
                debug!(
                    app_id,
                    caller_id,
                    device_id = %mask_device_id_for_log(&device_id),
                    "e2ee.getKeyBundle: skipping caller's own device"
                );
                continue;
            }
            let spk_key = signed_prekey_store_key(app_id, target_user_id, &device_id);
            let Some(spk) = load_json::<StoredSignedPreKey>(&self.storage, &spk_key)? else {
                continue;
            };

            let (one_time_prekey, remaining_count, before_count) =
                take_one_time_prekey(&self.storage, app_id, target_user_id, &device_id)?;
            if one_time_prekey.is_some()
                && before_count > self.opk_low_threshold
                && remaining_count <= self.opk_low_threshold
            {
                self.emit_opk_low_update(
                    app_id,
                    target_user_id,
                    &device_id,
                    remaining_count as u32,
                );
            }
            let one_time_prekey = one_time_prekey.map(stored_one_time_prekey_to_proto);

            bundles.push(E2eeKeyBundle {
                user_id: target_user_id,
                device_id,
                identity_key: Some(stored_identity_to_proto(&identity)),
                signed_prekey: Some(stored_signed_prekey_to_proto(&spk)),
                one_time_prekey,
            });
        }
        info!(
            app_id,
            caller_id,
            target_user_id,
            bundle_count = bundles.len(),
            "e2ee.getKeyBundle success"
        );

        Ok(E2eeGetKeyBundleResponse { bundles }.encode_to_vec())
    }

    fn handle_get_prekey_count(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let user_id = require_user_id(context)?;
        let req: E2eeGetPreKeyCountRequest = decode_request(params)?;
        let device_id = normalize_device_id(&req.device_id)?;
        let masked_device_id = mask_device_id_for_log(&device_id);
        debug!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            "e2ee.getPreKeyCount request received"
        );

        let count = load_json::<StoredOneTimePreKeySet>(
            &self.storage,
            &one_time_prekey_store_key(app_id, user_id, &device_id),
        )?
        .map(|set| set.prekeys.len() as u32)
        .unwrap_or(0);
        info!(
            app_id,
            user_id,
            device_id = %masked_device_id,
            count,
            "e2ee.getPreKeyCount success"
        );

        Ok(E2eeGetPreKeyCountResponse { count }.encode_to_vec())
    }

    fn handle_get_devices(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let app_id = resolve_app_id(context);
        let caller_id = require_user_id(context)?;
        let req: E2eeGetDevicesRequest = decode_request(params)?;
        if req.user_id < 0 {
            return Err(bad_request("user_id must be >= 0"));
        }

        let target_user_id = if req.user_id > 0 {
            req.user_id
        } else {
            caller_id
        };
        debug!(
            app_id,
            caller_id,
            requested_user_id = req.user_id,
            target_user_id,
            "e2ee.getDevices request received"
        );
        let list = load_device_list(&self.storage, app_id, target_user_id)?;

        let mut devices = Vec::with_capacity(list.devices.len());
        for meta in list.devices {
            let has_signed_prekey = load_json::<StoredSignedPreKey>(
                &self.storage,
                &signed_prekey_store_key(app_id, target_user_id, &meta.device_id),
            )?
            .is_some();

            let one_time_prekey_count = load_json::<StoredOneTimePreKeySet>(
                &self.storage,
                &one_time_prekey_store_key(app_id, target_user_id, &meta.device_id),
            )?
            .map(|set| set.prekeys.len() as u32)
            .unwrap_or(0);

            devices.push(E2eeDeviceInfo {
                device_id: meta.device_id,
                last_active: meta.last_active,
                has_signed_prekey,
                one_time_prekey_count,
            });
        }
        info!(
            app_id,
            caller_id,
            target_user_id,
            device_count = devices.len(),
            "e2ee.getDevices success"
        );

        Ok(E2eeGetDevicesResponse { devices }.encode_to_vec())
    }
}

impl RpcHandler for E2eeMethodHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiE2eeUploadidentitykey as i32 => {
                self.handle_upload_identity_key(context, params)
            }
            x if x == ApiMethodId::ApiE2eeCheckidentitykey as i32 => {
                self.handle_check_identity_key(context, params)
            }
            x if x == ApiMethodId::ApiE2eeUploadsignedprekey as i32 => {
                self.handle_upload_signed_prekey(context, params)
            }
            x if x == ApiMethodId::ApiE2eeUploadonetimeprekeys as i32 => {
                self.handle_upload_one_time_prekeys(context, params)
            }
            x if x == ApiMethodId::ApiE2eeGetkeybundle as i32 => {
                self.handle_get_key_bundle(context, params)
            }
            x if x == ApiMethodId::ApiE2eeGetprekeycount as i32 => {
                self.handle_get_prekey_count(context, params)
            }
            x if x == ApiMethodId::ApiE2eeGetdevices as i32 => {
                self.handle_get_devices(context, params)
            }
            _ => Err(ProtocolError::RpcError {
                code: 501,
                message: "unsupported e2ee method".to_string(),
            }),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

pub fn register_e2ee_handlers_with_manager(
    registry: &mut MethodRegistry,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Option<Arc<UpdatesManager>>,
) {
    register_e2ee_handlers_with_manager_and_dialogs(registry, storage, updates_manager, None);
}

pub fn register_e2ee_handlers_with_manager_and_dialogs(
    registry: &mut MethodRegistry,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Option<Arc<UpdatesManager>>,
    dialog_repo: Option<Arc<dyn DialogRepository>>,
) {
    let opk_low_threshold = opk_low_threshold_from_env();
    let max_opk_per_device = max_opk_per_device_from_env();
    let upload_rate_limit_per_minute = upload_rate_limit_per_minute_from_env();
    let idk_replacement_cooldown_secs = idk_replacement_cooldown_secs_from_env();
    register_e2ee_handlers_with_limits_and_manager(
        registry,
        storage,
        updates_manager,
        dialog_repo,
        opk_low_threshold,
        max_opk_per_device,
        upload_rate_limit_per_minute,
        idk_replacement_cooldown_secs,
    );
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
fn register_e2ee_handlers_with_limits_and_manager(
    registry: &mut MethodRegistry,
    storage: Arc<dyn ServerStorage>,
    updates_manager: Option<Arc<UpdatesManager>>,
    dialog_repo: Option<Arc<dyn DialogRepository>>,
    opk_low_threshold: usize,
    max_opk_per_device: usize,
    upload_rate_limit_per_minute: usize,
    idk_replacement_cooldown_secs: i64,
) {
    let upload_rate_limiter = Arc::new(UploadWindowRateLimiter::new(upload_rate_limit_per_minute));
    let methods = [
        (
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            "e2ee.uploadIdentityKey",
            true,
        ),
        (
            ApiMethodId::ApiE2eeCheckidentitykey as i32,
            "e2ee.checkIdentityKey",
            false,
        ),
        (
            ApiMethodId::ApiE2eeUploadsignedprekey as i32,
            "e2ee.uploadSignedPreKey",
            true,
        ),
        (
            ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
            "e2ee.uploadOneTimePreKeys",
            true,
        ),
        (
            ApiMethodId::ApiE2eeGetkeybundle as i32,
            "e2ee.getKeyBundle",
            true,
        ),
        (
            ApiMethodId::ApiE2eeGetprekeycount as i32,
            "e2ee.getPreKeyCount",
            false,
        ),
        (
            ApiMethodId::ApiE2eeGetdevices as i32,
            "e2ee.getDevices",
            false,
        ),
    ];

    for (method_id, method_name, mutating) in methods {
        registry.register(
            MethodMeta {
                method_id,
                name: method_name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(E2eeMethodHandler::new(
                method_id,
                Arc::clone(&storage),
                updates_manager.clone(),
                dialog_repo.clone(),
                opk_low_threshold,
                max_opk_per_device,
                Arc::clone(&upload_rate_limiter),
                idk_replacement_cooldown_secs,
            )),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use im_protocol::protocol::{uk_update, updates_difference, UpdateServiceNotificationCtor};
    use im_protocol::server::InMemoryServerStorage;

    use crate::messaging::gateway::{GatewayAuditLogger, RateLimiter};
    use crate::messaging::update_state::UpdateStateManager;
    use crate::messaging::updates_handlers::UpdatesGetDifferenceHandler;
    use crate::repository::dialog_repository::{
        paginate_dialog_list, DialogData, DialogRepository,
    };

    type DialogKey = (i64, Option<i64>, String, i64);

    #[derive(Default)]
    struct E2eeTestDialogRepo {
        dialogs: Mutex<BTreeMap<DialogKey, DialogData>>,
    }

    impl DialogRepository for E2eeTestDialogRepo {
        fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()> {
            self.dialogs.lock().expect("dialog repo lock").insert(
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
                .lock()
                .expect("dialog repo lock")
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
                .lock()
                .expect("dialog repo lock")
                .get(&(app_id, owner_user_id, peer_type.to_string(), peer_id))
                .cloned())
        }

        fn get_pinned_dialogs(&self, app_id: i64, limit: i32) -> ProtocolResult<Vec<DialogData>> {
            let dialogs = self
                .dialogs
                .lock()
                .expect("dialog repo lock")
                .values()
                .filter(|dialog| dialog.app_id == app_id && dialog.pinned_order.is_some())
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, 0, limit))
        }

        fn list_dialogs_by_folder(
            &self,
            app_id: i64,
            folder_id: i32,
            limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            let dialogs = self
                .dialogs
                .lock()
                .expect("dialog repo lock")
                .values()
                .filter(|dialog| dialog.app_id == app_id && dialog.folder_id == folder_id)
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, 0, limit))
        }

        fn list_all_dialogs(
            &self,
            app_id: i64,
            offset: i32,
            limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            let dialogs = self
                .dialogs
                .lock()
                .expect("dialog repo lock")
                .values()
                .filter(|dialog| dialog.app_id == app_id)
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, offset, limit))
        }

        fn list_all_dialogs_for_owner(
            &self,
            app_id: i64,
            owner_user_id: i64,
            offset: i32,
            limit: i32,
        ) -> ProtocolResult<Vec<DialogData>> {
            let dialogs = self
                .dialogs
                .lock()
                .expect("dialog repo lock")
                .values()
                .filter(|dialog| {
                    dialog.app_id == app_id
                        && (dialog.owner_user_id == Some(owner_user_id)
                            || (dialog.owner_user_id.is_none() && dialog.peer_type != "user"))
                })
                .cloned()
                .collect::<Vec<_>>();
            Ok(paginate_dialog_list(dialogs, offset, limit))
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

        fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()> {
            self.dialogs.lock().expect("dialog repo lock").retain(
                |(_, _, stored_peer_type, stored_peer_id), dialog| {
                    !(dialog.app_id == app_id
                        && stored_peer_type == peer_type
                        && *stored_peer_id == peer_id)
                },
            );
            Ok(())
        }

        fn get_next_pinned_order(&self, _app_id: i64) -> ProtocolResult<i32> {
            Ok(1)
        }

        fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64> {
            Ok(self
                .dialogs
                .lock()
                .expect("dialog repo lock")
                .values()
                .filter(|dialog| dialog.app_id == app_id)
                .count() as i64)
        }
    }

    fn build_registry() -> MethodRegistry {
        let updates_state = Arc::new(UpdateStateManager::new());
        build_registry_with_updates_state(updates_state).0
    }

    fn build_registry_with_updates_state(
        updates_state: Arc<UpdateStateManager>,
    ) -> (MethodRegistry, Arc<UpdateStateManager>) {
        build_registry_with_updates_state_and_limits(updates_state, 25, 200, 5)
    }

    fn build_registry_with_updates_state_and_limits(
        updates_state: Arc<UpdateStateManager>,
        opk_low_threshold: usize,
        max_opk_per_device: usize,
        upload_rate_limit_per_minute: usize,
    ) -> (MethodRegistry, Arc<UpdateStateManager>) {
        build_registry_with_full_config(
            updates_state,
            opk_low_threshold,
            max_opk_per_device,
            upload_rate_limit_per_minute,
            DEFAULT_E2EE_IDK_REPLACEMENT_COOLDOWN_SECS,
        )
    }

    fn build_registry_with_full_config(
        updates_state: Arc<UpdateStateManager>,
        opk_low_threshold: usize,
        max_opk_per_device: usize,
        upload_rate_limit_per_minute: usize,
        idk_replacement_cooldown_secs: i64,
    ) -> (MethodRegistry, Arc<UpdateStateManager>) {
        let (registry, updates_state, _dialog_repo) = build_registry_with_full_config_and_dialogs(
            updates_state,
            opk_low_threshold,
            max_opk_per_device,
            upload_rate_limit_per_minute,
            idk_replacement_cooldown_secs,
        );
        (registry, updates_state)
    }

    fn build_registry_with_full_config_and_dialogs(
        updates_state: Arc<UpdateStateManager>,
        opk_low_threshold: usize,
        max_opk_per_device: usize,
        upload_rate_limit_per_minute: usize,
        idk_replacement_cooldown_secs: i64,
    ) -> (
        MethodRegistry,
        Arc<UpdateStateManager>,
        Arc<E2eeTestDialogRepo>,
    ) {
        let rate_limiter = Arc::new(RateLimiter::new(Default::default()));
        let audit_logger = Arc::new(GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        let storage: Arc<dyn ServerStorage> = Arc::new(InMemoryServerStorage::new());
        let updates_manager = Some(Arc::new(UpdatesManager::in_memory_legacy(
            updates_state.clone(),
        )));
        let dialog_repo = Arc::new(E2eeTestDialogRepo::default());
        register_e2ee_handlers_with_limits_and_manager(
            &mut registry,
            storage,
            updates_manager,
            Some(dialog_repo.clone()),
            opk_low_threshold,
            max_opk_per_device,
            upload_rate_limit_per_minute,
            idk_replacement_cooldown_secs,
        );
        (registry, updates_state, dialog_repo)
    }

    fn context(user_id: i64) -> RpcContext {
        context_with_app(user_id, 0)
    }

    fn context_with_app(user_id: i64, app_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("test-e2ee".to_string())
            .session_id(1)
            .device_id(1001)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(0)
            .timestamp(0)
            .build()
    }

    fn anonymous_context() -> RpcContext {
        RpcContext::builder()
            .connection_id("test-e2ee-anonymous".to_string())
            .session_id(1)
            .device_id(1001)
            .user_id(None)
            .app_id(Some(0))
            .request_id(1)
            .method_id(0)
            .timestamp(0)
            .build()
    }

    fn assert_rpc_error_code(error: ProtocolError, expected_code: i32) {
        match error {
            ProtocolError::RpcError { code, .. } => assert_eq!(code, expected_code),
            other => panic!("expected RpcError({expected_code}), got {other:?}"),
        }
    }

    fn make_identity(registration_id: u32) -> E2eeIdentityKey {
        E2eeIdentityKey {
            ed25519_public_key: vec![1; 32],
            x25519_public_key: vec![2; 32],
            registration_id,
        }
    }

    fn make_signed_prekey(key_id: u32) -> E2eeSignedPreKey {
        E2eeSignedPreKey {
            key_id,
            public_key: vec![3; 32],
            signature: vec![4; 64],
            timestamp: now_ts(),
        }
    }

    fn make_opk(key_id: u32) -> E2eeOneTimePreKey {
        E2eeOneTimePreKey {
            key_id,
            public_key: vec![5; 32],
        }
    }

    #[test]
    fn numeric_device_id_from_string_keeps_positive_numeric_value() {
        assert_eq!(numeric_device_id_from_string("1001"), 1001);
    }

    #[test]
    fn numeric_device_id_from_string_maps_non_numeric_to_stable_positive_value() {
        let first = numeric_device_id_from_string("opk-low-device");
        let second = numeric_device_id_from_string("opk-low-device");
        assert_eq!(first, second);
        assert!(first > 0);
    }

    #[test]
    fn e2ee_requires_authentication() {
        let registry = build_registry();
        let anon_ctx = anonymous_context();
        let request = E2eeCheckIdentityKeyRequest {};
        let result = registry.handle_request(
            &anon_ctx,
            ApiMethodId::ApiE2eeCheckidentitykey as i32,
            &request.encode_to_vec(),
        );
        let error = result.expect_err("anonymous request should be rejected");
        assert!(matches!(
            error,
            ProtocolError::AuthenticationFailed(_) | ProtocolError::RpcError { code: 401, .. }
        ));
    }

    #[test]
    fn e2ee_rejects_invalid_identity_key_lengths() {
        let registry = build_registry();
        let user_ctx = context(9201);
        let request = E2eeUploadIdentityKeyRequest {
            identity_key: Some(E2eeIdentityKey {
                ed25519_public_key: vec![1; 31],
                x25519_public_key: vec![2; 32],
                registration_id: 1,
            }),
            force_replace: false,
        };
        let result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            &request.encode_to_vec(),
        );
        let error = result.expect_err("invalid identity key should fail");
        assert_rpc_error_code(error, 400);
    }

    #[test]
    fn e2ee_rejects_blank_device_id_for_signed_prekey() {
        let registry = build_registry();
        let user_ctx = context(9202);
        let request = E2eeUploadSignedPreKeyRequest {
            device_id: "   ".to_string(),
            signed_prekey: Some(make_signed_prekey(1)),
        };
        let result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadsignedprekey as i32,
            &request.encode_to_vec(),
        );
        let error = result.expect_err("blank device_id should fail");
        assert_rpc_error_code(error, 400);
    }

    #[test]
    fn e2ee_rejects_non_positive_bundle_user_id() {
        let registry = build_registry();
        let caller_ctx = context(9203);
        let request = E2eeGetKeyBundleRequest {
            user_id: 0,
            device_id: String::new(),
        };
        let result = registry.handle_request(
            &caller_ctx,
            ApiMethodId::ApiE2eeGetkeybundle as i32,
            &request.encode_to_vec(),
        );
        let error = result.expect_err("non-positive user_id should fail");
        assert_rpc_error_code(error, 400);
    }

    #[test]
    fn e2ee_upload_identity_and_check() {
        let registry = build_registry();
        let user_ctx = context(9001);

        let upload = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(42)),
            force_replace: false,
        };
        let raw = registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &upload.encode_to_vec(),
            )
            .expect("upload identity should succeed");
        let response =
            E2eeUploadIdentityKeyResponse::decode(raw.as_slice()).expect("decode upload response");
        assert!(response.success);
        assert!(!response.replaced_existing);

        let check = E2eeCheckIdentityKeyRequest {};
        let raw = registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeCheckidentitykey as i32,
                &check.encode_to_vec(),
            )
            .expect("check identity should succeed");
        let response =
            E2eeCheckIdentityKeyResponse::decode(raw.as_slice()).expect("decode check response");
        assert!(response.exists);
        assert_eq!(response.registration_id, 42);

        let duplicate_result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            &upload.encode_to_vec(),
        );
        assert!(duplicate_result.is_err());

        let replace = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(77)),
            force_replace: true,
        };
        let raw = registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &replace.encode_to_vec(),
            )
            .expect("replace identity should succeed");
        let response =
            E2eeUploadIdentityKeyResponse::decode(raw.as_slice()).expect("decode replace response");
        assert!(response.success);
        assert!(response.replaced_existing);
    }

    #[test]
    fn e2ee_bundle_flow_consumes_one_time_prekey() {
        let registry = build_registry();
        let owner_ctx = context(7001);
        let caller_ctx = context(8002);

        let upload_identity = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(99)),
            force_replace: false,
        };
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &upload_identity.encode_to_vec(),
            )
            .expect("owner identity upload should succeed");

        let upload_spk = E2eeUploadSignedPreKeyRequest {
            device_id: "ios-main".to_string(),
            signed_prekey: Some(make_signed_prekey(1)),
        };
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &upload_spk.encode_to_vec(),
            )
            .expect("upload signed prekey should succeed");

        let upload_opk = E2eeUploadOneTimePreKeysRequest {
            device_id: "ios-main".to_string(),
            prekeys: vec![make_opk(1), make_opk(2)],
        };
        let raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &upload_opk.encode_to_vec(),
            )
            .expect("upload one-time prekeys should succeed");
        let upload_opk_resp = E2eeUploadOneTimePreKeysResponse::decode(raw.as_slice())
            .expect("decode upload opk response");
        assert_eq!(upload_opk_resp.total_remaining, 2);

        let get_bundle = E2eeGetKeyBundleRequest {
            user_id: 7001,
            device_id: "ios-main".to_string(),
        };
        let raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &get_bundle.encode_to_vec(),
            )
            .expect("get key bundle should succeed");
        let bundle_resp =
            E2eeGetKeyBundleResponse::decode(raw.as_slice()).expect("decode bundle response");
        assert_eq!(bundle_resp.bundles.len(), 1);
        assert!(bundle_resp.bundles[0].one_time_prekey.is_some());

        let get_count = E2eeGetPreKeyCountRequest {
            device_id: "ios-main".to_string(),
        };
        let raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeGetprekeycount as i32,
                &get_count.encode_to_vec(),
            )
            .expect("get prekey count should succeed");
        let count_resp =
            E2eeGetPreKeyCountResponse::decode(raw.as_slice()).expect("decode count response");
        assert_eq!(count_resp.count, 1);

        let get_devices = E2eeGetDevicesRequest { user_id: 7001 };
        let raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetdevices as i32,
                &get_devices.encode_to_vec(),
            )
            .expect("get devices should succeed");
        let devices_resp =
            E2eeGetDevicesResponse::decode(raw.as_slice()).expect("decode devices response");
        assert_eq!(devices_resp.devices.len(), 1);
        assert!(devices_resp.devices[0].has_signed_prekey);
        assert_eq!(devices_resp.devices[0].one_time_prekey_count, 1);
    }

    #[test]
    fn e2ee_get_devices_defaults_to_caller_user() {
        let registry = build_registry();
        let caller_ctx = context(9301);

        registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(101)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("identity upload should succeed");

        registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &E2eeUploadSignedPreKeyRequest {
                    device_id: "self-device".to_string(),
                    signed_prekey: Some(make_signed_prekey(7)),
                }
                .encode_to_vec(),
            )
            .expect("signed prekey upload should succeed");

        let raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetdevices as i32,
                &E2eeGetDevicesRequest { user_id: 0 }.encode_to_vec(),
            )
            .expect("get devices should succeed");
        let response = E2eeGetDevicesResponse::decode(raw.as_slice()).expect("decode devices");
        assert_eq!(response.devices.len(), 1);
        assert_eq!(response.devices[0].device_id, "self-device");
    }

    #[test]
    fn e2ee_upload_one_time_prekeys_deduplicates_key_ids() {
        let registry = build_registry();
        let owner_ctx = context(9302);
        let device_id = "ios-dedupe";

        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(202)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("identity upload should succeed");

        let first_upload_raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &E2eeUploadOneTimePreKeysRequest {
                    device_id: device_id.to_string(),
                    prekeys: vec![make_opk(1), make_opk(2)],
                }
                .encode_to_vec(),
            )
            .expect("first opk upload should succeed");
        let first_upload = E2eeUploadOneTimePreKeysResponse::decode(first_upload_raw.as_slice())
            .expect("decode first upload response");
        assert_eq!(first_upload.total_remaining, 2);

        let second_upload_raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &E2eeUploadOneTimePreKeysRequest {
                    device_id: device_id.to_string(),
                    prekeys: vec![make_opk(2), make_opk(3)],
                }
                .encode_to_vec(),
            )
            .expect("second opk upload should succeed");
        let second_upload = E2eeUploadOneTimePreKeysResponse::decode(second_upload_raw.as_slice())
            .expect("decode second upload response");
        assert_eq!(second_upload.total_remaining, 3);

        let count_raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeGetprekeycount as i32,
                &E2eeGetPreKeyCountRequest {
                    device_id: device_id.to_string(),
                }
                .encode_to_vec(),
            )
            .expect("get prekey count should succeed");
        let count = E2eeGetPreKeyCountResponse::decode(count_raw.as_slice()).expect("decode count");
        assert_eq!(count.count, 3);
    }

    #[test]
    fn e2ee_upload_one_time_prekeys_enforces_max_per_device() {
        let registry = build_registry();
        let owner_ctx = context(93021);
        let device_id = "ios-max-opk";

        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(203)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("identity upload should succeed");

        let request = E2eeUploadOneTimePreKeysRequest {
            device_id: device_id.to_string(),
            prekeys: (1..=201).map(make_opk).collect(),
        };
        let error = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &request.encode_to_vec(),
            )
            .expect_err("opk upload should exceed max limit");
        assert_rpc_error_code(error, 400);
    }

    #[test]
    fn e2ee_upload_one_time_prekeys_rate_limited() {
        let updates_state = Arc::new(UpdateStateManager::new());
        let (registry, _) = build_registry_with_updates_state_and_limits(updates_state, 25, 200, 2);
        let owner_ctx = context(93022);
        let device_id = "ios-rate-limit";

        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(204)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("identity upload should succeed");

        for _ in 0..2 {
            registry
                .handle_request(
                    &owner_ctx,
                    ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                    &E2eeUploadOneTimePreKeysRequest {
                        device_id: device_id.to_string(),
                        prekeys: vec![make_opk(1)],
                    }
                    .encode_to_vec(),
                )
                .expect("upload within limit should succeed");
        }

        let error = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &E2eeUploadOneTimePreKeysRequest {
                    device_id: device_id.to_string(),
                    prekeys: vec![make_opk(1)],
                }
                .encode_to_vec(),
            )
            .expect_err("upload above limit should fail");
        assert_rpc_error_code(error, 429);
    }

    #[test]
    fn e2ee_get_devices_rejects_negative_user_id() {
        let registry = build_registry();
        let caller_ctx = context(9303);
        let request = E2eeGetDevicesRequest { user_id: -1 };
        let result = registry.handle_request(
            &caller_ctx,
            ApiMethodId::ApiE2eeGetdevices as i32,
            &request.encode_to_vec(),
        );
        let error = result.expect_err("negative user_id should fail");
        assert_rpc_error_code(error, 400);
    }

    #[test]
    fn e2ee_force_replace_clears_device_materials() {
        let registry = build_registry();
        let owner_ctx = context(9101);
        let caller_ctx = context(9102);

        let upload_identity = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(10)),
            force_replace: false,
        };
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &upload_identity.encode_to_vec(),
            )
            .expect("owner identity upload should succeed");

        let upload_spk = E2eeUploadSignedPreKeyRequest {
            device_id: "android-a".to_string(),
            signed_prekey: Some(make_signed_prekey(1)),
        };
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &upload_spk.encode_to_vec(),
            )
            .expect("upload signed prekey should succeed");

        let upload_opk = E2eeUploadOneTimePreKeysRequest {
            device_id: "android-a".to_string(),
            prekeys: vec![make_opk(11), make_opk(12)],
        };
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &upload_opk.encode_to_vec(),
            )
            .expect("upload one-time prekeys should succeed");

        let initial_devices_raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetdevices as i32,
                &E2eeGetDevicesRequest { user_id: 9101 }.encode_to_vec(),
            )
            .expect("initial get devices should succeed");
        let initial_devices = E2eeGetDevicesResponse::decode(initial_devices_raw.as_slice())
            .expect("decode initial devices");
        assert_eq!(initial_devices.devices.len(), 1);
        assert_eq!(initial_devices.devices[0].one_time_prekey_count, 2);

        let replace_raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(20)),
                    force_replace: true,
                }
                .encode_to_vec(),
            )
            .expect("replace identity should succeed");
        let replace_resp = E2eeUploadIdentityKeyResponse::decode(replace_raw.as_slice())
            .expect("decode replace response");
        assert!(replace_resp.replaced_existing);

        let devices_raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetdevices as i32,
                &E2eeGetDevicesRequest { user_id: 9101 }.encode_to_vec(),
            )
            .expect("get devices should succeed");
        let devices_resp =
            E2eeGetDevicesResponse::decode(devices_raw.as_slice()).expect("decode devices");
        assert!(devices_resp.devices.is_empty());

        let count_raw = registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeGetprekeycount as i32,
                &E2eeGetPreKeyCountRequest {
                    device_id: "android-a".to_string(),
                }
                .encode_to_vec(),
            )
            .expect("get prekey count should succeed");
        let count_resp =
            E2eeGetPreKeyCountResponse::decode(count_raw.as_slice()).expect("decode count");
        assert_eq!(count_resp.count, 0);

        let bundle_raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &E2eeGetKeyBundleRequest {
                    user_id: 9101,
                    device_id: String::new(),
                }
                .encode_to_vec(),
            )
            .expect("get bundle should succeed");
        let bundle_resp =
            E2eeGetKeyBundleResponse::decode(bundle_raw.as_slice()).expect("decode bundle");
        assert!(bundle_resp.bundles.is_empty());
    }

    #[test]
    fn e2ee_isolated_by_app_id_scope() {
        let registry = build_registry();
        let owner_app1 = context_with_app(9401, 1);
        let owner_app2 = context_with_app(9401, 2);
        let caller_app1 = context_with_app(9402, 1);
        let caller_app2 = context_with_app(9402, 2);

        registry
            .handle_request(
                &owner_app1,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(301)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("app1 identity upload should succeed");

        registry
            .handle_request(
                &owner_app1,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &E2eeUploadSignedPreKeyRequest {
                    device_id: "app1-device".to_string(),
                    signed_prekey: Some(make_signed_prekey(1)),
                }
                .encode_to_vec(),
            )
            .expect("app1 signed prekey upload should succeed");

        registry
            .handle_request(
                &owner_app1,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &E2eeUploadOneTimePreKeysRequest {
                    device_id: "app1-device".to_string(),
                    prekeys: vec![make_opk(1)],
                }
                .encode_to_vec(),
            )
            .expect("app1 opk upload should succeed");

        let app1_bundle_raw = registry
            .handle_request(
                &caller_app1,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &E2eeGetKeyBundleRequest {
                    user_id: 9401,
                    device_id: "app1-device".to_string(),
                }
                .encode_to_vec(),
            )
            .expect("app1 caller get bundle should succeed");
        let app1_bundle = E2eeGetKeyBundleResponse::decode(app1_bundle_raw.as_slice())
            .expect("decode app1 bundle");
        assert_eq!(app1_bundle.bundles.len(), 1);

        let app2_bundle_raw = registry
            .handle_request(
                &caller_app2,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &E2eeGetKeyBundleRequest {
                    user_id: 9401,
                    device_id: "app1-device".to_string(),
                }
                .encode_to_vec(),
            )
            .expect("app2 caller get bundle should succeed");
        let app2_bundle = E2eeGetKeyBundleResponse::decode(app2_bundle_raw.as_slice())
            .expect("decode app2 bundle");
        assert!(app2_bundle.bundles.is_empty());

        let app2_check_raw = registry
            .handle_request(
                &owner_app2,
                ApiMethodId::ApiE2eeCheckidentitykey as i32,
                &E2eeCheckIdentityKeyRequest {}.encode_to_vec(),
            )
            .expect("app2 identity check should succeed");
        let app2_check = E2eeCheckIdentityKeyResponse::decode(app2_check_raw.as_slice())
            .expect("decode app2 check");
        assert!(!app2_check.exists);
    }

    #[test]
    fn e2ee_get_key_bundle_triggers_opk_low_qts_update() {
        let updates_state = Arc::new(UpdateStateManager::new());
        let (registry, updates_state, dialog_repo) =
            build_registry_with_full_config_and_dialogs(updates_state, 25, 200, 5, 86400);
        let owner_ctx = context_with_app(9501, 8);
        let caller_ctx = context_with_app(9502, 8);

        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &E2eeUploadIdentityKeyRequest {
                    identity_key: Some(make_identity(501)),
                    force_replace: false,
                }
                .encode_to_vec(),
            )
            .expect("identity upload should succeed");
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &E2eeUploadSignedPreKeyRequest {
                    device_id: "opk-low-device".to_string(),
                    signed_prekey: Some(make_signed_prekey(1)),
                }
                .encode_to_vec(),
            )
            .expect("signed prekey upload should succeed");
        registry
            .handle_request(
                &owner_ctx,
                ApiMethodId::ApiE2eeUploadonetimeprekeys as i32,
                &E2eeUploadOneTimePreKeysRequest {
                    device_id: "opk-low-device".to_string(),
                    prekeys: (1..=26).map(make_opk).collect(),
                }
                .encode_to_vec(),
            )
            .expect("opk upload should succeed");

        let bundle_raw = registry
            .handle_request(
                &caller_ctx,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &E2eeGetKeyBundleRequest {
                    user_id: 9501,
                    device_id: "opk-low-device".to_string(),
                }
                .encode_to_vec(),
            )
            .expect("get bundle should succeed");
        let bundle =
            E2eeGetKeyBundleResponse::decode(bundle_raw.as_slice()).expect("decode bundle");
        assert_eq!(bundle.bundles.len(), 1);
        assert!(bundle.bundles[0].one_time_prekey.is_some());

        let updates_handler = UpdatesGetDifferenceHandler::new(Arc::new(
            UpdatesManager::in_memory_legacy(updates_state),
        ));
        let updates_ctx = RpcContext::builder()
            .connection_id("e2ee-opk-low-updates".to_string())
            .session_id(1)
            .device_id(numeric_device_id_from_string("opk-low-device"))
            .user_id(Some(9501))
            .app_id(Some(8))
            .request_id(1)
            .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
            .timestamp(0)
            .build();
        let updates_raw = updates_handler
            .handle(
                &updates_ctx,
                &im_protocol::protocol::UpdatesGetDifferenceRequest {
                    pts: 0,
                    pts_limit: None,
                    pts_total_limit: None,
                    date: 0,
                    qts: 0,
                    qts_limit: Some(10),
                    ..Default::default()
                }
                .encode_to_vec(),
            )
            .expect("updates.getDifference should succeed");
        let updates =
            im_protocol::protocol::UpdatesGetDifferenceResponse::decode(updates_raw.as_slice())
                .expect("decode updates difference response")
                .result
                .expect("missing updates difference payload");

        let notification = match updates.kind {
            Some(updates_difference::Kind::UpdatesDifference(payload)) => {
                assert_eq!(payload.other_updates.len(), 1);
                payload.other_updates[0].clone()
            }
            other => panic!("unexpected updates difference kind: {:?}", other),
        };

        match notification.kind {
            Some(uk_update::Kind::UpdateServiceNotification(UpdateServiceNotificationCtor {
                r#type,
                message,
                ..
            })) => {
                assert_eq!(r#type, "e2ee.opk_low");
                assert!(message.contains("\"event\":\"updateOPKLow\""));
                assert!(message.contains("\"device_id\":\"opk-low-device\""));
                assert!(message.contains("\"remaining_count\":25"));
            }
            other => panic!("unexpected low-water update: {:?}", other),
        }

        let service_dialog = dialog_repo
            .get_dialog_for_owner(8, Some(9501), "user", 777_000)
            .expect("load service notification dialog")
            .expect("service notification dialog exists");
        assert_eq!(service_dialog.owner_user_id, Some(9501));
        assert!(service_dialog.top_message > 0);
        assert_eq!(service_dialog.unread_count, 1);
    }

    #[test]
    fn e2ee_idk_replacement_cooldown_enforced() {
        // Use a short cooldown (2 seconds) for fast test, with disabled rate-limit
        let updates_state = Arc::new(UpdateStateManager::new());
        let (registry, _) = build_registry_with_full_config(updates_state, 25, 200, 100, 2);

        let user_ctx = context(7701);

        // First upload — should succeed
        let req1 = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(1)),
            force_replace: false,
        };
        let result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            &req1.encode_to_vec(),
        );
        assert!(result.is_ok(), "first upload should succeed");

        // Force replace — should succeed (no prior replacement)
        let req2 = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(2)),
            force_replace: true,
        };
        let result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            &req2.encode_to_vec(),
        );
        assert!(result.is_ok(), "first force_replace should succeed");

        // Immediate second force replace — should be blocked by cooldown
        let req3 = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(3)),
            force_replace: true,
        };
        let result = registry.handle_request(
            &user_ctx,
            ApiMethodId::ApiE2eeUploadidentitykey as i32,
            &req3.encode_to_vec(),
        );
        let err = result.expect_err("second force_replace within cooldown should fail");
        assert_rpc_error_code(err, 429);
    }

    #[test]
    fn e2ee_get_key_bundle_excludes_self_device() {
        let registry = build_registry();
        let user_id = 7801i64;
        // Build context with device_id=1001 (matching the context helper)
        let user_ctx = context(user_id);

        // Upload identity key
        let upload_idk = E2eeUploadIdentityKeyRequest {
            identity_key: Some(make_identity(100)),
            force_replace: false,
        };
        registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeUploadidentitykey as i32,
                &upload_idk.encode_to_vec(),
            )
            .expect("upload idk should succeed");

        // Upload SPK for device "1001" (matches caller's device_id)
        let upload_spk_self = E2eeUploadSignedPreKeyRequest {
            device_id: "1001".to_string(),
            signed_prekey: Some(make_signed_prekey(10)),
        };
        registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &upload_spk_self.encode_to_vec(),
            )
            .expect("upload spk for self-device should succeed");

        // Upload SPK for device "2002" (a different device)
        let upload_spk_other = E2eeUploadSignedPreKeyRequest {
            device_id: "2002".to_string(),
            signed_prekey: Some(make_signed_prekey(20)),
        };
        registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeUploadsignedprekey as i32,
                &upload_spk_other.encode_to_vec(),
            )
            .expect("upload spk for other device should succeed");

        // Request own key bundle — should exclude device "1001"
        let get_bundle_req = E2eeGetKeyBundleRequest {
            user_id,
            device_id: String::new(), // all devices
        };
        let result = registry
            .handle_request(
                &user_ctx,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &get_bundle_req.encode_to_vec(),
            )
            .expect("getKeyBundle should succeed");
        let response = E2eeGetKeyBundleResponse::decode(result.as_slice())
            .expect("decode getKeyBundle response");

        // Only device "2002" should appear, "1001" (self-device) should be excluded
        assert_eq!(
            response.bundles.len(),
            1,
            "self-device should be excluded from bundle"
        );
        assert_eq!(response.bundles[0].device_id, "2002");

        // Request from a different user — should see all devices including "1001"
        let other_ctx = context(9999);
        let result2 = registry
            .handle_request(
                &other_ctx,
                ApiMethodId::ApiE2eeGetkeybundle as i32,
                &get_bundle_req.encode_to_vec(),
            )
            .expect("getKeyBundle from other user should succeed");
        let response2 = E2eeGetKeyBundleResponse::decode(result2.as_slice())
            .expect("decode getKeyBundle response");

        assert_eq!(
            response2.bundles.len(),
            2,
            "other user should see all devices"
        );
    }
}
