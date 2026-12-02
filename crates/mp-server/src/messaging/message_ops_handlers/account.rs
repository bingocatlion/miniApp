//! users.getFullUser, account.* (profile, username, phone/email verification, privacy, notify, password) and photos.* handlers.
//!
//! Split out of `message_ops_handlers.rs` (Phase 2 refactor, no behavior change).

use super::*;
use crate::repository::UserEntity;
use mp_im::protocol::legacy_account::{self, LegacyAccountHost};
use mp_im::protocol::privacy::{get_privacy, set_privacy, PrivacyStore, StoredPrivacyRule};
use mp_im::protocol::user_profile::{
    get_compatible_full_user, profile_not_found, FullUserHost, LegacyImUserProfile,
    PlatformImUserProfile,
};

pub struct UsersGetFullUserHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl UsersGetFullUserHandler {
    /// Creates a new `UsersGetFullUserHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl FullUserHost for UsersGetFullUserHandler {
    /// Reads the platform projection through the native repository.
    fn read_platform_profile(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        target: i64,
    ) -> ProtocolResult<Option<PlatformImUserProfile>> {
        block_on_repo(
            self.user_repo
                .find_platform_im_profile(tenant_id, app_id, target),
        )
    }

    /// Uses the legacy mapping for connections without a verified platform binding.
    fn read_legacy_profile(&self, target: i64) -> ProtocolResult<LegacyImUserProfile> {
        let id = resolve_business_user_id(&self.connection_manager, target)?;
        let user = block_on_repo(self.user_repo.find_by_id(id))?.ok_or_else(profile_not_found)?;
        Ok(legacy_profile(user))
    }

    /// Limits platform presence to verified connections in the same application.
    fn is_profile_online(&self, target: i64, app_id: Option<i64>) -> bool {
        match app_id {
            Some(app) => self
                .connection_manager
                .get_connected_user_ids_for_app(app)
                .contains(&target),
            None => is_protocol_user_online(&self.connection_manager, target),
        }
    }
}

impl RpcHandler for UsersGetFullUserHandler {
    /// Delegates decoding, scope selection, and response projection to the IM library.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        get_compatible_full_user(self, context, params, || chrono::Utc::now().timestamp())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUsersGetfulluser as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Bridges the shared account handlers to the host's original repository and directory.
struct LegacyAccountAccess<'a> {
    repository: &'a dyn UserRepository,
    connections: &'a ConnectionManager,
}

impl<'a> LegacyAccountAccess<'a> {
    /// Borrows the native account services for a single compatibility request.
    fn new(repository: &'a dyn UserRepository, connections: &'a ConnectionManager) -> Self {
        Self {
            repository,
            connections,
        }
    }
}

impl LegacyAccountHost for LegacyAccountAccess<'_> {
    /// Resolves a legacy business ID through the authenticated connection mapping.
    fn account_id(&self, protocol_user_id: i64) -> Option<i64> {
        self.connections
            .get_user_id_by_protocol_id(protocol_user_id)
    }

    /// Returns the owner from the original global legacy username directory.
    fn username_owner(&self, username: &str) -> ProtocolResult<Option<i64>> {
        block_on_repo(self.repository.find_by_username_global(username))
            .map(|user| user.map(|user| user.id))
    }

    /// Reads the stored display fields for a mapped business ID.
    fn read_profile(&self, account_id: i64) -> ProtocolResult<Option<LegacyImUserProfile>> {
        block_on_repo(self.repository.find_by_id(account_id)).map(|user| user.map(legacy_profile))
    }

    /// Updates only the real name through the original account repository.
    fn write_display_name(
        &self,
        account_id: i64,
        display_name: String,
    ) -> ProtocolResult<LegacyImUserProfile> {
        block_on_repo(self.repository.update(
            account_id,
            UpdateUserEntity {
                email: None,
                real_name: Some(display_name),
                avatar: None,
                phone: None,
                is_active: None,
                password_hash: None,
            },
        ))
        .map(legacy_profile)
    }

    /// Uses the repository to apply legacy username uniqueness rules and persist the update.
    fn write_username(
        &self,
        account_id: i64,
        username: &str,
    ) -> ProtocolResult<LegacyImUserProfile> {
        block_on_repo(self.repository.update_username(account_id, username)).map(legacy_profile)
    }

    /// Soft-deletes the native account.
    fn soft_delete_account(&self, account_id: i64) -> ProtocolResult<()> {
        block_on_repo(self.repository.soft_delete(account_id))
    }

    /// Clears the directory only after the native delete succeeds.
    fn clear_deleted_account(&self, account_id: i64) {
        self.connections.unregister_connection(account_id);
        self.connections.remove_protocol_user_id(account_id);
    }

    /// Uses the original local presence projection for legacy accounts.
    fn is_online(&self, protocol_user_id: i64) -> bool {
        is_protocol_user_online(self.connections, protocol_user_id)
    }
}

