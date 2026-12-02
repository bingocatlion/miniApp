//! Compatibility account registration and storage-independent handlers.

use std::time::Duration;

use im_protocol::protocol::{
    account_tmp_password, AccountChangePhoneRequest, AccountConfirmPasswordEmailRequest,
    AccountConfirmPhoneRequest, AccountGetAuthorizationsRequest,
    AccountGetGlobalPrivacySettingsRequest, AccountGetNotifySettingsRequest,
    AccountGetPasswordRequest, AccountGetPasswordSettingsRequest, AccountGetTmpPasswordRequest,
    AccountGetTmpPasswordResponse, AccountResendPasswordEmailRequest,
    AccountResetAuthorizationRequest, AccountResetNotifySettingsRequest,
    AccountSendChangePhoneCodeRequest, AccountSendConfirmPhoneCodeRequest,
    AccountSendVerifyEmailCodeRequest, AccountSendVerifyPhoneCodeRequest,
    AccountSetGlobalPrivacySettingsRequest, AccountTmpPassword, AccountTmpPasswordCtor,
    AccountUpdateNotifySettingsRequest, AccountUpdatePasswordSettingsRequest,
    AccountUpdateStatusRequest, AccountVerifyEmailRequest, AccountVerifyPhoneRequest, ApiMethodId,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use crate::routing::MethodMeta;

use super::{
    contacts::blocked_entry, legacy_account::require_legacy_caller,
    legacy_photo::LegacyPhotoHandlers, user_state_mutation_pending,
};

/// Native account operations injected by the compatibility host.
pub struct CompatibilityAccountHandlers {
    pub update_profile: Box<dyn RpcHandler>,
    pub check_username: Box<dyn RpcHandler>,
    pub update_username: Box<dyn RpcHandler>,
    pub delete_account: Box<dyn RpcHandler>,
    pub photos: LegacyPhotoHandlers,
    pub set_privacy: Box<dyn RpcHandler>,
    pub get_privacy: Box<dyn RpcHandler>,
    pub get_blocked: Box<dyn RpcHandler>,
    pub get_full_user: Box<dyn RpcHandler>,
}

impl CompatibilityAccountHandlers {
    /// Returns the historical account catalog with the native adapters in their original order.
    pub fn entries(self) -> Vec<(MethodMeta, Box<dyn RpcHandler>)> {
        use ApiMethodId::*;
        let mut entries = Vec::with_capacity(35);
        entries.extend([
            account_entry(
                ApiAccountUpdateprofile,
                "account.updateProfile",
                true,
                self.update_profile,
            ),
            AccountUpdateStatusHandler::entry(),
            account_entry(
                ApiAccountCheckusername,
                "account.checkUsername",
                false,
                self.check_username,
            ),
            account_entry(
                ApiAccountUpdateusername,
                "account.updateUsername",
                true,
                self.update_username,
            ),
            account_entry(
                ApiAccountDeleteaccount,
                "account.deleteAccount",
                true,
                self.delete_account,
            ),
        ]);
        entries.extend(self.photos.entries());
        entries.extend([
            account_entry(
                ApiAccountSetprivacy,
                "account.setPrivacy",
                true,
                self.set_privacy,
            ),
            account_entry(
                ApiAccountGetprivacy,
                "account.getPrivacy",
                false,
                self.get_privacy,
            ),
            blocked_entry(self.get_blocked),
            AccountUpdateNotifySettingsHandler::entry(),
            AccountGetNotifySettingsHandler::entry(),
            AccountResetNotifySettingsHandler::entry(),
            AccountGetGlobalPrivacySettingsHandler::entry(),
            AccountSetGlobalPrivacySettingsHandler::entry(),
            AccountGetAuthorizationsHandler::entry(),
            AccountResetAuthorizationHandler::entry(),
            AccountGetPasswordHandler::entry(),
            AccountGetPasswordSettingsHandler::entry(),
            AccountUpdatePasswordSettingsHandler::entry(),
            account_entry(
                ApiAccountGettmppassword,
                "account.getTmpPassword",
                false,
                Box::new(AccountGetTmpPasswordHandler::new()),
            ),
            AccountConfirmPasswordEmailHandler::entry(),
            AccountResendPasswordEmailHandler::entry(),
            AccountSendChangePhoneCodeHandler::entry(),
            AccountChangePhoneHandler::entry(),
            AccountSendConfirmPhoneCodeHandler::entry(),
            AccountConfirmPhoneHandler::entry(),
            AccountSendVerifyPhoneCodeHandler::entry(),
            AccountVerifyPhoneHandler::entry(),
            AccountSendVerifyEmailCodeHandler::entry(),
            AccountVerifyEmailHandler::entry(),
            account_entry(
                ApiUsersGetfulluser,
                "users.getFullUser",
                false,
                self.get_full_user,
            ),
        ]);
        entries
    }
}

/// Builds an authenticated account route with the established metadata.
fn account_entry(
    id: ApiMethodId,
    name: &'static str,
    mutating: bool,
    handler: Box<dyn RpcHandler>,
) -> (MethodMeta, Box<dyn RpcHandler>) {
    (
        MethodMeta {
            method_id: id as i32,
            name: name.into(),
            mutating,
            requires_auth: true,
            revoke_time_limit: None,
        },
        handler,
    )
}

// These methods share authentication, decoding, and the legacy state-unavailable reply.
// Each row supplies its original request schema and registration metadata.
macro_rules! unavailable_account_method {
    ($handler:ident, $request:ident, $id:ident, $name:literal, $mutating:literal) => {
        #[doc = concat!("Compatibility handler for ", $name, ".")]
        #[derive(Default)]
        pub struct $handler;

        impl $handler {
            /// Creates the compatibility handler.
            pub fn new() -> Self {
                Self
            }

            /// Registers this method with its original metadata.
            fn entry() -> (MethodMeta, Box<dyn RpcHandler>) {
                account_entry(ApiMethodId::$id, $name, $mutating, Box::new(Self))
            }
        }

        impl RpcHandler for $handler {
            /// Validates authentication and the request schema before returning 501.
            fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
                context
                    .user_id()
                    .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))?;
                $request::decode(params)
                    .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
                Err(user_state_mutation_pending($name))
            }

            /// Returns the existing wire method ID.
            fn method_id(&self) -> i32 {
                ApiMethodId::$id as i32
            }

            /// Returns the existing compatibility deadline.
            fn timeout(&self) -> Duration {
                Duration::from_secs(5)
            }
        }
    };
}

