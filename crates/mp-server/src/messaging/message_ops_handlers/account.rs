//! Native account, privacy, and avatar adapters for the compatibility Wire2 catalog.

use super::*;
use crate::repository::UserEntity;
pub use mp_im::protocol::account_methods::{
    AccountChangePhoneHandler, AccountConfirmPasswordEmailHandler, AccountConfirmPhoneHandler,
    AccountGetAuthorizationsHandler, AccountGetGlobalPrivacySettingsHandler,
    AccountGetNotifySettingsHandler, AccountGetPasswordHandler, AccountGetPasswordSettingsHandler,
    AccountGetTmpPasswordHandler, AccountResendPasswordEmailHandler,
    AccountResetAuthorizationHandler, AccountResetNotifySettingsHandler,
    AccountSendChangePhoneCodeHandler, AccountSendConfirmPhoneCodeHandler,
    AccountSendVerifyEmailCodeHandler, AccountSendVerifyPhoneCodeHandler,
    AccountSetGlobalPrivacySettingsHandler, AccountUpdateNotifySettingsHandler,
    AccountUpdatePasswordSettingsHandler, AccountUpdateStatusHandler, AccountVerifyEmailHandler,
    AccountVerifyPhoneHandler,
};
use mp_im::protocol::legacy_account::{self, LegacyAccountHost};
use mp_im::protocol::legacy_photo::{self, LegacyPhotoHost};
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

impl LegacyPhotoHost for LegacyAccountAccess<'_> {
    /// Reuses the host's mapping for the legacy photo directory.
    fn photo_account_id(&self, protocol_user_id: i64) -> Option<i64> {
        self.account_id(protocol_user_id)
    }

    /// Reads the current avatar from an existing native account.
    fn read_avatar(&self, account_id: i64) -> ProtocolResult<Option<String>> {
        let user =
            block_on_repo(self.repository.find_by_id(account_id))?.ok_or_else(profile_not_found)?;
        Ok(user.avatar)
    }

    /// Writes only the avatar column through the native account repository.
    fn replace_avatar(&self, account_id: i64, avatar: String) -> ProtocolResult<()> {
        block_on_repo(self.repository.update(
            account_id,
            UpdateUserEntity {
                email: None,
                real_name: None,
                avatar: Some(avatar),
                phone: None,
                is_active: None,
                password_hash: None,
            },
        ))
        .map(|_| ())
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
    /// Delegates the legacy photo request to the shared protocol handler.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_photo::update_profile_photo(&host, context, params)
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
    /// Delegates the legacy photo request to the shared protocol handler.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_photo::upload_profile_photo(&host, context, params)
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
    /// Delegates the legacy photo request to the shared protocol handler.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_photo::upload_contact_profile_photo(&host, context, params)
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
    /// Delegates the legacy photo request to the shared protocol handler.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_photo::delete_photos(&host, context, params)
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
    /// Delegates the legacy photo request to the shared protocol handler.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let host = LegacyAccountAccess::new(&*self.user_repo, &self.connection_manager);
        legacy_photo::get_user_photos(&host, context, params)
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