/// Keeps the portable reply limited to the legacy account display fields.
fn legacy_profile(user: UserEntity) -> LegacyImUserProfile {
    LegacyImUserProfile {
        username: user.username,
        real_name: user.real_name,
    }
}

pub struct AccountUpdateProfileHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl AccountUpdateProfileHandler {
    /// Creates a new `AccountUpdateProfileHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for AccountUpdateProfileHandler {
    /// Executes the shared RPC against the native legacy account services.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_account::update_profile(&host, context, params, || chrono::Utc::now().timestamp())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountUpdateprofile as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountUpdateStatusHandler;

impl AccountUpdateStatusHandler {
    /// Creates a new `AccountUpdateStatusHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountUpdateStatusHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountUpdateStatusRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.updateStatus"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountUpdatestatus as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct AccountCheckUsernameHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl AccountCheckUsernameHandler {
    /// Creates a new `AccountCheckUsernameHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for AccountCheckUsernameHandler {
    /// Executes the shared RPC against the native legacy account services.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_account::check_username(&host, context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountCheckusername as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct AccountUpdateUsernameHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl AccountUpdateUsernameHandler {
    /// Creates a new `AccountUpdateUsernameHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for AccountUpdateUsernameHandler {
    /// Executes the shared RPC against the native legacy account services.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_account::update_username(&host, context, params, || chrono::Utc::now().timestamp())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountUpdateusername as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct AccountDeleteAccountHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl AccountDeleteAccountHandler {
    /// Creates a new `AccountDeleteAccountHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for AccountDeleteAccountHandler {
    /// Executes the shared RPC against the native legacy account services.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_account::delete_account(&host, context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountDeleteaccount as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountSendChangePhoneCodeHandler;

impl AccountSendChangePhoneCodeHandler {
    /// Creates a new `AccountSendChangePhoneCodeHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountSendChangePhoneCodeHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountSendChangePhoneCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.sendChangePhoneCode"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSendchangephonecode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountChangePhoneHandler;

impl AccountChangePhoneHandler {
    /// Creates a new `AccountChangePhoneHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountChangePhoneHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountChangePhoneRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.changePhone"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountChangephone as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountSendConfirmPhoneCodeHandler;

impl AccountSendConfirmPhoneCodeHandler {
    /// Creates a new `AccountSendConfirmPhoneCodeHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountSendConfirmPhoneCodeHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountSendConfirmPhoneCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.sendConfirmPhoneCode"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSendconfirmphonecode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountConfirmPhoneHandler;

impl AccountConfirmPhoneHandler {
    /// Creates a new `AccountConfirmPhoneHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountConfirmPhoneHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountConfirmPhoneRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.confirmPhone"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountConfirmphone as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountSendVerifyPhoneCodeHandler;

impl AccountSendVerifyPhoneCodeHandler {
    /// Creates a new `AccountSendVerifyPhoneCodeHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountSendVerifyPhoneCodeHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountSendVerifyPhoneCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.sendVerifyPhoneCode"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSendverifyphonecode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountVerifyPhoneHandler;

impl AccountVerifyPhoneHandler {
    /// Creates a new `AccountVerifyPhoneHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountVerifyPhoneHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountVerifyPhoneRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.verifyPhone"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountVerifyphone as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountSendVerifyEmailCodeHandler;

impl AccountSendVerifyEmailCodeHandler {
    /// Creates a new `AccountSendVerifyEmailCodeHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountSendVerifyEmailCodeHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountSendVerifyEmailCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.sendVerifyEmailCode"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSendverifyemailcode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountVerifyEmailHandler;

impl AccountVerifyEmailHandler {
    /// Creates a new `AccountVerifyEmailHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountVerifyEmailHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountVerifyEmailRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.verifyEmail"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountVerifyemail as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct PhotosUpdateProfilePhotoHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl PhotosUpdateProfilePhotoHandler {
    /// Creates a new `PhotosUpdateProfilePhotoHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for PhotosUpdateProfilePhotoHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = PhotosUpdateProfilePhotoRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let input_photo = req.id.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "missing input photo".to_string(),
        })?;
        let photo_id =
            extract_input_photo_id(&input_photo).ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "invalid input photo".to_string(),
            })?;
        if photo_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "invalid photo id".to_string(),
            });
        }