unavailable_account_method!(
    AccountUpdateStatusHandler,
    AccountUpdateStatusRequest,
    ApiAccountUpdatestatus,
    "account.updateStatus",
    true
);
unavailable_account_method!(
    AccountSendChangePhoneCodeHandler,
    AccountSendChangePhoneCodeRequest,
    ApiAccountSendchangephonecode,
    "account.sendChangePhoneCode",
    true
);
unavailable_account_method!(
    AccountChangePhoneHandler,
    AccountChangePhoneRequest,
    ApiAccountChangephone,
    "account.changePhone",
    true
);
unavailable_account_method!(
    AccountSendConfirmPhoneCodeHandler,
    AccountSendConfirmPhoneCodeRequest,
    ApiAccountSendconfirmphonecode,
    "account.sendConfirmPhoneCode",
    true
);
unavailable_account_method!(
    AccountConfirmPhoneHandler,
    AccountConfirmPhoneRequest,
    ApiAccountConfirmphone,
    "account.confirmPhone",
    true
);
unavailable_account_method!(
    AccountSendVerifyPhoneCodeHandler,
    AccountSendVerifyPhoneCodeRequest,
    ApiAccountSendverifyphonecode,
    "account.sendVerifyPhoneCode",
    true
);
unavailable_account_method!(
    AccountVerifyPhoneHandler,
    AccountVerifyPhoneRequest,
    ApiAccountVerifyphone,
    "account.verifyPhone",
    true
);
unavailable_account_method!(
    AccountSendVerifyEmailCodeHandler,
    AccountSendVerifyEmailCodeRequest,
    ApiAccountSendverifyemailcode,
    "account.sendVerifyEmailCode",
    true
);
unavailable_account_method!(
    AccountVerifyEmailHandler,
    AccountVerifyEmailRequest,
    ApiAccountVerifyemail,
    "account.verifyEmail",
    true
);
unavailable_account_method!(
    AccountUpdateNotifySettingsHandler,
    AccountUpdateNotifySettingsRequest,
    ApiAccountUpdatenotifysettings,
    "account.updateNotifySettings",
    true
);
unavailable_account_method!(
    AccountGetNotifySettingsHandler,
    AccountGetNotifySettingsRequest,
    ApiAccountGetnotifysettings,
    "account.getNotifySettings",
    false
);
unavailable_account_method!(
    AccountResetNotifySettingsHandler,
    AccountResetNotifySettingsRequest,
    ApiAccountResetnotifysettings,
    "account.resetNotifySettings",
    true
);
unavailable_account_method!(
    AccountGetGlobalPrivacySettingsHandler,
    AccountGetGlobalPrivacySettingsRequest,
    ApiAccountGetglobalprivacysettings,
    "account.getGlobalPrivacySettings",
    false
);
unavailable_account_method!(
    AccountSetGlobalPrivacySettingsHandler,
    AccountSetGlobalPrivacySettingsRequest,
    ApiAccountSetglobalprivacysettings,
    "account.setGlobalPrivacySettings",
    true
);
unavailable_account_method!(
    AccountGetAuthorizationsHandler,
    AccountGetAuthorizationsRequest,
    ApiAccountGetauthorizations,
    "account.getAuthorizations",
    false
);
unavailable_account_method!(
    AccountResetAuthorizationHandler,
    AccountResetAuthorizationRequest,
    ApiAccountResetauthorization,
    "account.resetAuthorization",
    true
);
unavailable_account_method!(
    AccountGetPasswordHandler,
    AccountGetPasswordRequest,
    ApiAccountGetpassword,
    "account.getPassword",
    false
);
unavailable_account_method!(
    AccountGetPasswordSettingsHandler,
    AccountGetPasswordSettingsRequest,
    ApiAccountGetpasswordsettings,
    "account.getPasswordSettings",
    false
);
unavailable_account_method!(
    AccountUpdatePasswordSettingsHandler,
    AccountUpdatePasswordSettingsRequest,
    ApiAccountUpdatepasswordsettings,
    "account.updatePasswordSettings",
    true
);
unavailable_account_method!(
    AccountConfirmPasswordEmailHandler,
    AccountConfirmPasswordEmailRequest,
    ApiAccountConfirmpasswordemail,
    "account.confirmPasswordEmail",
    true
);
unavailable_account_method!(
    AccountResendPasswordEmailHandler,
    AccountResendPasswordEmailRequest,
    ApiAccountResendpasswordemail,
    "account.resendPasswordEmail",
    true
);