        let business_user_id = resolve_business_user_id(&self.connection_manager, caller_id)?;
        let avatar = format!("photo:{}", photo_id);
        block_on_repo(self.user_repo.update(
            business_user_id,
            UpdateUserEntity {
                email: None,
                real_name: None,
                avatar: Some(avatar),
                phone: None,
                is_active: None,
                password_hash: None,
            },
        ))?;

        let resp = PhotosUpdateProfilePhotoResponse {
            result: Some(PhotosPhoto {
                kind: Some(photos_photo::Kind::PhotosPhoto(PhotosPhotoCtor {
                    photo: Some(Photo {
                        kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: photo_id })),
                    }),
                    users: vec![],
                })),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiPhotosUpdateprofilephoto as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct PhotosUploadProfilePhotoHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl PhotosUploadProfilePhotoHandler {
    /// Creates a new `PhotosUploadProfilePhotoHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for PhotosUploadProfilePhotoHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = PhotosUploadProfilePhotoRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let photo_file_id = req
            .file
            .as_ref()
            .and_then(extract_input_file_id)
            .or_else(|| req.video.as_ref().and_then(extract_input_file_id))
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "missing upload file".to_string(),
            })?;
        let photo_id = derive_photo_id_from_file_id(&photo_file_id);

        let business_user_id = resolve_business_user_id(&self.connection_manager, caller_id)?;
        let avatar = format!("photo:{}", photo_file_id);
        block_on_repo(self.user_repo.update(
            business_user_id,
            UpdateUserEntity {
                email: None,
                real_name: None,
                avatar: Some(avatar),
                phone: None,
                is_active: None,
                password_hash: None,
            },
        ))?;

        let resp = PhotosUploadProfilePhotoResponse {
            result: Some(PhotosPhoto {
                kind: Some(photos_photo::Kind::PhotosPhoto(PhotosPhotoCtor {
                    photo: Some(Photo {
                        kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: photo_id })),
                    }),
                    users: vec![],
                })),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiPhotosUploadprofilephoto as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct PhotosUploadContactProfilePhotoHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl PhotosUploadContactProfilePhotoHandler {
    /// Creates a new `PhotosUploadContactProfilePhotoHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for PhotosUploadContactProfilePhotoHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let req = PhotosUploadContactProfilePhotoRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let target_protocol_user_id = req
            .user_id
            .as_ref()
            .and_then(extract_input_user_id)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "invalid user_id".to_string(),
            })?;

        let photo_file_id = req
            .file
            .as_ref()
            .and_then(extract_input_file_id)
            .or_else(|| req.video.as_ref().and_then(extract_input_file_id))
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "missing upload file".to_string(),
            })?;
        let photo_id = derive_photo_id_from_file_id(&photo_file_id);

        let business_user_id =
            resolve_business_user_id(&self.connection_manager, target_protocol_user_id)?;
        let avatar = format!("photo:{}", photo_file_id);
        block_on_repo(self.user_repo.update(
            business_user_id,
            UpdateUserEntity {
                email: None,
                real_name: None,
                avatar: Some(avatar),
                phone: None,
                is_active: None,
                password_hash: None,
            },
        ))?;

        let resp = PhotosUploadContactProfilePhotoResponse {
            result: Some(PhotosPhoto {
                kind: Some(photos_photo::Kind::PhotosPhoto(PhotosPhotoCtor {
                    photo: Some(Photo {
                        kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id: photo_id })),
                    }),
                    users: vec![],
                })),
            }),
        };
        Ok(resp.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct PhotosDeletePhotosHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl PhotosDeletePhotosHandler {
    /// Creates a new `PhotosDeletePhotosHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for PhotosDeletePhotosHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = PhotosDeletePhotosRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let mut photo_ids = req
            .id
            .iter()
            .filter_map(extract_input_photo_id)
            .filter(|id| *id > 0)
            .collect::<Vec<_>>();
        photo_ids.sort_unstable();
        photo_ids.dedup();

        let business_user_id = resolve_business_user_id(&self.connection_manager, caller_id)?;
        if !photo_ids.is_empty() {
            let current_user = block_on_repo(self.user_repo.find_by_id(business_user_id))?
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 404,
                    message: "user not found".to_string(),
                })?;
            let current_avatar_photo_id = parse_avatar_photo_id(current_user.avatar.as_deref());
            if current_avatar_photo_id.is_some_and(|current| photo_ids.contains(&current)) {
                block_on_repo(self.user_repo.update(
                    business_user_id,
                    UpdateUserEntity {
                        email: None,
                        real_name: None,
                        avatar: Some(String::new()),
                        phone: None,
                        is_active: None,
                        password_hash: None,
                    },
                ))?;
            }
        }

        Ok(PhotosDeletePhotosResponse { result: photo_ids }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiPhotosDeletephotos as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct PhotosGetUserPhotosHandler {
    pub(super) user_repo: Arc<dyn UserRepository>,
    pub(super) connection_manager: Arc<ConnectionManager>,
}

impl PhotosGetUserPhotosHandler {
    /// Creates a new `PhotosGetUserPhotosHandler`.
    pub fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
        }
    }
}