/// Supplies the historical temporary-password response for verified legacy accounts.
#[derive(Default)]
pub struct AccountGetTmpPasswordHandler;

impl AccountGetTmpPasswordHandler {
    /// Creates the compatibility handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for AccountGetTmpPasswordHandler {
    /// Preserves the legacy response after checking scope and request fields.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let caller = require_legacy_caller(context, || {
            user_state_mutation_pending("account.getTmpPassword")
        })?;
        let request = AccountGetTmpPasswordRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        if request.password.is_none() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "password proof is required".into(),
            });
        }
        if request.period <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "period must be positive".into(),
            });
        }

        let now = chrono::Utc::now().timestamp();
        let valid_until = now
            .saturating_add(i64::from(request.period))
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let result = AccountTmpPassword {
            kind: Some(account_tmp_password::Kind::AccountTmpPassword(
                AccountTmpPasswordCtor {
                    tmp_password: legacy_tmp_password_bytes(caller),
                    valid_until,
                },
            )),
        };
        tracing::debug!("produced legacy temporary-password response");
        Ok(AccountGetTmpPasswordResponse {
            result: Some(result),
        }
        .encode_to_vec())
    }

    /// Returns the existing wire method ID.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountGettmppassword as i32
    }

    /// Returns the existing compatibility deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Produces the historical wire payload without registering an authorization.
fn legacy_tmp_password_bytes(user_id: i64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(32);
    bytes.extend_from_slice(&user_id.to_be_bytes());
    bytes.extend_from_slice(
        &chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_default()
            .to_be_bytes(),
    );
    bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes
}