impl RpcHandler for PhotosGetUserPhotosHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = PhotosGetUserPhotosRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let target_protocol_user_id = req
            .user_id
            .as_ref()
            .and_then(extract_input_user_id)
            .unwrap_or(caller_id);
        let business_user_id =
            resolve_business_user_id(&self.connection_manager, target_protocol_user_id)?;
        let target_user =
            block_on_repo(self.user_repo.find_by_id(business_user_id))?.ok_or_else(|| {
                ProtocolError::RpcError {
                    code: 404,
                    message: "user not found".to_string(),
                }
            })?;

        let limit = req.limit.max(0) as usize;
        let offset = req.offset.max(0) as usize;
        let max_id = req.max_id;
        let mut photo_ids = parse_avatar_photo_id(target_user.avatar.as_deref())
            .into_iter()
            .filter(|id| max_id <= 0 || *id <= max_id)
            .collect::<Vec<_>>();
        if offset > 0 {
            photo_ids.clear();
        }
        if photo_ids.len() > limit {
            photo_ids.truncate(limit);
        }

        let photos = photo_ids
            .into_iter()
            .map(|id| Photo {
                kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })),
            })
            .collect::<Vec<_>>();

        let result = PhotosPhotos {
            kind: Some(photos_photos::Kind::PhotosPhotos(PhotosPhotosCtor {
                photos,
                users: vec![User {
                    kind: Some(user::Kind::UserEmpty(UserEmptyCtor {
                        id: target_protocol_user_id,
                    })),
                }],
            })),
        };

        Ok(PhotosGetUserPhotosResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiPhotosGetuserphotos as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Bridges compatibility rules to the host's existing account repository.
struct PrivacyAccess<'a>(&'a dyn ContactRepository);

impl PrivacyStore for PrivacyAccess<'_> {
    /// Reads the original stored fields in repository order.
    fn read_rules(&self, user_id: i64, key: &str) -> ProtocolResult<Vec<StoredPrivacyRule>> {
        let rules = block_on_repo(self.0.get_privacy_rules(user_id, key))?;
        Ok(rules
            .into_iter()
            .map(|rule| StoredPrivacyRule {
                variant: rule.variant,
                user_ids: rule.user_ids,
                chat_ids: rule.chat_ids,
            })
            .collect())
    }

    /// Replaces all rules under the original account and storage key.
    fn replace_rules(
        &self,
        user_id: i64,
        key: String,
        rules: Vec<StoredPrivacyRule>,
    ) -> ProtocolResult<()> {
        let rules = rules
            .into_iter()
            .map(|rule| PrivacyRuleEntity {
                variant: rule.variant,
                user_ids: rule.user_ids,
                chat_ids: rule.chat_ids,
            })
            .collect();
        block_on_repo(self.0.set_privacy_rules(user_id, key, rules))
    }
}

pub struct AccountSetPrivacyHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl AccountSetPrivacyHandler {
    /// Creates a new `AccountSetPrivacyHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for AccountSetPrivacyHandler {
    /// Delegates validation, storage selection, and response projection.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        set_privacy(&PrivacyAccess(&*self.contact_repo), context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSetprivacy as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub struct AccountGetPrivacyHandler {
    pub(super) contact_repo: Arc<dyn ContactRepository>,
}

impl AccountGetPrivacyHandler {
    /// Creates a new `AccountGetPrivacyHandler`.
    pub fn new(contact_repo: Arc<dyn ContactRepository>) -> Self {
        Self { contact_repo }
    }
}

impl RpcHandler for AccountGetPrivacyHandler {
    /// Delegates validation, storage selection, and response projection.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        get_privacy(&PrivacyAccess(&*self.contact_repo), context, params)
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetprivacy as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountUpdateNotifySettingsHandler;

impl AccountUpdateNotifySettingsHandler {
    /// Creates a new `AccountUpdateNotifySettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountUpdateNotifySettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountUpdateNotifySettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.updateNotifySettings"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountUpdatenotifysettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetNotifySettingsHandler;

impl AccountGetNotifySettingsHandler {
    /// Creates a new `AccountGetNotifySettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetNotifySettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountGetNotifySettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.getNotifySettings"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetnotifysettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountResetNotifySettingsHandler;

impl AccountResetNotifySettingsHandler {
    /// Creates a new `AccountResetNotifySettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountResetNotifySettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountResetNotifySettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.resetNotifySettings"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountResetnotifysettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetGlobalPrivacySettingsHandler;

impl AccountGetGlobalPrivacySettingsHandler {
    /// Creates a new `AccountGetGlobalPrivacySettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetGlobalPrivacySettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountGetGlobalPrivacySettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending(
            "account.getGlobalPrivacySettings",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetglobalprivacysettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountSetGlobalPrivacySettingsHandler;

impl AccountSetGlobalPrivacySettingsHandler {
    /// Creates a new `AccountSetGlobalPrivacySettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountSetGlobalPrivacySettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountSetGlobalPrivacySettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending(
            "account.setGlobalPrivacySettings",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSetglobalprivacysettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetAuthorizationsHandler;

impl AccountGetAuthorizationsHandler {
    /// Creates a new `AccountGetAuthorizationsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetAuthorizationsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountGetAuthorizationsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.getAuthorizations"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetauthorizations as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountResetAuthorizationHandler;

impl AccountResetAuthorizationHandler {
    /// Creates a new `AccountResetAuthorizationHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountResetAuthorizationHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountResetAuthorizationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.resetAuthorization"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountResetauthorization as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetPasswordHandler;

impl AccountGetPasswordHandler {
    /// Creates a new `AccountGetPasswordHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetPasswordHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountGetPasswordRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.getPassword"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetpassword as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetPasswordSettingsHandler;

impl AccountGetPasswordSettingsHandler {
    /// Creates a new `AccountGetPasswordSettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetPasswordSettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountGetPasswordSettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.getPasswordSettings"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGetpasswordsettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountUpdatePasswordSettingsHandler;

impl AccountUpdatePasswordSettingsHandler {
    /// Creates a new `AccountUpdatePasswordSettingsHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountUpdatePasswordSettingsHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountUpdatePasswordSettingsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending(
            "account.updatePasswordSettings",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountUpdatepasswordsettings as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountGetTmpPasswordHandler;

impl AccountGetTmpPasswordHandler {
    /// Creates a new `AccountGetTmpPasswordHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetTmpPasswordHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller_id = require_user_id(context)?;
        let req = AccountGetTmpPasswordRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.password.is_none() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "password proof is required".to_string(),
            });
        }
        if req.period <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "period must be positive".to_string(),
            });
        }

        let now = now_ts();
        let valid_until = clamp_i64_to_i32(now + req.period as i64);
        let result = AccountTmpPassword {
            kind: Some(account_tmp_password::Kind::AccountTmpPassword(
                AccountTmpPasswordCtor {
                    tmp_password: generate_tmp_password_bytes(caller_id),
                    valid_until,
                },
            )),
        };
        Ok(AccountGetTmpPasswordResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGettmppassword as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountConfirmPasswordEmailHandler;

impl AccountConfirmPasswordEmailHandler {
    /// Creates a new `AccountConfirmPasswordEmailHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountConfirmPasswordEmailHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountConfirmPasswordEmailRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.confirmPasswordEmail"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountConfirmpasswordemail as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[derive(Default)]
pub struct AccountResendPasswordEmailHandler;

impl AccountResendPasswordEmailHandler {
    /// Creates a new `AccountResendPasswordEmailHandler`.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountResendPasswordEmailHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        require_user_id(context)?;
        let _req = AccountResendPasswordEmailRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(user_state_mutation_pending("account.resendPasswordEmail"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountResendpasswordemail as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
