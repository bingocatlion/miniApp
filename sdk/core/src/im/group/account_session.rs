pub struct AccountSession {
    user_id: i64,
    rpc_transport: Arc<dyn SessionRpcTransport>,
}

/// TURN configuration issued to the confirmed Wire2 device for a relay-only call.
#[cfg(feature = "p2p")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImTurnGrant {
    /// Relay endpoints from the authenticated gateway.
    pub turn_urls: Vec<String>,
    /// Username presented to the relay.
    pub turn_username: String,
    /// Credential presented to the relay. Keep it out of logs and persistent storage.
    pub turn_credential: String,
    /// Absolute expiration in Unix milliseconds.
    pub expires_at: i64,
}

const MAX_AUTHORIZATION_TTL_DAYS: i32 = 3650;
const MAX_DH_CONFIG_RANDOM_LENGTH: i32 = 256;

impl AccountSession {
    pub fn new(user_id: i64) -> Self {
        Self::with_transport(user_id, Arc::new(LocalRequestIdTransport))
    }

    pub fn with_transport(user_id: i64, rpc_transport: Arc<dyn SessionRpcTransport>) -> Self {
        Self {
            user_id,
            rpc_transport,
        }
    }

    pub fn from_runtime(user_id: i64, runtime: &ProtocolClientRuntime) -> Self {
        Self::with_transport(
            user_id,
            Arc::new(ProtocolClientRpcTransport::from_runtime(runtime)),
        )
    }

    pub fn user_id(&self) -> i64 {
        self.user_id
    }

    /// Reads the TURN grant on this account's confirmed Wire2 connection.
    #[cfg(feature = "p2p")]
    pub async fn get_wire2_turn_grant(&self) -> Result<ImTurnGrant> {
        let scope = self
            .rpc_transport
            .envelope_sync_scope()
            .filter(|scope| {
                scope.app_id > 0
                    && !scope.device_ref.is_empty()
                    && scope.account_user_id() == Some(self.user_id)
            })
            .ok_or_else(|| SdkError::Auth("TURN requires a confirmed Wire2 device".into()))?;
        tracing::debug!("requesting a TURN grant on the confirmed Wire2 connection");
        let response: protocol::P2pCallGetIceServersResponse = self
            .send_uk_request_with_response(
                ApiMethodId::ApiP2pCallgeticeservers as i32,
                protocol::P2pCallGetIceServersRequest {
                    app_id: scope.app_id,
                    account_id: self.user_id,
                },
            )
            .await?;
        if self.rpc_transport.envelope_sync_scope().as_ref() != Some(&scope) {
            return Err(SdkError::Auth(
                "confirmed Wire2 device changed during TURN grant request".into(),
            ));
        }
        if response.turn_urls.is_empty()
            || response.turn_urls.iter().any(|value| {
                !value.split_once(':').is_some_and(|(scheme, endpoint)| {
                    (scheme.eq_ignore_ascii_case("turn") || scheme.eq_ignore_ascii_case("turns"))
                        && !endpoint.trim().is_empty()
                })
            })
            || response.turn_username.trim().is_empty()
            || response.turn_credential.trim().is_empty()
        {
            return Err(SdkError::Config("a TURN relay is not configured".into()));
        }
        if response.expires_at <= crate::time::utc_now().timestamp_millis()
            || response.expires_at > 9_007_199_254_740_991
        {
            return Err(SdkError::Serialization(
                "TURN grant has an invalid expiration".into(),
            ));
        }
        tracing::debug!(turn_servers = response.turn_urls.len(), "received a TURN grant");
        Ok(ImTurnGrant {
            turn_urls: response.turn_urls,
            turn_username: response.turn_username,
            turn_credential: response.turn_credential,
            expires_at: response.expires_at,
        })
    }

    /// Pulls pending ciphertext and call state for the confirmed Wire2 device.
    #[cfg(feature = "p2p")]
    pub async fn pull_wire2_p2p_mailbox(
        &self,
        limit: u16,
    ) -> Result<crate::p2p::Wire2P2pMailboxBatch> {
        crate::p2p::Wire2P2pMailboxBatch::pull(self.rpc_transport.clone(), self.user_id, limit)
            .await
    }

    /// Opens device discovery for the currently authenticated Wire2 account.
    #[cfg(feature = "p2p")]
    pub fn wire2_call_directory(&self) -> Result<crate::p2p::Wire2CallDirectory> {
        crate::p2p::Wire2CallDirectory::new(self.rpc_transport.clone(), self.user_id)
    }

    /// Opens a call handle for one remote device using the current authenticated link.
    #[cfg(feature = "p2p")]
    pub fn wire2_p2p_call(
        &self, call_id: &str, remote: crate::p2p::P2pDeviceTarget,
    ) -> Result<crate::p2p::Wire2P2pCall> {
        crate::p2p::Wire2P2pCall::new(self.rpc_transport.clone(), self.user_id, call_id, remote)
    }

    async fn send_uk_request_with_response<T: Message, R: Message + Default>(
        &self,
        method_id: i32,
        request: T,
    ) -> Result<R> {
        let bytes = self
            .rpc_transport
            .call_with_response(method_id, request.encode_to_vec())
            .await?;
        R::decode(bytes.as_slice()).map_err(|err| {
            SdkError::Serialization(format!(
                "failed to decode account rpc response (method_id={}): {}",
                method_id, err
            ))
        })
    }

    pub async fn get_tmp_password(&self, period: i32) -> Result<TmpPasswordToken> {
        if period <= 0 {
            const CONTEXT: &str = "period must be positive";
            return Err(SdkError::InternalError(CONTEXT.into()).with_debug_context(CONTEXT));
        }
        let response: AccountGetTmpPasswordResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_GETTMPPASSWORD,
                AccountGetTmpPasswordRequest {
                    password: Some(input_check_password_empty()),
                    period,
                },
            )
            .await?;

        let result = response
            .result
            .and_then(|value| value.kind)
            .ok_or_else(|| {
                SdkError::InternalError("missing account.getTmpPassword result".into())
            })?;
        match result {
            account_tmp_password::Kind::AccountTmpPassword(AccountTmpPasswordCtor {
                tmp_password,
                valid_until,
            }) => Ok(TmpPasswordToken {
                tmp_password,
                valid_until,
            }),
        }
    }

    pub async fn confirm_password_email(&self, code: impl Into<String>) -> Result<bool> {
        let code = code.into();
        if code.trim().is_empty() {
            return Err(SdkError::InternalError("code cannot be empty".into()));
        }
        let response: AccountConfirmPasswordEmailResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_CONFIRMPASSWORDEMAIL,
                AccountConfirmPasswordEmailRequest { code },
            )
            .await?;
        Ok(response.result)
    }

    pub async fn resend_password_email(&self) -> Result<bool> {
        let response: AccountResendPasswordEmailResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_RESENDPASSWORDEMAIL,
                AccountResendPasswordEmailRequest {},
            )
            .await?;
        Ok(response.result)
    }

    pub async fn auth_send_code(
        &self,
        request: protocol::AuthSendCodeRequest,
    ) -> Result<protocol::AuthSendCodeResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.sendCode phone_number cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_SENDCODE, request)
            .await
    }

    pub async fn auth_register(
        &self,
        request: protocol::RegisterRequest,
    ) -> Result<protocol::RegisterResponse> {
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.register username cannot be empty".into(),
            ));
        }
        if request.password.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.register password cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_AUTH_REGISTER, request)
            .await
    }

    pub async fn auth_login(
        &self,
        request: protocol::LoginRequest,
    ) -> Result<protocol::LoginResponse> {
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.login username cannot be empty".into(),
            ));
        }
        if request.password.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.login password cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_AUTH_LOGIN, request)
            .await
    }

    pub async fn auth_logout(&self) -> Result<protocol::AuthLogOutResponse> {
        self.send_uk_request_with_response(API_METHOD_AUTH_LOGOUT, protocol::AuthLogOutRequest {})
            .await
    }

    pub async fn auth_refresh_token(
        &self,
        request: protocol::RefreshTokenRequest,
    ) -> Result<protocol::RefreshTokenResponse> {
        if request.refresh_token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.refreshToken refresh_token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_AUTH_REFRESH_TOKEN, request)
            .await
    }

    pub async fn auth_resend_code(
        &self,
        request: protocol::AuthResendCodeRequest,
    ) -> Result<protocol::AuthResendCodeResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.resendCode phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.resendCode phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_RESENDCODE, request)
            .await
    }

    pub async fn auth_cancel_code(
        &self,
        request: protocol::AuthCancelCodeRequest,
    ) -> Result<protocol::AuthCancelCodeResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.cancelCode phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.cancelCode phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_CANCELCODE, request)
            .await
    }

    pub async fn auth_sign_in(
        &self,
        request: protocol::AuthSignInRequest,
    ) -> Result<protocol::AuthSignInResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.signIn phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.signIn phone_code_hash cannot be empty".into(),
            ));
        }
        if request
            .phone_code
            .as_deref()
            .map(|value| value.trim().is_empty())
            .unwrap_or(true)
        {
            return Err(SdkError::InternalError(
                "auth.signIn phone_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_SIGNIN, request)
            .await
    }

    pub async fn auth_sign_up(
        &self,
        request: protocol::AuthSignUpRequest,
    ) -> Result<protocol::AuthSignUpResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.signUp phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.signUp phone_code_hash cannot be empty".into(),
            ));
        }
        if request.first_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.signUp first_name cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_SIGNUP, request)
            .await
    }

    pub async fn auth_request_password_recovery(
        &self,
    ) -> Result<protocol::AuthRequestPasswordRecoveryResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_AUTH_REQUESTPASSWORDRECOVERY,
            protocol::AuthRequestPasswordRecoveryRequest {},
        )
        .await
    }

    pub async fn auth_check_password(
        &self,
        request: protocol::AuthCheckPasswordRequest,
    ) -> Result<protocol::AuthCheckPasswordResponse> {
        if request.password.is_none() {
            return Err(SdkError::InternalError(
                "auth.checkPassword password cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_CHECKPASSWORD, request)
            .await
    }

    pub async fn auth_recover_password(
        &self,
        request: protocol::AuthRecoverPasswordRequest,
    ) -> Result<protocol::AuthRecoverPasswordResponse> {
        if request.code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.recoverPassword code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_RECOVERPASSWORD, request)
            .await
    }

    pub async fn auth_request_firebase_sms(
        &self,
        request: protocol::AuthRequestFirebaseSmsRequest,
    ) -> Result<protocol::AuthRequestFirebaseSmsResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.requestFirebaseSms phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.requestFirebaseSms phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_REQUESTFIREBASESMS, request)
            .await
    }

    pub async fn auth_reset_login_email(
        &self,
        request: protocol::AuthResetLoginEmailRequest,
    ) -> Result<protocol::AuthResetLoginEmailResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.resetLoginEmail phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.resetLoginEmail phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_RESETLOGINEMAIL, request)
            .await
    }

    pub async fn auth_report_missing_code(
        &self,
        request: protocol::AuthReportMissingCodeRequest,
    ) -> Result<protocol::AuthReportMissingCodeResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.reportMissingCode phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.reportMissingCode phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_REPORTMISSINGCODE, request)
            .await
    }

    pub async fn auth_check_paid_auth(
        &self,
        request: protocol::AuthCheckPaidAuthRequest,
    ) -> Result<protocol::AuthCheckPaidAuthResponse> {
        if request.phone_number.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.checkPaidAuth phone_number cannot be empty".into(),
            ));
        }
        if request.phone_code_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.checkPaidAuth phone_code_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_CHECKPAIDAUTH, request)
            .await
    }

    pub async fn auth_reset_authorizations(&self) -> Result<bool> {
        let response: protocol::AuthResetAuthorizationsResponse = self
            .send_uk_request_with_response(
                UK_METHOD_AUTH_RESETAUTHORIZATIONS,
                protocol::AuthResetAuthorizationsRequest {},
            )
            .await?;
        Ok(response.result)
    }

    pub async fn auth_drop_temp_auth_keys(
        &self,
        request: protocol::AuthDropTempAuthKeysRequest,
    ) -> Result<bool> {
        let response: protocol::AuthDropTempAuthKeysResponse = self
            .send_uk_request_with_response(UK_METHOD_AUTH_DROPTEMPAUTHKEYS, request)
            .await?;
        Ok(response.result)
    }

    pub async fn auth_export_authorization(
        &self,
        request: protocol::AuthExportAuthorizationRequest,
    ) -> Result<protocol::AuthExportAuthorizationResponse> {
        if request.dc_id <= 0 {
            return Err(SdkError::InternalError(
                "auth.exportAuthorization dc_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_EXPORTAUTHORIZATION, request)
            .await
    }

    pub async fn auth_import_authorization(
        &self,
        request: protocol::AuthImportAuthorizationRequest,
    ) -> Result<protocol::AuthImportAuthorizationResponse> {
        if request.id == 0 {
            return Err(SdkError::InternalError(
                "auth.importAuthorization id cannot be zero".into(),
            ));
        }
        if request.bytes.is_empty() {
            return Err(SdkError::InternalError(
                "auth.importAuthorization bytes cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_IMPORTAUTHORIZATION, request)
            .await
    }

    pub async fn auth_bind_temp_auth_key(
        &self,
        request: protocol::AuthBindTempAuthKeyRequest,
    ) -> Result<bool> {
        if request.perm_auth_key_id == 0 {
            return Err(SdkError::InternalError(
                "auth.bindTempAuthKey perm_auth_key_id cannot be zero".into(),
            ));
        }
        if request.nonce == 0 {
            return Err(SdkError::InternalError(
                "auth.bindTempAuthKey nonce cannot be zero".into(),
            ));
        }
        if request.expires_at <= 0 {
            return Err(SdkError::InternalError(
                "auth.bindTempAuthKey expires_at must be positive".into(),
            ));
        }
        if request.encrypted_message.is_empty() {
            return Err(SdkError::InternalError(
                "auth.bindTempAuthKey encrypted_message cannot be empty".into(),
            ));
        }
        let response: protocol::AuthBindTempAuthKeyResponse = self
            .send_uk_request_with_response(UK_METHOD_AUTH_BINDTEMPAUTHKEY, request)
            .await?;
        Ok(response.result)
    }

    pub async fn auth_import_bot_authorization(
        &self,
        request: protocol::AuthImportBotAuthorizationRequest,
    ) -> Result<protocol::AuthImportBotAuthorizationResponse> {
        if request.api_id <= 0 {
            return Err(SdkError::InternalError(
                "auth.importBotAuthorization api_id must be positive".into(),
            ));
        }
        if request.api_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.importBotAuthorization api_hash cannot be empty".into(),
            ));
        }
        if request.bot_auth_token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.importBotAuthorization bot_auth_token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_IMPORTBOTAUTHORIZATION, request)
            .await
    }

    pub async fn auth_export_login_token(
        &self,
        request: protocol::AuthExportLoginTokenRequest,
    ) -> Result<protocol::AuthExportLoginTokenResponse> {
        if request.api_id <= 0 {
            return Err(SdkError::InternalError(
                "auth.exportLoginToken api_id must be positive".into(),
            ));
        }
        if request.api_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.exportLoginToken api_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_EXPORTLOGINTOKEN, request)
            .await
    }

    pub async fn auth_import_login_token(
        &self,
        request: protocol::AuthImportLoginTokenRequest,
    ) -> Result<protocol::AuthImportLoginTokenResponse> {
        if request.token.is_empty() {
            return Err(SdkError::InternalError(
                "auth.importLoginToken token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_IMPORTLOGINTOKEN, request)
            .await
    }

    pub async fn auth_accept_login_token(
        &self,
        request: protocol::AuthAcceptLoginTokenRequest,
    ) -> Result<protocol::AuthAcceptLoginTokenResponse> {
        if request.token.is_empty() {
            return Err(SdkError::InternalError(
                "auth.acceptLoginToken token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_ACCEPTLOGINTOKEN, request)
            .await
    }

    pub async fn auth_check_recovery_password(
        &self,
        request: protocol::AuthCheckRecoveryPasswordRequest,
    ) -> Result<bool> {
        if request.code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.checkRecoveryPassword code cannot be empty".into(),
            ));
        }
        let response: protocol::AuthCheckRecoveryPasswordResponse = self
            .send_uk_request_with_response(UK_METHOD_AUTH_CHECKRECOVERYPASSWORD, request)
            .await?;
        Ok(response.result)
    }

    pub async fn auth_import_web_token_authorization(
        &self,
        request: protocol::AuthImportWebTokenAuthorizationRequest,
    ) -> Result<protocol::AuthImportWebTokenAuthorizationResponse> {
        info!(
            "auth.importWebTokenAuthorization request: api_id={}, api_hash_len={}, token_len={}, uid_token={}",
            request.api_id,
            request.api_hash.len(),
            request.web_auth_token.len(),
            request.web_auth_token.starts_with("uid:")
        );
        if request.api_id <= 0 {
            return Err(SdkError::InternalError(
                "auth.importWebTokenAuthorization api_id must be positive".into(),
            ));
        }
        if request.api_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.importWebTokenAuthorization api_hash cannot be empty".into(),
            ));
        }
        if request.web_auth_token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.importWebTokenAuthorization web_auth_token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_IMPORTWEBTOKENAUTHORIZATION, request)
            .await
    }

    pub async fn auth_init_passkey_login(
        &self,
        request: protocol::AuthInitPasskeyLoginRequest,
    ) -> Result<protocol::AuthInitPasskeyLoginResponse> {
        if request.api_id <= 0 {
            return Err(SdkError::InternalError(
                "auth.initPasskeyLogin api_id must be positive".into(),
            ));
        }
        if request.api_hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.initPasskeyLogin api_hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_INITPASSKEYLOGIN, request)
            .await
    }

    pub async fn auth_finish_passkey_login(
        &self,
        request: protocol::AuthFinishPasskeyLoginRequest,
    ) -> Result<protocol::AuthFinishPasskeyLoginResponse> {
        if request.credential.is_none() {
            return Err(SdkError::InternalError(
                "auth.finishPasskeyLogin credential is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_FINISHPASSKEYLOGIN, request)
            .await
    }

    pub async fn auth_verify_device(
        &self,
        request: protocol::VerifyDeviceRequest,
    ) -> Result<protocol::VerifyDeviceResponse> {
        if request.device_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "auth.verifyDevice device_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_AUTH_VERIFYDEVICE, request)
            .await
    }

    pub async fn e2ee_upload_identity_key(
        &self,
        request: protocol::E2eeUploadIdentityKeyRequest,
    ) -> Result<protocol::E2eeUploadIdentityKeyResponse> {
        let identity_key = request.identity_key.as_ref().ok_or_else(|| {
            SdkError::InternalError("e2ee.uploadIdentityKey identity_key is required".into())
        })?;
        ensure_e2ee_key_len(
            "e2ee.uploadIdentityKey",
            "identity_key.ed25519_public_key",
            &identity_key.ed25519_public_key,
            32,
        )?;
        ensure_e2ee_key_len(
            "e2ee.uploadIdentityKey",
            "identity_key.x25519_public_key",
            &identity_key.x25519_public_key,
            32,
        )?;
        if identity_key.registration_id == 0 {
            return Err(SdkError::InternalError(
                "e2ee.uploadIdentityKey identity_key.registration_id must be > 0".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_E2EE_UPLOAD_IDENTITY_KEY, request)
            .await
    }

    pub async fn e2ee_check_identity_key(&self) -> Result<protocol::E2eeCheckIdentityKeyResponse> {
        self.send_uk_request_with_response(
            API_METHOD_E2EE_CHECK_IDENTITY_KEY,
            protocol::E2eeCheckIdentityKeyRequest {},
        )
        .await
    }

    pub async fn e2ee_upload_signed_prekey(
        &self,
        mut request: protocol::E2eeUploadSignedPreKeyRequest,
    ) -> Result<protocol::E2eeUploadSignedPreKeyResponse> {
        request.device_id =
            normalize_e2ee_device_id("e2ee.uploadSignedPreKey", &request.device_id)?;
        let signed_prekey = request.signed_prekey.as_ref().ok_or_else(|| {
            SdkError::InternalError("e2ee.uploadSignedPreKey signed_prekey is required".into())
        })?;
        ensure_e2ee_key_len(
            "e2ee.uploadSignedPreKey",
            "signed_prekey.public_key",
            &signed_prekey.public_key,
            32,
        )?;
        ensure_e2ee_key_len(
            "e2ee.uploadSignedPreKey",
            "signed_prekey.signature",
            &signed_prekey.signature,
            64,
        )?;
        self.send_uk_request_with_response(API_METHOD_E2EE_UPLOAD_SIGNED_PREKEY, request)
            .await
    }

    pub async fn e2ee_upload_one_time_prekeys(
        &self,
        mut request: protocol::E2eeUploadOneTimePreKeysRequest,
    ) -> Result<protocol::E2eeUploadOneTimePreKeysResponse> {
        request.device_id =
            normalize_e2ee_device_id("e2ee.uploadOneTimePreKeys", &request.device_id)?;
        for (index, prekey) in request.prekeys.iter().enumerate() {
            ensure_e2ee_key_len(
                "e2ee.uploadOneTimePreKeys",
                format!("prekeys[{index}].public_key").as_str(),
                &prekey.public_key,
                32,
            )?;
        }
        self.send_uk_request_with_response(API_METHOD_E2EE_UPLOAD_ONE_TIME_PREKEYS, request)
            .await
    }

    pub async fn e2ee_get_key_bundle(
        &self,
        mut request: protocol::E2eeGetKeyBundleRequest,
    ) -> Result<protocol::E2eeGetKeyBundleResponse> {
        if request.user_id <= 0 {
            const CONTEXT: &str = "e2ee.getKeyBundle user_id must be positive";
            return Err(SdkError::InternalError(CONTEXT.into()).with_debug_context(CONTEXT));
        }
        request.device_id = request.device_id.trim().to_string();
        self.send_uk_request_with_response(API_METHOD_E2EE_GET_KEY_BUNDLE, request)
            .await
    }

    pub async fn e2ee_get_prekey_count(
        &self,
        device_id: impl Into<String>,
    ) -> Result<protocol::E2eeGetPreKeyCountResponse> {
        let device_id = normalize_e2ee_device_id("e2ee.getPreKeyCount", &device_id.into())?;
        self.send_uk_request_with_response(
            API_METHOD_E2EE_GET_PREKEY_COUNT,
            protocol::E2eeGetPreKeyCountRequest { device_id },
        )
        .await
    }

    pub async fn e2ee_get_devices(
        &self,
        user_id: Option<i64>,
    ) -> Result<protocol::E2eeGetDevicesResponse> {
        if user_id.is_some_and(|id| id <= 0) {
            return Err(SdkError::InternalError(
                "e2ee.getDevices user_id must be positive when provided".into(),
            ));
        }
        self.send_uk_request_with_response(
            API_METHOD_E2EE_GET_DEVICES,
            protocol::E2eeGetDevicesRequest {
                user_id: user_id.unwrap_or_default(),
            },
        )
        .await
    }

    pub async fn chat_create(
        &self,
        request: protocol::CreateChatRequest,
    ) -> Result<protocol::CreateChatResponse> {
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "chat.create title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_CHAT_CREATE, request)
            .await
    }

    pub async fn chat_get_list(
        &self,
        request: protocol::GetChatListRequest,
    ) -> Result<protocol::GetChatListResponse> {
        if request.page.is_some_and(|page| page <= 0) {
            return Err(SdkError::InternalError(
                "chat.getList page must be positive".into(),
            ));
        }
        if request.page_size.is_some_and(|page_size| page_size <= 0) {
            return Err(SdkError::InternalError(
                "chat.getList page_size must be positive".into(),
            ));
        }
        if request
            .query
            .as_deref()
            .is_some_and(|query| query.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "chat.getList query cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_CHAT_GET_LIST, request)
            .await
    }

    pub async fn chat_delete(
        &self,
        request: protocol::DeleteChatRequest,
    ) -> Result<protocol::DeleteChatResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "chat.delete chat_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_CHAT_DELETE, request)
            .await
    }

    pub async fn chat_update_settings(
        &self,
        request: protocol::UpdateChatSettingsRequest,
    ) -> Result<protocol::UpdateChatSettingsResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "chat.updateSettings chat_id must be positive".into(),
            ));
        }
        if request
            .title
            .as_deref()
            .is_some_and(|title| title.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "chat.updateSettings title cannot be empty".into(),
            ));
        }
        if request
            .description
            .as_deref()
            .is_some_and(|description| description.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "chat.updateSettings description cannot be empty".into(),
            ));
        }
        if request.title.is_none()
            && request.description.is_none()
            && request.mute.is_none()
            && request.pinned.is_none()
            && request.archived.is_none()
        {
            return Err(SdkError::InternalError(
                "chat.updateSettings must include at least one setting".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_CHAT_UPDATE_SETTINGS, request)
            .await
    }

    pub async fn chat_get_list_summary(
        &self,
        page: i32,
        page_size: i32,
        query: Option<String>,
    ) -> Result<ChatListSummary> {
        let response = self
            .chat_get_list(protocol::GetChatListRequest {
                page: Some(page),
                page_size: Some(page_size),
                query,
            })
            .await?;
        Ok(ChatListSummary {
            total: response.total,
            page: response.page,
            page_size: response.page_size,
            count: response.chats.len() as i32,
        })
    }

    pub async fn chat_delete_by_id(&self, chat_id: i64, hard_delete: Option<bool>) -> Result<bool> {
        let response = self
            .chat_delete(protocol::DeleteChatRequest {
                chat_id,
                hard_delete,
            })
            .await?;
        Ok(response.deleted)
    }

    pub async fn chat_update_settings_simple(
        &self,
        chat_id: i64,
        title: Option<String>,
        description: Option<String>,
        mute: Option<bool>,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<bool> {
        let response = self
            .chat_update_settings(protocol::UpdateChatSettingsRequest {
                chat_id,
                title,
                description,
                mute,
                pinned,
                archived,
            })
            .await?;
        Ok(response.updated)
    }

    pub async fn chatlists_export_chatlist_invite(
        &self,
        request: protocol::ChatlistsExportChatlistInviteRequest,
    ) -> Result<protocol::ChatlistsExportChatlistInviteResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_EXPORTCHATLISTINVITE, request)
            .await
    }

    pub async fn chatlists_delete_exported_invite(
        &self,
        request: protocol::ChatlistsDeleteExportedInviteRequest,
    ) -> Result<protocol::ChatlistsDeleteExportedInviteResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_DELETEEXPORTEDINVITE, request)
            .await
    }

    pub async fn chatlists_edit_exported_invite(
        &self,
        request: protocol::ChatlistsEditExportedInviteRequest,
    ) -> Result<protocol::ChatlistsEditExportedInviteResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_EDITEXPORTEDINVITE, request)
            .await
    }

    pub async fn chatlists_get_exported_invites(
        &self,
        request: protocol::ChatlistsGetExportedInvitesRequest,
    ) -> Result<protocol::ChatlistsGetExportedInvitesResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_GETEXPORTEDINVITES, request)
            .await
    }

    pub async fn chatlists_check_chatlist_invite(
        &self,
        request: protocol::ChatlistsCheckChatlistInviteRequest,
    ) -> Result<protocol::ChatlistsCheckChatlistInviteResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_CHECKCHATLISTINVITE, request)
            .await
    }

    pub async fn chatlists_join_chatlist_invite(
        &self,
        request: protocol::ChatlistsJoinChatlistInviteRequest,
    ) -> Result<protocol::ChatlistsJoinChatlistInviteResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_JOINCHATLISTINVITE, request)
            .await
    }

    pub async fn chatlists_get_chatlist_updates(
        &self,
        request: protocol::ChatlistsGetChatlistUpdatesRequest,
    ) -> Result<protocol::ChatlistsGetChatlistUpdatesResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_GETCHATLISTUPDATES, request)
            .await
    }

    pub async fn chatlists_join_chatlist_updates(
        &self,
        request: protocol::ChatlistsJoinChatlistUpdatesRequest,
    ) -> Result<protocol::ChatlistsJoinChatlistUpdatesResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_JOINCHATLISTUPDATES, request)
            .await
    }

    pub async fn chatlists_hide_chatlist_updates(
        &self,
        request: protocol::ChatlistsHideChatlistUpdatesRequest,
    ) -> Result<protocol::ChatlistsHideChatlistUpdatesResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_HIDECHATLISTUPDATES, request)
            .await
    }

    pub async fn chatlists_get_leave_chatlist_suggestions(
        &self,
        request: protocol::ChatlistsGetLeaveChatlistSuggestionsRequest,
    ) -> Result<protocol::ChatlistsGetLeaveChatlistSuggestionsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_GETLEAVECHATLISTSUGGESTIONS, request)
            .await
    }

    pub async fn chatlists_leave_chatlist(
        &self,
        request: protocol::ChatlistsLeaveChatlistRequest,
    ) -> Result<protocol::ChatlistsLeaveChatlistResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHATLISTS_LEAVECHATLIST, request)
            .await
    }

    pub async fn chatlists_check_chatlist_invite_exists(&self, slug: String) -> Result<bool> {
        let normalized_slug = slug.trim();
        if normalized_slug.is_empty() {
            return Err(SdkError::InternalError(
                "chatlists.checkChatlistInvite slug cannot be empty".into(),
            ));
        }
        let response = self
            .chatlists_check_chatlist_invite(protocol::ChatlistsCheckChatlistInviteRequest {
                slug: normalized_slug.to_string(),
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn chatlists_export_chatlist_invite_simple(
        &self,
        filter_id: i32,
        title: String,
        peers: Vec<PeerId>,
    ) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.exportChatlistInvite filter_id must be positive".into(),
            ));
        }
        let normalized_title = title.trim();
        if normalized_title.is_empty() {
            return Err(SdkError::InternalError(
                "chatlists.exportChatlistInvite title cannot be empty".into(),
            ));
        }
        let mut input_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            input_peers.push(input_peer_from_dialog_filter_peer(peer)?);
        }
        let response = self
            .chatlists_export_chatlist_invite(protocol::ChatlistsExportChatlistInviteRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
                title: normalized_title.to_string(),
                peers: input_peers,
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn chatlists_get_exported_invites_count(&self, filter_id: i32) -> Result<i32> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.getExportedInvites filter_id must be positive".into(),
            ));
        }
        let response = self
            .chatlists_get_exported_invites(protocol::ChatlistsGetExportedInvitesRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
            })
            .await?;
        let count = response
            .result
            .and_then(|value| match value.kind {
                Some(protocol::chatlists_exported_invites::Kind::ChatlistsExportedInvites(
                    payload,
                )) => Some(payload.invites.len()),
                _ => None,
            })
            .unwrap_or(0);
        Ok(i32::try_from(count).unwrap_or(i32::MAX))
    }

    pub async fn chatlists_get_chatlist_updates_missing_peers_count(
        &self,
        filter_id: i32,
    ) -> Result<i32> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.getChatlistUpdates filter_id must be positive".into(),
            ));
        }
        let response = self
            .chatlists_get_chatlist_updates(protocol::ChatlistsGetChatlistUpdatesRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
            })
            .await?;
        let count = response
            .result
            .and_then(|value| match value.kind {
                Some(protocol::chatlists_chatlist_updates::Kind::ChatlistsChatlistUpdates(
                    payload,
                )) => Some(payload.missing_peers.len()),
                _ => None,
            })
            .unwrap_or(0);
        Ok(i32::try_from(count).unwrap_or(i32::MAX))
    }

    pub async fn chatlists_leave_chatlist_simple(
        &self,
        filter_id: i32,
        peers: Vec<PeerId>,
    ) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.leaveChatlist filter_id must be positive".into(),
            ));
        }
        let mut input_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            input_peers.push(input_peer_from_dialog_filter_peer(peer)?);
        }
        self.chatlists_leave_chatlist(protocol::ChatlistsLeaveChatlistRequest {
            chatlist: Some(input_chatlist_dialog_filter(filter_id)),
            peers: input_peers,
        })
        .await?;
        Ok(true)
    }

    pub async fn chatlists_delete_exported_invite_simple(
        &self,
        filter_id: i32,
        slug: String,
    ) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.deleteExportedInvite filter_id must be positive".into(),
            ));
        }
        let normalized_slug = slug.trim();
        if normalized_slug.is_empty() {
            return Err(SdkError::InternalError(
                "chatlists.deleteExportedInvite slug cannot be empty".into(),
            ));
        }
        let response = self
            .chatlists_delete_exported_invite(protocol::ChatlistsDeleteExportedInviteRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
                slug: normalized_slug.to_string(),
            })
            .await?;
        Ok(response.result)
    }

    pub async fn chatlists_edit_exported_invite_simple(
        &self,
        filter_id: i32,
        slug: String,
        title: Option<String>,
        peers: Vec<PeerId>,
    ) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.editExportedInvite filter_id must be positive".into(),
            ));
        }
        let normalized_slug = slug.trim();
        if normalized_slug.is_empty() {
            return Err(SdkError::InternalError(
                "chatlists.editExportedInvite slug cannot be empty".into(),
            ));
        }
        let normalized_title = title.map(|value| value.trim().to_string());
        if normalized_title
            .as_ref()
            .is_some_and(|value| value.is_empty())
        {
            return Err(SdkError::InternalError(
                "chatlists.editExportedInvite title cannot be empty".into(),
            ));
        }
        let mut input_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            input_peers.push(input_peer_from_dialog_filter_peer(peer)?);
        }
        let response = self
            .chatlists_edit_exported_invite(protocol::ChatlistsEditExportedInviteRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
                slug: normalized_slug.to_string(),
                title: normalized_title,
                peers: input_peers,
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn chatlists_join_chatlist_invite_simple(
        &self,
        slug: String,
        peers: Vec<PeerId>,
    ) -> Result<bool> {
        let normalized_slug = slug.trim();
        if normalized_slug.is_empty() {
            return Err(SdkError::InternalError(
                "chatlists.joinChatlistInvite slug cannot be empty".into(),
            ));
        }
        let mut input_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            input_peers.push(input_peer_from_dialog_filter_peer(peer)?);
        }
        let response = self
            .chatlists_join_chatlist_invite(protocol::ChatlistsJoinChatlistInviteRequest {
                slug: normalized_slug.to_string(),
                peers: input_peers,
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn chatlists_join_chatlist_updates_simple(
        &self,
        filter_id: i32,
        peers: Vec<PeerId>,
    ) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.joinChatlistUpdates filter_id must be positive".into(),
            ));
        }
        let mut input_peers = Vec::with_capacity(peers.len());
        for peer in &peers {
            input_peers.push(input_peer_from_dialog_filter_peer(peer)?);
        }
        let response = self
            .chatlists_join_chatlist_updates(protocol::ChatlistsJoinChatlistUpdatesRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
                peers: input_peers,
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn chatlists_hide_chatlist_updates_simple(&self, filter_id: i32) -> Result<bool> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.hideChatlistUpdates filter_id must be positive".into(),
            ));
        }
        let response = self
            .chatlists_hide_chatlist_updates(protocol::ChatlistsHideChatlistUpdatesRequest {
                chatlist: Some(input_chatlist_dialog_filter(filter_id)),
            })
            .await?;
        Ok(response.result)
    }

    pub async fn chatlists_get_leave_chatlist_suggestions_count(
        &self,
        filter_id: i32,
    ) -> Result<i32> {
        if filter_id <= 0 {
            return Err(SdkError::InternalError(
                "chatlists.getLeaveChatlistSuggestions filter_id must be positive".into(),
            ));
        }
        let response = self
            .chatlists_get_leave_chatlist_suggestions(
                protocol::ChatlistsGetLeaveChatlistSuggestionsRequest {
                    chatlist: Some(input_chatlist_dialog_filter(filter_id)),
                },
            )
            .await?;
        Ok(i32::try_from(response.result.len()).unwrap_or(i32::MAX))
    }

    pub async fn channels_create_channel(
        &self,
        request: protocol::ChannelsCreateChannelRequest,
    ) -> Result<protocol::ChannelsCreateChannelResponse> {
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "channels.createChannel title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_CREATECHANNEL, request)
            .await
    }

    pub async fn channels_get_channels(
        &self,
        request: protocol::ChannelsGetChannelsRequest,
    ) -> Result<protocol::ChannelsGetChannelsResponse> {
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "channels.getChannels id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETCHANNELS, request)
            .await
    }

    pub async fn channels_get_full_channel(
        &self,
        request: protocol::ChannelsGetFullChannelRequest,
    ) -> Result<protocol::ChannelsGetFullChannelResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getFullChannel channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETFULLCHANNEL, request)
            .await
    }

    pub async fn channels_get_messages(
        &self,
        request: protocol::ChannelsGetMessagesRequest,
    ) -> Result<protocol::ChannelsGetMessagesResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getMessages channel is required".into(),
            ));
        }
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "channels.getMessages id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETMESSAGES, request)
            .await
    }

    pub async fn channels_get_participants(
        &self,
        request: protocol::ChannelsGetParticipantsRequest,
    ) -> Result<protocol::ChannelsGetParticipantsResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getParticipants channel is required".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "channels.getParticipants filter is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipants limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETPARTICIPANTS, request)
            .await
    }

    pub async fn channels_get_participant(
        &self,
        request: protocol::ChannelsGetParticipantRequest,
    ) -> Result<protocol::ChannelsGetParticipantResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getParticipant channel is required".into(),
            ));
        }
        if request.participant.is_none() {
            return Err(SdkError::InternalError(
                "channels.getParticipant participant is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETPARTICIPANT, request)
            .await
    }

    pub async fn channels_get_participants_summary_for_channel(
        &self,
        channel_id: i64,
        channel_access_hash: i64,
        offset: i32,
        limit: i32,
        hash: i64,
    ) -> Result<ChannelParticipantsSummary> {
        if channel_id <= 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipants channel_id must be positive".into(),
            ));
        }
        if channel_access_hash == 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipants channel_access_hash must be non-zero".into(),
            ));
        }
        if offset < 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipants offset cannot be negative".into(),
            ));
        }
        if limit <= 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipants limit must be positive".into(),
            ));
        }

        let response = self
            .channels_get_participants(protocol::ChannelsGetParticipantsRequest {
                channel: Some(input_channel(channel_id, channel_access_hash)),
                filter: Some(protocol::ChannelParticipantsFilter {
                    kind: Some(
                        protocol::channel_participants_filter::Kind::ChannelParticipantsRecent(
                            protocol::ChannelParticipantsRecentCtor {},
                        ),
                    ),
                }),
                offset,
                limit,
                hash,
            })
            .await?;
        extract_channel_participants_summary(response)
    }

    pub async fn channels_get_participant_summary_for_channel(
        &self,
        channel_id: i64,
        channel_access_hash: i64,
        participant_user_id: i64,
    ) -> Result<ChannelParticipantSummary> {
        if channel_id <= 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipant channel_id must be positive".into(),
            ));
        }
        if channel_access_hash == 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipant channel_access_hash must be non-zero".into(),
            ));
        }
        if participant_user_id <= 0 {
            return Err(SdkError::InternalError(
                "channels.getParticipant participant_user_id must be positive".into(),
            ));
        }

        let response = self
            .channels_get_participant(protocol::ChannelsGetParticipantRequest {
                channel: Some(input_channel(channel_id, channel_access_hash)),
                participant: Some(input_peer_user(participant_user_id)),
            })
            .await?;
        extract_channel_participant_summary(response)
    }

    pub async fn channels_search_posts(
        &self,
        request: protocol::ChannelsSearchPostsRequest,
    ) -> Result<protocol::ChannelsSearchPostsResponse> {
        if request.offset_peer.is_none() {
            return Err(SdkError::InternalError(
                "channels.searchPosts offset_peer is required".into(),
            ));
        }
        if request
            .query
            .as_deref()
            .map(|value| value.trim().is_empty())
            .unwrap_or(true)
            && request
                .hashtag
                .as_deref()
                .map(|value| value.trim().is_empty())
                .unwrap_or(true)
        {
            return Err(SdkError::InternalError(
                "channels.searchPosts query or hashtag is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "channels.searchPosts limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_SEARCHPOSTS, request)
            .await
    }

    pub async fn channels_check_username(
        &self,
        request: protocol::ChannelsCheckUsernameRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.checkUsername channel is required".into(),
            ));
        }
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "channels.checkUsername username cannot be empty".into(),
            ));
        }
        let response: protocol::ChannelsCheckUsernameResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_CHECKUSERNAME, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_export_message_link(
        &self,
        request: protocol::ChannelsExportMessageLinkRequest,
    ) -> Result<protocol::ChannelsExportMessageLinkResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.exportMessageLink channel is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "channels.exportMessageLink id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_EXPORTMESSAGELINK, request)
            .await
    }

    pub async fn channels_get_send_as(
        &self,
        request: protocol::ChannelsGetSendAsRequest,
    ) -> Result<protocol::ChannelsGetSendAsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "channels.getSendAs peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETSENDAS, request)
            .await
    }

    pub async fn channels_get_message_author(
        &self,
        request: protocol::ChannelsGetMessageAuthorRequest,
    ) -> Result<protocol::ChannelsGetMessageAuthorResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getMessageAuthor channel is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "channels.getMessageAuthor id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETMESSAGEAUTHOR, request)
            .await
    }

    pub async fn channels_check_search_posts_flood(
        &self,
        request: protocol::ChannelsCheckSearchPostsFloodRequest,
    ) -> Result<protocol::ChannelsCheckSearchPostsFloodResponse> {
        if request
            .query
            .as_deref()
            .map(|value| value.trim().is_empty())
            .unwrap_or(true)
        {
            return Err(SdkError::InternalError(
                "channels.checkSearchPostsFlood query cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_CHECKSEARCHPOSTSFLOOD, request)
            .await
    }

    pub async fn channels_update_username(
        &self,
        request: protocol::ChannelsUpdateUsernameRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.updateUsername channel is required".into(),
            ));
        }
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "channels.updateUsername username cannot be empty".into(),
            ));
        }
        let response: protocol::ChannelsUpdateUsernameResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_UPDATEUSERNAME, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_toggle_signatures(
        &self,
        request: protocol::ChannelsToggleSignaturesRequest,
    ) -> Result<protocol::ChannelsToggleSignaturesResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleSignatures channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLESIGNATURES, request)
            .await
    }

    pub async fn channels_toggle_prehistory_hidden(
        &self,
        request: protocol::ChannelsTogglePreHistoryHiddenRequest,
    ) -> Result<protocol::ChannelsTogglePreHistoryHiddenResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.togglePreHistoryHidden channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEPREHISTORYHIDDEN, request)
            .await
    }

    pub async fn channels_toggle_join_to_send(
        &self,
        request: protocol::ChannelsToggleJoinToSendRequest,
    ) -> Result<protocol::ChannelsToggleJoinToSendResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleJoinToSend channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEJOINTOSEND, request)
            .await
    }

    pub async fn channels_reorder_usernames(
        &self,
        request: protocol::ChannelsReorderUsernamesRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.reorderUsernames channel is required".into(),
            ));
        }
        if request.order.is_empty() {
            return Err(SdkError::InternalError(
                "channels.reorderUsernames order cannot be empty".into(),
            ));
        }
        let response: protocol::ChannelsReorderUsernamesResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_REORDERUSERNAMES, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_toggle_username(
        &self,
        request: protocol::ChannelsToggleUsernameRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleUsername channel is required".into(),
            ));
        }
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "channels.toggleUsername username cannot be empty".into(),
            ));
        }
        let response: protocol::ChannelsToggleUsernameResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEUSERNAME, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_deactivate_all_usernames(
        &self,
        request: protocol::ChannelsDeactivateAllUsernamesRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.deactivateAllUsernames channel is required".into(),
            ));
        }
        let response: protocol::ChannelsDeactivateAllUsernamesResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_DEACTIVATEALLUSERNAMES, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_toggle_participants_hidden(
        &self,
        request: protocol::ChannelsToggleParticipantsHiddenRequest,
    ) -> Result<protocol::ChannelsToggleParticipantsHiddenResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleParticipantsHidden channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEPARTICIPANTSHIDDEN, request)
            .await
    }

    pub async fn channels_toggle_view_forum_as_messages(
        &self,
        request: protocol::ChannelsToggleViewForumAsMessagesRequest,
    ) -> Result<protocol::ChannelsToggleViewForumAsMessagesResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleViewForumAsMessages channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEVIEWFORUMASMESSAGES, request)
            .await
    }

    pub async fn channels_toggle_autotranslation(
        &self,
        request: protocol::ChannelsToggleAutotranslationRequest,
    ) -> Result<protocol::ChannelsToggleAutotranslationResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleAutotranslation channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEAUTOTRANSLATION, request)
            .await
    }

    pub async fn channels_get_admined_public_channels(
        &self,
        request: protocol::ChannelsGetAdminedPublicChannelsRequest,
    ) -> Result<protocol::ChannelsGetAdminedPublicChannelsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETADMINEDPUBLICCHANNELS, request)
            .await
    }

    pub async fn channels_get_channel_recommendations(
        &self,
        request: protocol::ChannelsGetChannelRecommendationsRequest,
    ) -> Result<protocol::ChannelsGetChannelRecommendationsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETCHANNELRECOMMENDATIONS, request)
            .await
    }

    pub async fn channels_get_groups_for_discussion(
        &self,
    ) -> Result<protocol::ChannelsGetGroupsForDiscussionResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CHANNELS_GETGROUPSFORDISCUSSION,
            protocol::ChannelsGetGroupsForDiscussionRequest {},
        )
        .await
    }

    pub async fn channels_get_inactive_channels(
        &self,
    ) -> Result<protocol::ChannelsGetInactiveChannelsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CHANNELS_GETINACTIVECHANNELS,
            protocol::ChannelsGetInactiveChannelsRequest {},
        )
        .await
    }

    pub async fn channels_get_left_channels(
        &self,
        request: protocol::ChannelsGetLeftChannelsRequest,
    ) -> Result<protocol::ChannelsGetLeftChannelsResponse> {
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "channels.getLeftChannels offset cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETLEFTCHANNELS, request)
            .await
    }

    pub async fn channels_set_emoji_stickers(
        &self,
        request: protocol::ChannelsSetEmojiStickersRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.setEmojiStickers channel is required".into(),
            ));
        }
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "channels.setEmojiStickers stickerset is required".into(),
            ));
        }
        let response: protocol::ChannelsSetEmojiStickersResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_SETEMOJISTICKERS, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_update_color(
        &self,
        request: protocol::ChannelsUpdateColorRequest,
    ) -> Result<protocol::ChannelsUpdateColorResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.updateColor channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_UPDATECOLOR, request)
            .await
    }

    pub async fn channels_update_emoji_status(
        &self,
        request: protocol::ChannelsUpdateEmojiStatusRequest,
    ) -> Result<protocol::ChannelsUpdateEmojiStatusResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.updateEmojiStatus channel is required".into(),
            ));
        }
        if request.emoji_status.is_none() {
            return Err(SdkError::InternalError(
                "channels.updateEmojiStatus emoji_status is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_UPDATEEMOJISTATUS, request)
            .await
    }

    pub async fn channels_set_boosts_to_unblock_restrictions(
        &self,
        request: protocol::ChannelsSetBoostsToUnblockRestrictionsRequest,
    ) -> Result<protocol::ChannelsSetBoostsToUnblockRestrictionsResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.setBoostsToUnblockRestrictions channel is required".into(),
            ));
        }
        if request.boosts < 0 {
            return Err(SdkError::InternalError(
                "channels.setBoostsToUnblockRestrictions boosts cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(
            UK_METHOD_CHANNELS_SETBOOSTSTOUNBLOCKRESTRICTIONS,
            request,
        )
        .await
    }

    pub async fn channels_restrict_sponsored_messages(
        &self,
        request: protocol::ChannelsRestrictSponsoredMessagesRequest,
    ) -> Result<protocol::ChannelsRestrictSponsoredMessagesResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.restrictSponsoredMessages channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_RESTRICTSPONSOREDMESSAGES, request)
            .await
    }

    pub async fn channels_update_paid_messages_price(
        &self,
        request: protocol::ChannelsUpdatePaidMessagesPriceRequest,
    ) -> Result<protocol::ChannelsUpdatePaidMessagesPriceResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.updatePaidMessagesPrice channel is required".into(),
            ));
        }
        if request.send_paid_messages_stars < 0 {
            return Err(SdkError::InternalError(
                "channels.updatePaidMessagesPrice send_paid_messages_stars cannot be negative"
                    .into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_UPDATEPAIDMESSAGESPRICE, request)
            .await
    }

    pub async fn channels_set_main_profile_tab(
        &self,
        request: protocol::ChannelsSetMainProfileTabRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.setMainProfileTab channel is required".into(),
            ));
        }
        if request.tab.is_none() {
            return Err(SdkError::InternalError(
                "channels.setMainProfileTab tab is required".into(),
            ));
        }
        let response: protocol::ChannelsSetMainProfileTabResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_SETMAINPROFILETAB, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_convert_to_gigagroup(
        &self,
        request: protocol::ChannelsConvertToGigagroupRequest,
    ) -> Result<protocol::ChannelsConvertToGigagroupResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.convertToGigagroup channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_CONVERTTOGIGAGROUP, request)
            .await
    }

    pub async fn channels_delete_history(
        &self,
        request: protocol::ChannelsDeleteHistoryRequest,
    ) -> Result<protocol::ChannelsDeleteHistoryResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.deleteHistory channel is required".into(),
            ));
        }
        if request.max_id < 0 {
            return Err(SdkError::InternalError(
                "channels.deleteHistory max_id cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_DELETEHISTORY, request)
            .await
    }

    pub async fn channels_delete_participant_history(
        &self,
        request: protocol::ChannelsDeleteParticipantHistoryRequest,
    ) -> Result<protocol::ChannelsDeleteParticipantHistoryResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.deleteParticipantHistory channel is required".into(),
            ));
        }
        if request.participant.is_none() {
            return Err(SdkError::InternalError(
                "channels.deleteParticipantHistory participant is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_DELETEPARTICIPANTHISTORY, request)
            .await
    }

    pub async fn channels_edit_creator(
        &self,
        request: protocol::ChannelsEditCreatorRequest,
    ) -> Result<protocol::ChannelsEditCreatorResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.editCreator channel is required".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "channels.editCreator user_id is required".into(),
            ));
        }
        if request.password.is_none() {
            return Err(SdkError::InternalError(
                "channels.editCreator password is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_EDITCREATOR, request)
            .await
    }

    pub async fn channels_edit_location(
        &self,
        request: protocol::ChannelsEditLocationRequest,
    ) -> Result<bool> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.editLocation channel is required".into(),
            ));
        }
        if request.geo_point.is_none() {
            return Err(SdkError::InternalError(
                "channels.editLocation geo_point is required".into(),
            ));
        }
        if request.address.trim().is_empty() {
            return Err(SdkError::InternalError(
                "channels.editLocation address cannot be empty".into(),
            ));
        }
        let response: protocol::ChannelsEditLocationResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_EDITLOCATION, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_edit_photo(
        &self,
        request: protocol::ChannelsEditPhotoRequest,
    ) -> Result<protocol::ChannelsEditPhotoResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.editPhoto channel is required".into(),
            ));
        }
        if request.photo.is_none() {
            return Err(SdkError::InternalError(
                "channels.editPhoto photo is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_EDITPHOTO, request)
            .await
    }

    pub async fn channels_get_admin_log(
        &self,
        request: protocol::ChannelsGetAdminLogRequest,
    ) -> Result<protocol::ChannelsGetAdminLogResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.getAdminLog channel is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "channels.getAdminLog limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_GETADMINLOG, request)
            .await
    }

    pub async fn channels_set_discussion_group(
        &self,
        request: protocol::ChannelsSetDiscussionGroupRequest,
    ) -> Result<bool> {
        if request.broadcast.is_none() {
            return Err(SdkError::InternalError(
                "channels.setDiscussionGroup broadcast is required".into(),
            ));
        }
        if request.group.is_none() {
            return Err(SdkError::InternalError(
                "channels.setDiscussionGroup group is required".into(),
            ));
        }
        let response: protocol::ChannelsSetDiscussionGroupResponse = self
            .send_uk_request_with_response(UK_METHOD_CHANNELS_SETDISCUSSIONGROUP, request)
            .await?;
        Ok(response.result)
    }

    pub async fn channels_toggle_antispam(
        &self,
        request: protocol::ChannelsToggleAntiSpamRequest,
    ) -> Result<protocol::ChannelsToggleAntiSpamResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "channels.toggleAntispam channel is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CHANNELS_TOGGLEANTISPAM, request)
            .await
    }

    /// Reads a dialog list using legacy offsets or the negotiated Wire2 cursor and state.
    pub async fn messages_get_dialogs(
        &self,
        request: protocol::MessagesGetDialogsRequest,
    ) -> Result<protocol::MessagesGetDialogsResponse> {
        let wire2 = self.rpc_transport
            .has_negotiated_capability(im_protocol::wire2::control::MESSAGE_ENVELOPE_V2);
        if request.limit < 0 || (!wire2 && request.limit == 0) {
            return Err(SdkError::InternalError(
                "messages.getDialogs limit must be positive".into(),
            ));
        }
        if !wire2 && request.offset_peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getDialogs offset_peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDIALOGS, request)
            .await
    }

    pub async fn messages_create_chat(
        &self,
        request: protocol::MessagesCreateChatRequest,
    ) -> Result<protocol::MessagesCreateChatResponse> {
        if request.users.is_empty() {
            return Err(SdkError::InternalError(
                "messages.createChat users cannot be empty".into(),
            ));
        }
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.createChat title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CREATECHAT, request)
            .await
    }

    pub async fn messages_get_stickers(
        &self,
        request: protocol::MessagesGetStickersRequest,
    ) -> Result<protocol::MessagesGetStickersResponse> {
        if request.emoticon.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getStickers emoticon cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSTICKERS, request)
            .await
    }

    pub async fn messages_get_webpage_preview(
        &self,
        request: protocol::MessagesGetWebPagePreviewRequest,
    ) -> Result<protocol::MessagesGetWebPagePreviewResponse> {
        if request.message.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getWebPagePreview message cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETWEBPAGEPREVIEW, request)
            .await
    }

    pub async fn messages_search_global(
        &self,
        request: protocol::MessagesSearchGlobalRequest,
    ) -> Result<protocol::MessagesSearchGlobalResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchGlobal q cannot be empty".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "messages.searchGlobal filter is required".into(),
            ));
        }
        if request.offset_peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.searchGlobal offset_peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.searchGlobal limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHGLOBAL, request)
            .await
    }

    pub async fn messages_get_webpage(
        &self,
        request: protocol::MessagesGetWebPageRequest,
    ) -> Result<protocol::MessagesGetWebPageResponse> {
        if request.url.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getWebPage url cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETWEBPAGE, request)
            .await
    }

    pub async fn messages_toggle_dialog_pin(
        &self,
        request: protocol::MessagesToggleDialogPinRequest,
    ) -> Result<bool> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.toggleDialogPin peer is required".into(),
            ));
        }
        let response: protocol::MessagesToggleDialogPinResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLEDIALOGPIN, request)
            .await?;
        Ok(response.result)
    }

    /// Sets the private dialog's pin on this account transport using an exact peer ID.
    pub async fn set_private_dialog_pin(&self, peer_id: i64, pinned: bool) -> Result<bool> {
        if peer_id <= 0 {
            return Err(SdkError::invalid_input("a positive private peer ID is required"));
        }
        self.set_dialog_pin(protocol::input_peer::Kind::InputPeerUser(protocol::InputPeerUserCtor {
            user_id: peer_id, access_hash: 0, app_id: None,
        }), pinned).await
    }

    /// Sets the current account's pin for an ordinary group in its authenticated application.
    pub async fn set_basic_group_dialog_pin(&self, group_id: i64, pinned: bool) -> Result<bool> {
        if group_id <= 0 {
            return Err(SdkError::invalid_input("a positive basic group ID is required"));
        }
        self.set_dialog_pin(protocol::input_peer::Kind::InputPeerChat(protocol::InputPeerChatCtor {
            chat_id: group_id, app_id: None,
        }), pinned).await
    }

    /// Wraps the exact peer selector in the existing pin RPC contract.
    async fn set_dialog_pin(&self, kind: protocol::input_peer::Kind, pinned: bool) -> Result<bool> {
        self.messages_toggle_dialog_pin(protocol::MessagesToggleDialogPinRequest {
            pinned: Some(pinned),
            peer: Some(protocol::InputDialogPeer {
                kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                    protocol::InputDialogPeerCtor {
                        peer: Some(protocol::InputPeer { kind: Some(kind) }),
                    },
                )),
            }),
        })
        .await
    }

    /// Reports whether the authenticated connection supports clearing default-folder pins.
    pub fn supports_clearing_pinned_dialogs(&self) -> bool {
        self.rpc_transport
            .has_negotiated_capability(im_protocol::wire2::control::MESSAGE_ENVELOPE_V2)
    }

    /// Reorders pins, allowing a forced empty order in the negotiated default folder.
    pub async fn messages_reorder_pinned_dialogs(
        &self,
        request: protocol::MessagesReorderPinnedDialogsRequest,
    ) -> Result<bool> {
        if request.order.is_empty()
            && !(request.force == Some(true)
                && request.folder_id == 0
                && self.supports_clearing_pinned_dialogs())
        {
            return Err(SdkError::InternalError(
                "messages.reorderPinnedDialogs order cannot be empty".into(),
            ));
        }
        let response: protocol::MessagesReorderPinnedDialogsResponse = self
            .send_uk_request_with_response(API_METHOD_MESSAGES_REORDERPINNEDDIALOGS, request)
            .await?;
        Ok(response.result)
    }

    pub async fn messages_get_pinned_dialogs(
        &self,
        request: protocol::MessagesGetPinnedDialogsRequest,
    ) -> Result<protocol::MessagesGetPinnedDialogsResponse> {
        if request.folder_id < 0 {
            return Err(SdkError::InternalError(
                "messages.getPinnedDialogs folder_id cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPINNEDDIALOGS, request)
            .await
    }

    pub async fn messages_unpin_all_messages(
        &self,
        request: protocol::MessagesUnpinAllMessagesRequest,
    ) -> Result<protocol::MessagesUnpinAllMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.unpinAllMessages peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UNPINALLMESSAGES, request)
            .await
    }

    pub async fn messages_search_sent_media(
        &self,
        request: protocol::MessagesSearchSentMediaRequest,
    ) -> Result<protocol::MessagesSearchSentMediaResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchSentMedia q cannot be empty".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "messages.searchSentMedia filter is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.searchSentMedia limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHSENTMEDIA, request)
            .await
    }

    pub async fn messages_get_dh_config(
        &self,
        request: protocol::MessagesGetDhConfigRequest,
    ) -> Result<protocol::MessagesGetDhConfigResponse> {
        if request.version < 0 {
            return Err(SdkError::InternalError(
                "messages.getDhConfig version cannot be negative".into(),
            ));
        }
        if !(1..=MAX_DH_CONFIG_RANDOM_LENGTH).contains(&request.random_length) {
            return Err(SdkError::InternalError(
                "messages.getDhConfig random_length must be between 1 and 256".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDHCONFIG, request)
            .await
    }

    pub async fn messages_get_document_by_hash(
        &self,
        request: protocol::MessagesGetDocumentByHashRequest,
    ) -> Result<protocol::MessagesGetDocumentByHashResponse> {
        if request.sha256.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getDocumentByHash sha256 cannot be empty".into(),
            ));
        }
        if request.size <= 0 {
            return Err(SdkError::InternalError(
                "messages.getDocumentByHash size must be positive".into(),
            ));
        }
        if request.mime_type.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getDocumentByHash mime_type cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDOCUMENTBYHASH, request)
            .await
    }

    pub async fn messages_get_inline_bot_results(
        &self,
        request: protocol::MessagesGetInlineBotResultsRequest,
    ) -> Result<protocol::MessagesGetInlineBotResultsResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.getInlineBotResults bot is required".into(),
            ));
        }
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getInlineBotResults peer is required".into(),
            ));
        }
        if request.offset.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getInlineBotResults offset cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETINLINEBOTRESULTS, request)
            .await
    }

    pub async fn messages_get_message_edit_data(
        &self,
        request: protocol::MessagesGetMessageEditDataRequest,
    ) -> Result<protocol::MessagesGetMessageEditDataResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getMessageEditData peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getMessageEditData id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGEEDITDATA, request)
            .await
    }

    pub async fn messages_get_bot_callback_answer(
        &self,
        request: protocol::MessagesGetBotCallbackAnswerRequest,
    ) -> Result<protocol::MessagesGetBotCallbackAnswerResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getBotCallbackAnswer peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getBotCallbackAnswer msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETBOTCALLBACKANSWER, request)
            .await
    }

    pub async fn messages_get_chat_invite_importers(
        &self,
        request: protocol::MessagesGetChatInviteImportersRequest,
    ) -> Result<protocol::MessagesGetChatInviteImportersResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getChatInviteImporters peer is required".into(),
            ));
        }
        if request.offset_user.is_none() {
            return Err(SdkError::InternalError(
                "messages.getChatInviteImporters offset_user is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getChatInviteImporters limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETCHATINVITEIMPORTERS, request)
            .await
    }

    pub async fn messages_get_message_read_participants(
        &self,
        request: protocol::MessagesGetMessageReadParticipantsRequest,
    ) -> Result<protocol::MessagesGetMessageReadParticipantsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getMessageReadParticipants peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getMessageReadParticipants msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGEREADPARTICIPANTS, request)
            .await
    }

    pub async fn messages_get_messages_reactions(
        &self,
        request: protocol::MessagesGetMessagesReactionsRequest,
    ) -> Result<protocol::MessagesGetMessagesReactionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getMessagesReactions peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.getMessagesReactions id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESREACTIONS, request)
            .await
    }

    pub async fn messages_get_message_reactions_list(
        &self,
        request: protocol::MessagesGetMessageReactionsListRequest,
    ) -> Result<protocol::MessagesGetMessageReactionsListResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getMessageReactionsList peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getMessageReactionsList id must be positive".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getMessageReactionsList limit must be positive".into(),
            ));
        }
        if request
            .offset
            .as_deref()
            .is_some_and(|offset| offset.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.getMessageReactionsList offset cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGEREACTIONSLIST, request)
            .await
    }

    pub async fn messages_get_available_reactions(
        &self,
        request: protocol::MessagesGetAvailableReactionsRequest,
    ) -> Result<protocol::MessagesGetAvailableReactionsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETAVAILABLEREACTIONS, request)
            .await
    }

    pub async fn messages_get_unread_reactions(
        &self,
        request: protocol::MessagesGetUnreadReactionsRequest,
    ) -> Result<protocol::MessagesGetUnreadReactionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getUnreadReactions peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getUnreadReactions limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETUNREADREACTIONS, request)
            .await
    }

    pub async fn messages_get_attach_menu_bots(
        &self,
        request: protocol::MessagesGetAttachMenuBotsRequest,
    ) -> Result<protocol::MessagesGetAttachMenuBotsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETATTACHMENUBOTS, request)
            .await
    }

    pub async fn messages_get_attach_menu_bot(
        &self,
        request: protocol::MessagesGetAttachMenuBotRequest,
    ) -> Result<protocol::MessagesGetAttachMenuBotResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.getAttachMenuBot bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETATTACHMENUBOT, request)
            .await
    }

    pub async fn messages_get_saved_reaction_tags(
        &self,
        request: protocol::MessagesGetSavedReactionTagsRequest,
    ) -> Result<protocol::MessagesGetSavedReactionTagsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSAVEDREACTIONTAGS, request)
            .await
    }

    pub async fn messages_get_available_effects(
        &self,
        request: protocol::MessagesGetAvailableEffectsRequest,
    ) -> Result<protocol::MessagesGetAvailableEffectsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETAVAILABLEEFFECTS, request)
            .await
    }

    pub async fn messages_get_search_counters(
        &self,
        request: protocol::MessagesGetSearchCountersRequest,
    ) -> Result<protocol::MessagesGetSearchCountersResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSearchCounters peer is required".into(),
            ));
        }
        if request.filters.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getSearchCounters filters cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSEARCHCOUNTERS, request)
            .await
    }

    pub async fn messages_get_scheduled_history(
        &self,
        request: protocol::MessagesGetScheduledHistoryRequest,
    ) -> Result<protocol::MessagesGetScheduledHistoryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getScheduledHistory peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSCHEDULEDHISTORY, request)
            .await
    }

    pub async fn messages_get_scheduled_messages(
        &self,
        request: protocol::MessagesGetScheduledMessagesRequest,
    ) -> Result<protocol::MessagesGetScheduledMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getScheduledMessages peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.getScheduledMessages id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSCHEDULEDMESSAGES, request)
            .await
    }

    pub async fn messages_get_search_results_calendar(
        &self,
        request: protocol::MessagesGetSearchResultsCalendarRequest,
    ) -> Result<protocol::MessagesGetSearchResultsCalendarResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSearchResultsCalendar peer is required".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSearchResultsCalendar filter is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSEARCHRESULTSCALENDAR, request)
            .await
    }

    pub async fn messages_get_search_results_positions(
        &self,
        request: protocol::MessagesGetSearchResultsPositionsRequest,
    ) -> Result<protocol::MessagesGetSearchResultsPositionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSearchResultsPositions peer is required".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSearchResultsPositions filter is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getSearchResultsPositions limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSEARCHRESULTSPOSITIONS, request)
            .await
    }

    pub async fn messages_get_all_drafts(
        &self,
        request: protocol::MessagesGetAllDraftsRequest,
    ) -> Result<protocol::MessagesGetAllDraftsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETALLDRAFTS, request)
            .await
    }

    pub async fn messages_get_default_history_ttl(
        &self,
        request: protocol::MessagesGetDefaultHistoryTtlRequest,
    ) -> Result<protocol::MessagesGetDefaultHistoryTtlResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDEFAULTHISTORYTTL, request)
            .await
    }

    pub async fn messages_get_my_stickers(
        &self,
        request: protocol::MessagesGetMyStickersRequest,
    ) -> Result<protocol::MessagesGetMyStickersResponse> {
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getMyStickers limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMYSTICKERS, request)
            .await
    }

    pub async fn messages_get_emoji_sticker_groups(
        &self,
        request: protocol::MessagesGetEmojiStickerGroupsRequest,
    ) -> Result<protocol::MessagesGetEmojiStickerGroupsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJISTICKERGROUPS, request)
            .await
    }

    pub async fn messages_get_quick_replies(
        &self,
        request: protocol::MessagesGetQuickRepliesRequest,
    ) -> Result<protocol::MessagesGetQuickRepliesResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETQUICKREPLIES, request)
            .await
    }

    pub async fn messages_get_quick_reply_messages(
        &self,
        request: protocol::MessagesGetQuickReplyMessagesRequest,
    ) -> Result<protocol::MessagesGetQuickReplyMessagesResponse> {
        if request.shortcut_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getQuickReplyMessages shortcut_id must be positive".into(),
            ));
        }
        if request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.getQuickReplyMessages id values must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETQUICKREPLYMESSAGES, request)
            .await
    }

    pub async fn messages_get_saved_history(
        &self,
        request: protocol::MessagesGetSavedHistoryRequest,
    ) -> Result<protocol::MessagesGetSavedHistoryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSavedHistory peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getSavedHistory limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSAVEDHISTORY, request)
            .await
    }

    pub async fn messages_get_split_ranges(
        &self,
        request: protocol::MessagesGetSplitRangesRequest,
    ) -> Result<protocol::MessagesGetSplitRangesResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSPLITRANGES, request)
            .await
    }

    pub async fn messages_get_sponsored_messages(
        &self,
        request: protocol::MessagesGetSponsoredMessagesRequest,
    ) -> Result<protocol::MessagesGetSponsoredMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSponsoredMessages peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSPONSOREDMESSAGES, request)
            .await
    }

    pub async fn messages_get_admins_with_invites(
        &self,
        request: protocol::MessagesGetAdminsWithInvitesRequest,
    ) -> Result<protocol::MessagesGetAdminsWithInvitesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getAdminsWithInvites peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETADMINSWITHINVITES, request)
            .await
    }

    pub async fn messages_get_exported_chat_invites(
        &self,
        request: protocol::MessagesGetExportedChatInvitesRequest,
    ) -> Result<protocol::MessagesGetExportedChatInvitesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvites peer is required".into(),
            ));
        }
        if request.admin_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvites admin_id is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvites limit must be positive".into(),
            ));
        }
        if request
            .offset_link
            .as_deref()
            .is_some_and(|offset_link| offset_link.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvites offset_link cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEXPORTEDCHATINVITES, request)
            .await
    }

    pub async fn messages_get_exported_chat_invite(
        &self,
        request: protocol::MessagesGetExportedChatInviteRequest,
    ) -> Result<protocol::MessagesGetExportedChatInviteResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvite peer is required".into(),
            ));
        }
        if request.link.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getExportedChatInvite link cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEXPORTEDCHATINVITE, request)
            .await
    }

    pub async fn messages_get_bot_app(
        &self,
        request: protocol::MessagesGetBotAppRequest,
    ) -> Result<protocol::MessagesGetBotAppResponse> {
        if request.app.is_none() {
            return Err(SdkError::InternalError(
                "messages.getBotApp app is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETBOTAPP, request)
            .await
    }

    pub async fn messages_get_extended_media(
        &self,
        request: protocol::MessagesGetExtendedMediaRequest,
    ) -> Result<protocol::MessagesGetExtendedMediaResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getExtendedMedia peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.getExtendedMedia id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEXTENDEDMEDIA, request)
            .await
    }

    pub async fn messages_get_fact_check(
        &self,
        request: protocol::MessagesGetFactCheckRequest,
    ) -> Result<protocol::MessagesGetFactCheckResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getFactCheck peer is required".into(),
            ));
        }
        if request.msg_id.is_empty() || request.msg_id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.getFactCheck msg_id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETFACTCHECK, request)
            .await
    }

    pub async fn messages_get_game_high_scores(
        &self,
        request: protocol::MessagesGetGameHighScoresRequest,
    ) -> Result<protocol::MessagesGetGameHighScoresResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getGameHighScores peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getGameHighScores id must be positive".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.getGameHighScores user_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETGAMEHIGHSCORES, request)
            .await
    }

    pub async fn messages_get_inline_game_high_scores(
        &self,
        request: protocol::MessagesGetInlineGameHighScoresRequest,
    ) -> Result<protocol::MessagesGetInlineGameHighScoresResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.getInlineGameHighScores id is required".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.getInlineGameHighScores user_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETINLINEGAMEHIGHSCORES, request)
            .await
    }

    pub async fn messages_get_outbox_read_date(
        &self,
        request: protocol::MessagesGetOutboxReadDateRequest,
    ) -> Result<protocol::MessagesGetOutboxReadDateResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getOutboxReadDate peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getOutboxReadDate msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETOUTBOXREADDATE, request)
            .await
    }

    pub async fn messages_get_paid_reaction_privacy(
        &self,
        request: protocol::MessagesGetPaidReactionPrivacyRequest,
    ) -> Result<protocol::MessagesGetPaidReactionPrivacyResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPAIDREACTIONPRIVACY, request)
            .await
    }

    pub async fn messages_get_prepared_inline_message(
        &self,
        request: protocol::MessagesGetPreparedInlineMessageRequest,
    ) -> Result<protocol::MessagesGetPreparedInlineMessageResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.getPreparedInlineMessage bot is required".into(),
            ));
        }
        if request.id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getPreparedInlineMessage id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPREPAREDINLINEMESSAGE, request)
            .await
    }

    pub async fn messages_read_reactions(
        &self,
        request: protocol::MessagesReadReactionsRequest,
    ) -> Result<protocol::MessagesReadReactionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readReactions peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READREACTIONS, request)
            .await
    }

    pub async fn messages_hide_chat_join_request(
        &self,
        request: protocol::MessagesHideChatJoinRequestRequest,
    ) -> Result<protocol::MessagesHideChatJoinRequestResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.hideChatJoinRequest peer is required".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.hideChatJoinRequest user_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_HIDECHATJOINREQUEST, request)
            .await
    }

    pub async fn messages_hide_all_chat_join_requests(
        &self,
        request: protocol::MessagesHideAllChatJoinRequestsRequest,
    ) -> Result<protocol::MessagesHideAllChatJoinRequestsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.hideAllChatJoinRequests peer is required".into(),
            ));
        }
        if request
            .link
            .as_deref()
            .is_some_and(|link| link.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.hideAllChatJoinRequests link cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_HIDEALLCHATJOINREQUESTS, request)
            .await
    }

    pub async fn messages_save_default_send_as(
        &self,
        request: protocol::MessagesSaveDefaultSendAsRequest,
    ) -> Result<protocol::MessagesSaveDefaultSendAsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.saveDefaultSendAs peer is required".into(),
            ));
        }
        if request.send_as.is_none() {
            return Err(SdkError::InternalError(
                "messages.saveDefaultSendAs send_as is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SAVEDEFAULTSENDAS, request)
            .await
    }

    pub async fn messages_set_chat_available_reactions(
        &self,
        request: protocol::MessagesSetChatAvailableReactionsRequest,
    ) -> Result<protocol::MessagesSetChatAvailableReactionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setChatAvailableReactions peer is required".into(),
            ));
        }
        if request.available_reactions.is_none() {
            return Err(SdkError::InternalError(
                "messages.setChatAvailableReactions available_reactions is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETCHATAVAILABLEREACTIONS, request)
            .await
    }

    pub async fn messages_hide_peer_settings_bar(
        &self,
        request: protocol::MessagesHidePeerSettingsBarRequest,
    ) -> Result<protocol::MessagesHidePeerSettingsBarResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.hidePeerSettingsBar peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_HIDEPEERSETTINGSBAR, request)
            .await
    }

    pub async fn messages_send_scheduled_messages(
        &self,
        request: protocol::MessagesSendScheduledMessagesRequest,
    ) -> Result<protocol::MessagesSendScheduledMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendScheduledMessages peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.sendScheduledMessages id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDSCHEDULEDMESSAGES, request)
            .await
    }

    pub async fn messages_delete_scheduled_messages(
        &self,
        request: protocol::MessagesDeleteScheduledMessagesRequest,
    ) -> Result<protocol::MessagesDeleteScheduledMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteScheduledMessages peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.deleteScheduledMessages id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETESCHEDULEDMESSAGES, request)
            .await
    }

    pub async fn messages_toggle_no_forwards(
        &self,
        request: protocol::MessagesToggleNoForwardsRequest,
    ) -> Result<protocol::MessagesToggleNoForwardsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.toggleNoForwards peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLENOFORWARDS, request)
            .await
    }

    pub async fn messages_set_default_history_ttl(
        &self,
        request: protocol::MessagesSetDefaultHistoryTtlRequest,
    ) -> Result<protocol::MessagesSetDefaultHistoryTtlResponse> {
        if request.period <= 0 {
            return Err(SdkError::InternalError(
                "messages.setDefaultHistoryTTL period must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETDEFAULTHISTORYTTL, request)
            .await
    }

    pub async fn messages_reorder_quick_replies(
        &self,
        request: protocol::MessagesReorderQuickRepliesRequest,
    ) -> Result<protocol::MessagesReorderQuickRepliesResponse> {
        if request.order.is_empty() || request.order.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.reorderQuickReplies order must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REORDERQUICKREPLIES, request)
            .await
    }

    pub async fn messages_check_quick_reply_shortcut(
        &self,
        request: protocol::MessagesCheckQuickReplyShortcutRequest,
    ) -> Result<protocol::MessagesCheckQuickReplyShortcutResponse> {
        if request.shortcut.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.checkQuickReplyShortcut shortcut cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CHECKQUICKREPLYSHORTCUT, request)
            .await
    }

    pub async fn messages_edit_quick_reply_shortcut(
        &self,
        request: protocol::MessagesEditQuickReplyShortcutRequest,
    ) -> Result<protocol::MessagesEditQuickReplyShortcutResponse> {
        if request.shortcut_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.editQuickReplyShortcut shortcut_id must be positive".into(),
            ));
        }
        if request.shortcut.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.editQuickReplyShortcut shortcut cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITQUICKREPLYSHORTCUT, request)
            .await
    }

    pub async fn messages_delete_quick_reply_shortcut(
        &self,
        request: protocol::MessagesDeleteQuickReplyShortcutRequest,
    ) -> Result<protocol::MessagesDeleteQuickReplyShortcutResponse> {
        if request.shortcut_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.deleteQuickReplyShortcut shortcut_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEQUICKREPLYSHORTCUT, request)
            .await
    }

    pub async fn messages_send_quick_reply_messages(
        &self,
        request: protocol::MessagesSendQuickReplyMessagesRequest,
    ) -> Result<protocol::MessagesSendQuickReplyMessagesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendQuickReplyMessages peer is required".into(),
            ));
        }
        if request.shortcut_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendQuickReplyMessages shortcut_id must be positive".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.sendQuickReplyMessages id must contain positive values".into(),
            ));
        }
        if request.random_id.is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendQuickReplyMessages random_id cannot be empty".into(),
            ));
        }
        if request.id.len() != request.random_id.len() {
            return Err(SdkError::InternalError(
                "messages.sendQuickReplyMessages id/random_id length mismatch".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDQUICKREPLYMESSAGES, request)
            .await
    }

    pub async fn messages_delete_quick_reply_messages(
        &self,
        request: protocol::MessagesDeleteQuickReplyMessagesRequest,
    ) -> Result<protocol::MessagesDeleteQuickReplyMessagesResponse> {
        if request.shortcut_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.deleteQuickReplyMessages shortcut_id must be positive".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.deleteQuickReplyMessages id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEQUICKREPLYMESSAGES, request)
            .await
    }

    pub async fn messages_toggle_paid_reaction_privacy(
        &self,
        request: protocol::MessagesTogglePaidReactionPrivacyRequest,
    ) -> Result<protocol::MessagesTogglePaidReactionPrivacyResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.togglePaidReactionPrivacy peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.togglePaidReactionPrivacy msg_id must be positive".into(),
            ));
        }
        if request.r#private.is_none() {
            return Err(SdkError::InternalError(
                "messages.togglePaidReactionPrivacy private is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLEPAIDREACTIONPRIVACY, request)
            .await
    }

    pub async fn messages_request_url_auth(
        &self,
        request: protocol::MessagesRequestUrlAuthRequest,
    ) -> Result<protocol::MessagesRequestUrlAuthResponse> {
        if request.msg_id.is_some_and(|msg_id| msg_id <= 0) {
            return Err(SdkError::InternalError(
                "messages.requestUrlAuth msg_id must be positive".into(),
            ));
        }
        if request.button_id.is_some_and(|button_id| button_id <= 0) {
            return Err(SdkError::InternalError(
                "messages.requestUrlAuth button_id must be positive".into(),
            ));
        }
        if request
            .url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestUrlAuth url cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTURLAUTH, request)
            .await
    }

    pub async fn messages_accept_url_auth(
        &self,
        request: protocol::MessagesAcceptUrlAuthRequest,
    ) -> Result<protocol::MessagesAcceptUrlAuthResponse> {
        if request.msg_id.is_some_and(|msg_id| msg_id <= 0) {
            return Err(SdkError::InternalError(
                "messages.acceptUrlAuth msg_id must be positive".into(),
            ));
        }
        if request.button_id.is_some_and(|button_id| button_id <= 0) {
            return Err(SdkError::InternalError(
                "messages.acceptUrlAuth button_id must be positive".into(),
            ));
        }
        if request
            .url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.acceptUrlAuth url cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_ACCEPTURLAUTH, request)
            .await
    }

    pub async fn messages_request_web_view(
        &self,
        request: protocol::MessagesRequestWebViewRequest,
    ) -> Result<protocol::MessagesRequestWebViewResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestWebView peer is required".into(),
            ));
        }
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestWebView bot is required".into(),
            ));
        }
        if request.platform.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.requestWebView platform cannot be empty".into(),
            ));
        }
        if request
            .url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestWebView url cannot be empty".into(),
            ));
        }
        if request
            .start_param
            .as_deref()
            .is_some_and(|start_param| start_param.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestWebView start_param cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTWEBVIEW, request)
            .await
    }

    pub async fn messages_prolong_web_view(
        &self,
        request: protocol::MessagesProlongWebViewRequest,
    ) -> Result<protocol::MessagesProlongWebViewResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.prolongWebView peer is required".into(),
            ));
        }
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.prolongWebView bot is required".into(),
            ));
        }
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.prolongWebView query_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_PROLONGWEBVIEW, request)
            .await
    }

    pub async fn messages_request_simple_web_view(
        &self,
        request: protocol::MessagesRequestSimpleWebViewRequest,
    ) -> Result<protocol::MessagesRequestSimpleWebViewResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestSimpleWebView bot is required".into(),
            ));
        }
        if request.platform.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.requestSimpleWebView platform cannot be empty".into(),
            ));
        }
        if request
            .url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestSimpleWebView url cannot be empty".into(),
            ));
        }
        if request
            .start_param
            .as_deref()
            .is_some_and(|start_param| start_param.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestSimpleWebView start_param cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTSIMPLEWEBVIEW, request)
            .await
    }

    pub async fn messages_send_web_view_result_message(
        &self,
        request: protocol::MessagesSendWebViewResultMessageRequest,
    ) -> Result<protocol::MessagesSendWebViewResultMessageResponse> {
        if request.bot_query_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendWebViewResultMessage bot_query_id cannot be empty".into(),
            ));
        }
        if request.result.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendWebViewResultMessage result is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDWEBVIEWRESULTMESSAGE, request)
            .await
    }

    pub async fn messages_send_web_view_data(
        &self,
        request: protocol::MessagesSendWebViewDataRequest,
    ) -> Result<protocol::MessagesSendWebViewDataResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendWebViewData bot is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendWebViewData random_id cannot be zero".into(),
            ));
        }
        if request.button_text.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendWebViewData button_text cannot be empty".into(),
            ));
        }
        if request.data.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendWebViewData data cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDWEBVIEWDATA, request)
            .await
    }

    pub async fn messages_request_app_web_view(
        &self,
        request: protocol::MessagesRequestAppWebViewRequest,
    ) -> Result<protocol::MessagesRequestAppWebViewResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestAppWebView peer is required".into(),
            ));
        }
        if request.app.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestAppWebView app is required".into(),
            ));
        }
        if request.platform.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.requestAppWebView platform cannot be empty".into(),
            ));
        }
        if request
            .start_param
            .as_deref()
            .is_some_and(|start_param| start_param.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestAppWebView start_param cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTAPPWEBVIEW, request)
            .await
    }

    pub async fn messages_request_main_web_view(
        &self,
        request: protocol::MessagesRequestMainWebViewRequest,
    ) -> Result<protocol::MessagesRequestMainWebViewResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestMainWebView peer is required".into(),
            ));
        }
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestMainWebView bot is required".into(),
            ));
        }
        if request.platform.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.requestMainWebView platform cannot be empty".into(),
            ));
        }
        if request
            .start_param
            .as_deref()
            .is_some_and(|start_param| start_param.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.requestMainWebView start_param cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTMAINWEBVIEW, request)
            .await
    }

    pub async fn messages_view_sponsored_message(
        &self,
        request: protocol::MessagesViewSponsoredMessageRequest,
    ) -> Result<protocol::MessagesViewSponsoredMessageResponse> {
        if request.random_id.is_empty() {
            return Err(SdkError::InternalError(
                "messages.viewSponsoredMessage random_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_VIEWSPONSOREDMESSAGE, request)
            .await
    }

    pub async fn messages_click_sponsored_message(
        &self,
        request: protocol::MessagesClickSponsoredMessageRequest,
    ) -> Result<protocol::MessagesClickSponsoredMessageResponse> {
        if request.random_id.is_empty() {
            return Err(SdkError::InternalError(
                "messages.clickSponsoredMessage random_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CLICKSPONSOREDMESSAGE, request)
            .await
    }

    pub async fn messages_report_sponsored_message(
        &self,
        request: protocol::MessagesReportSponsoredMessageRequest,
    ) -> Result<protocol::MessagesReportSponsoredMessageResponse> {
        if request.random_id.is_empty() {
            return Err(SdkError::InternalError(
                "messages.reportSponsoredMessage random_id cannot be empty".into(),
            ));
        }
        if request.option.is_empty() {
            return Err(SdkError::InternalError(
                "messages.reportSponsoredMessage option cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORTSPONSOREDMESSAGE, request)
            .await
    }

    pub async fn messages_save_gif(
        &self,
        request: protocol::MessagesSaveGifRequest,
    ) -> Result<protocol::MessagesSaveGifResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.saveGif id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SAVEGIF, request)
            .await
    }

    pub async fn messages_toggle_sticker_sets(
        &self,
        request: protocol::MessagesToggleStickerSetsRequest,
    ) -> Result<protocol::MessagesToggleStickerSetsResponse> {
        if request.stickersets.is_empty() {
            return Err(SdkError::InternalError(
                "messages.toggleStickerSets stickersets cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLESTICKERSETS, request)
            .await
    }

    pub async fn messages_set_default_reaction(
        &self,
        request: protocol::MessagesSetDefaultReactionRequest,
    ) -> Result<protocol::MessagesSetDefaultReactionResponse> {
        if request.reaction.is_none() {
            return Err(SdkError::InternalError(
                "messages.setDefaultReaction reaction is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETDEFAULTREACTION, request)
            .await
    }

    pub async fn messages_translate_text(
        &self,
        request: protocol::MessagesTranslateTextRequest,
    ) -> Result<protocol::MessagesTranslateTextResponse> {
        if request.to_lang.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.translateText to_lang cannot be empty".into(),
            ));
        }
        if request.id.is_empty() && request.text.is_empty() {
            return Err(SdkError::InternalError(
                "messages.translateText id or text must be provided".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TRANSLATETEXT, request)
            .await
    }

    pub async fn messages_toggle_bot_in_attach_menu(
        &self,
        request: protocol::MessagesToggleBotInAttachMenuRequest,
    ) -> Result<protocol::MessagesToggleBotInAttachMenuResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.toggleBotInAttachMenu bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLEBOTINATTACHMENU, request)
            .await
    }

    pub async fn messages_transcribe_audio(
        &self,
        request: protocol::MessagesTranscribeAudioRequest,
    ) -> Result<protocol::MessagesTranscribeAudioResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.transcribeAudio peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.transcribeAudio msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TRANSCRIBEAUDIO, request)
            .await
    }

    pub async fn messages_rate_transcribed_audio(
        &self,
        request: protocol::MessagesRateTranscribedAudioRequest,
    ) -> Result<protocol::MessagesRateTranscribedAudioResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.rateTranscribedAudio peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.rateTranscribedAudio msg_id must be positive".into(),
            ));
        }
        if request.transcription_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.rateTranscribedAudio transcription_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_RATETRANSCRIBEDAUDIO, request)
            .await
    }

    pub async fn messages_toggle_peer_translations(
        &self,
        request: protocol::MessagesTogglePeerTranslationsRequest,
    ) -> Result<protocol::MessagesTogglePeerTranslationsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.togglePeerTranslations peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLEPEERTRANSLATIONS, request)
            .await
    }

    pub async fn messages_update_saved_reaction_tag(
        &self,
        request: protocol::MessagesUpdateSavedReactionTagRequest,
    ) -> Result<protocol::MessagesUpdateSavedReactionTagResponse> {
        if request.reaction.is_none() {
            return Err(SdkError::InternalError(
                "messages.updateSavedReactionTag reaction is required".into(),
            ));
        }
        if request
            .title
            .as_deref()
            .is_some_and(|title| title.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.updateSavedReactionTag title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPDATESAVEDREACTIONTAG, request)
            .await
    }

    pub async fn messages_save_prepared_inline_message(
        &self,
        request: protocol::MessagesSavePreparedInlineMessageRequest,
    ) -> Result<protocol::MessagesSavePreparedInlineMessageResponse> {
        if request.result.is_none() {
            return Err(SdkError::InternalError(
                "messages.savePreparedInlineMessage result is required".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.savePreparedInlineMessage user_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SAVEPREPAREDINLINEMESSAGE, request)
            .await
    }

    pub async fn messages_search_stickers(
        &self,
        request: protocol::MessagesSearchStickersRequest,
    ) -> Result<protocol::MessagesSearchStickersResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchStickers q cannot be empty".into(),
            ));
        }
        if request.emoticon.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchStickers emoticon cannot be empty".into(),
            ));
        }
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "messages.searchStickers offset cannot be negative".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.searchStickers limit must be positive".into(),
            ));
        }
        if request
            .lang_code
            .iter()
            .any(|lang_code| lang_code.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.searchStickers lang_code values cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHSTICKERS, request)
            .await
    }

    pub async fn messages_delete_exported_chat_invite(
        &self,
        request: protocol::MessagesDeleteExportedChatInviteRequest,
    ) -> Result<protocol::MessagesDeleteExportedChatInviteResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteExportedChatInvite peer is required".into(),
            ));
        }
        if request.link.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.deleteExportedChatInvite link cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEEXPORTEDCHATINVITE, request)
            .await
    }

    pub async fn messages_delete_revoked_exported_chat_invites(
        &self,
        request: protocol::MessagesDeleteRevokedExportedChatInvitesRequest,
    ) -> Result<protocol::MessagesDeleteRevokedExportedChatInvitesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteRevokedExportedChatInvites peer is required".into(),
            ));
        }
        if request.admin_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteRevokedExportedChatInvites admin_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(
            API_METHOD_MESSAGES_DELETEREVOKEDEXPORTEDCHATINVITES,
            request,
        )
        .await
    }

    pub async fn messages_edit_exported_chat_invite(
        &self,
        request: protocol::MessagesEditExportedChatInviteRequest,
    ) -> Result<protocol::MessagesEditExportedChatInviteResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.editExportedChatInvite peer is required".into(),
            ));
        }
        if request.link.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.editExportedChatInvite link cannot be empty".into(),
            ));
        }
        if request
            .expire_date
            .is_some_and(|expire_date| expire_date <= 0)
        {
            return Err(SdkError::InternalError(
                "messages.editExportedChatInvite expire_date must be positive".into(),
            ));
        }
        if request
            .usage_limit
            .is_some_and(|usage_limit| usage_limit <= 0)
        {
            return Err(SdkError::InternalError(
                "messages.editExportedChatInvite usage_limit must be positive".into(),
            ));
        }
        if request
            .title
            .as_deref()
            .is_some_and(|title| title.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.editExportedChatInvite title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITEXPORTEDCHATINVITE, request)
            .await
    }

    pub async fn messages_edit_fact_check(
        &self,
        request: protocol::MessagesEditFactCheckRequest,
    ) -> Result<protocol::MessagesEditFactCheckResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.editFactCheck peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.editFactCheck msg_id must be positive".into(),
            ));
        }
        if request.text.is_none() {
            return Err(SdkError::InternalError(
                "messages.editFactCheck text is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITFACTCHECK, request)
            .await
    }

    pub async fn messages_delete_fact_check(
        &self,
        request: protocol::MessagesDeleteFactCheckRequest,
    ) -> Result<protocol::MessagesDeleteFactCheckResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteFactCheck peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.deleteFactCheck msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEFACTCHECK, request)
            .await
    }

    pub async fn messages_report_messages_delivery(
        &self,
        request: protocol::MessagesReportMessagesDeliveryRequest,
    ) -> Result<protocol::MessagesReportMessagesDeliveryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reportMessagesDelivery peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.reportMessagesDelivery id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORTMESSAGESDELIVERY, request)
            .await
    }

    pub async fn messages_report_spam(
        &self,
        request: protocol::MessagesReportSpamRequest,
    ) -> Result<protocol::MessagesReportSpamResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reportSpam peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORTSPAM, request)
            .await
    }

    pub async fn messages_report_reaction(
        &self,
        request: protocol::MessagesReportReactionRequest,
    ) -> Result<protocol::MessagesReportReactionResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reportReaction peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.reportReaction id must be positive".into(),
            ));
        }
        if request.reaction_peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reportReaction reaction_peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORTREACTION, request)
            .await
    }

    pub async fn messages_send_vote(
        &self,
        request: protocol::MessagesSendVoteRequest,
    ) -> Result<protocol::MessagesSendVoteResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendVote peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendVote msg_id must be positive".into(),
            ));
        }
        if request.options.is_empty() || request.options.iter().any(|option| option.is_empty()) {
            return Err(SdkError::InternalError(
                "messages.sendVote options must contain non-empty values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDVOTE, request)
            .await
    }

    pub async fn messages_send_paid_reaction(
        &self,
        request: protocol::MessagesSendPaidReactionRequest,
    ) -> Result<protocol::MessagesSendPaidReactionResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendPaidReaction peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendPaidReaction msg_id must be positive".into(),
            ));
        }
        if request.count <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendPaidReaction count must be positive".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendPaidReaction random_id cannot be zero".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDPAIDREACTION, request)
            .await
    }

    pub async fn messages_set_history_ttl(
        &self,
        request: protocol::MessagesSetHistoryTtlRequest,
    ) -> Result<protocol::MessagesSetHistoryTtlResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setHistoryTTL peer is required".into(),
            ));
        }
        if request.period <= 0 {
            return Err(SdkError::InternalError(
                "messages.setHistoryTTL period must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETHISTORYTTL, request)
            .await
    }

    pub async fn messages_set_chat_theme(
        &self,
        request: protocol::MessagesSetChatThemeRequest,
    ) -> Result<protocol::MessagesSetChatThemeResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setChatTheme peer is required".into(),
            ));
        }
        if request.theme.is_none() {
            return Err(SdkError::InternalError(
                "messages.setChatTheme theme is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETCHATTHEME, request)
            .await
    }

    pub async fn messages_set_chat_wall_paper(
        &self,
        request: protocol::MessagesSetChatWallPaperRequest,
    ) -> Result<protocol::MessagesSetChatWallPaperResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setChatWallPaper peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETCHATWALLPAPER, request)
            .await
    }

    pub async fn messages_send_bot_requested_peer(
        &self,
        request: protocol::MessagesSendBotRequestedPeerRequest,
    ) -> Result<protocol::MessagesSendBotRequestedPeerResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendBotRequestedPeer peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendBotRequestedPeer msg_id must be positive".into(),
            ));
        }
        if request.button_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendBotRequestedPeer button_id must be positive".into(),
            ));
        }
        if request.requested_peers.is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendBotRequestedPeer requested_peers cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDBOTREQUESTEDPEER, request)
            .await
    }

    pub async fn messages_save_draft(
        &self,
        request: protocol::MessagesSaveDraftRequest,
    ) -> Result<protocol::MessagesSaveDraftResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.saveDraft peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SAVEDRAFT, request)
            .await
    }

    pub async fn messages_search(
        &self,
        request: protocol::MessagesSearchRequest,
    ) -> Result<protocol::MessagesSearchResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.search peer is required".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "messages.search filter is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.search limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCH, request)
            .await
    }

    /// Searches one exact Wire2 PLAIN conversation using the session's authenticated transport.
    pub async fn search_wire2_messages(
        &self,
        conversation: protocol::ConversationRef,
        query: String,
        before_conv_seq: i64,
        limit: i32,
    ) -> Result<protocol::MessagesSearchResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCH, protocol::MessagesSearchRequest {
            conversation: Some(conversation),
            q: query,
            before_conv_seq,
            limit,
            ..Default::default()
        }).await
    }

    pub async fn messages_search_emoji_sticker_sets(
        &self,
        request: protocol::MessagesSearchEmojiStickerSetsRequest,
    ) -> Result<protocol::MessagesSearchEmojiStickerSetsResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchEmojiStickerSets q cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHEMOJISTICKERSETS, request)
            .await
    }

    pub async fn messages_send_inline_bot_result(
        &self,
        request: protocol::MessagesSendInlineBotResultRequest,
    ) -> Result<protocol::MessagesSendInlineBotResultResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendInlineBotResult peer is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendInlineBotResult random_id cannot be zero".into(),
            ));
        }
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.sendInlineBotResult query_id must be positive".into(),
            ));
        }
        if request.id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendInlineBotResult id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDINLINEBOTRESULT, request)
            .await
    }

    pub async fn messages_set_inline_bot_results(
        &self,
        request: protocol::MessagesSetInlineBotResultsRequest,
    ) -> Result<protocol::MessagesSetInlineBotResultsResponse> {
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.setInlineBotResults query_id must be positive".into(),
            ));
        }
        if request.results.is_empty() {
            return Err(SdkError::InternalError(
                "messages.setInlineBotResults results cannot be empty".into(),
            ));
        }
        if request.cache_time < 0 {
            return Err(SdkError::InternalError(
                "messages.setInlineBotResults cache_time cannot be negative".into(),
            ));
        }
        if request
            .next_offset
            .as_deref()
            .is_some_and(|next_offset| next_offset.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.setInlineBotResults next_offset cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETINLINEBOTRESULTS, request)
            .await
    }

    pub async fn messages_set_bot_callback_answer(
        &self,
        request: protocol::MessagesSetBotCallbackAnswerRequest,
    ) -> Result<protocol::MessagesSetBotCallbackAnswerResponse> {
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.setBotCallbackAnswer query_id must be positive".into(),
            ));
        }
        if request.cache_time < 0 {
            return Err(SdkError::InternalError(
                "messages.setBotCallbackAnswer cache_time cannot be negative".into(),
            ));
        }
        if request
            .message
            .as_deref()
            .is_some_and(|message| message.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.setBotCallbackAnswer message cannot be empty".into(),
            ));
        }
        if request
            .url
            .as_deref()
            .is_some_and(|url| url.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.setBotCallbackAnswer url cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETBOTCALLBACKANSWER, request)
            .await
    }

    pub async fn messages_set_bot_precheckout_results(
        &self,
        request: protocol::MessagesSetBotPrecheckoutResultsRequest,
    ) -> Result<protocol::MessagesSetBotPrecheckoutResultsResponse> {
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.setBotPrecheckoutResults query_id must be positive".into(),
            ));
        }
        if request
            .error
            .as_deref()
            .is_some_and(|error| error.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.setBotPrecheckoutResults error cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETBOTPRECHECKOUTRESULTS, request)
            .await
    }

    pub async fn messages_set_bot_shipping_results(
        &self,
        request: protocol::MessagesSetBotShippingResultsRequest,
    ) -> Result<protocol::MessagesSetBotShippingResultsResponse> {
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.setBotShippingResults query_id must be positive".into(),
            ));
        }
        if request
            .error
            .as_deref()
            .is_some_and(|error| error.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.setBotShippingResults error cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETBOTSHIPPINGRESULTS, request)
            .await
    }

    pub async fn messages_send_screenshot_notification(
        &self,
        request: protocol::MessagesSendScreenshotNotificationRequest,
    ) -> Result<protocol::MessagesSendScreenshotNotificationResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendScreenshotNotification peer is required".into(),
            ));
        }
        if request.reply_to.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendScreenshotNotification reply_to is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendScreenshotNotification random_id cannot be zero".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDSCREENSHOTNOTIFICATION, request)
            .await
    }

    pub async fn messages_toggle_suggested_post_approval(
        &self,
        request: protocol::MessagesToggleSuggestedPostApprovalRequest,
    ) -> Result<protocol::MessagesToggleSuggestedPostApprovalResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.toggleSuggestedPostApproval peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.toggleSuggestedPostApproval msg_id must be positive".into(),
            ));
        }
        if request
            .reject_comment
            .as_deref()
            .is_some_and(|reject_comment| reject_comment.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.toggleSuggestedPostApproval reject_comment cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLESUGGESTEDPOSTAPPROVAL, request)
            .await
    }

    pub async fn messages_toggle_todo_completed(
        &self,
        request: protocol::MessagesToggleTodoCompletedRequest,
    ) -> Result<protocol::MessagesToggleTodoCompletedResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.toggleTodoCompleted peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.toggleTodoCompleted msg_id must be positive".into(),
            ));
        }
        if request.completed.is_empty() && request.incompleted.is_empty() {
            return Err(SdkError::InternalError(
                "messages.toggleTodoCompleted completed/incompleted cannot both be empty".into(),
            ));
        }
        if request.completed.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.toggleTodoCompleted completed values must be positive".into(),
            ));
        }
        if request.incompleted.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.toggleTodoCompleted incompleted values must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLETODOCOMPLETED, request)
            .await
    }

    pub async fn messages_upload_media(
        &self,
        request: protocol::MessagesUploadMediaRequest,
    ) -> Result<protocol::MessagesUploadMediaResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadMedia peer is required".into(),
            ));
        }
        if request.media.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadMedia media is required".into(),
            ));
        }
        if request
            .business_connection_id
            .as_deref()
            .is_some_and(|business_connection_id| business_connection_id.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.uploadMedia business_connection_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPLOADMEDIA, request)
            .await
    }

    pub async fn messages_start_bot(
        &self,
        request: protocol::MessagesStartBotRequest,
    ) -> Result<protocol::MessagesStartBotResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "messages.startBot bot is required".into(),
            ));
        }
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.startBot peer is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.startBot random_id cannot be zero".into(),
            ));
        }
        if request.start_param.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.startBot start_param cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_STARTBOT, request)
            .await
    }

    pub async fn messages_append_todo_list(
        &self,
        request: protocol::MessagesAppendTodoListRequest,
    ) -> Result<protocol::MessagesAppendTodoListResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.appendTodoList peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.appendTodoList msg_id must be positive".into(),
            ));
        }
        if request.list.is_empty() {
            return Err(SdkError::InternalError(
                "messages.appendTodoList list cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_APPENDTODOLIST, request)
            .await
    }

    pub async fn messages_check_chat_invite(
        &self,
        request: protocol::MessagesCheckChatInviteRequest,
    ) -> Result<protocol::MessagesCheckChatInviteResponse> {
        if request.hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.checkChatInvite hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CHECKCHATINVITE, request)
            .await
    }

    pub async fn messages_check_history_import(
        &self,
        request: protocol::MessagesCheckHistoryImportRequest,
    ) -> Result<protocol::MessagesCheckHistoryImportResponse> {
        if request.import_head.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.checkHistoryImport import_head cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CHECKHISTORYIMPORT, request)
            .await
    }

    pub async fn messages_check_history_import_peer(
        &self,
        request: protocol::MessagesCheckHistoryImportPeerRequest,
    ) -> Result<protocol::MessagesCheckHistoryImportPeerResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.checkHistoryImportPeer peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CHECKHISTORYIMPORTPEER, request)
            .await
    }

    pub async fn messages_delete_history(
        &self,
        request: protocol::MessagesDeleteHistoryRequest,
    ) -> Result<protocol::MessagesDeleteHistoryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteHistory peer is required".into(),
            ));
        }
        if request.max_id < 0 {
            return Err(SdkError::InternalError(
                "messages.deleteHistory max_id cannot be negative".into(),
            ));
        }
        if request.min_date.is_some_and(|min_date| min_date < 0) {
            return Err(SdkError::InternalError(
                "messages.deleteHistory min_date cannot be negative".into(),
            ));
        }
        if request.max_date.is_some_and(|max_date| max_date < 0) {
            return Err(SdkError::InternalError(
                "messages.deleteHistory max_date cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEHISTORY, request)
            .await
    }

    pub async fn messages_delete_phone_call_history(
        &self,
        request: protocol::MessagesDeletePhoneCallHistoryRequest,
    ) -> Result<protocol::MessagesDeletePhoneCallHistoryResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETEPHONECALLHISTORY, request)
            .await
    }

    pub async fn messages_delete_saved_history(
        &self,
        request: protocol::MessagesDeleteSavedHistoryRequest,
    ) -> Result<protocol::MessagesDeleteSavedHistoryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.deleteSavedHistory peer is required".into(),
            ));
        }
        if request.max_id < 0 {
            return Err(SdkError::InternalError(
                "messages.deleteSavedHistory max_id cannot be negative".into(),
            ));
        }
        if request.min_date.is_some_and(|min_date| min_date < 0) {
            return Err(SdkError::InternalError(
                "messages.deleteSavedHistory min_date cannot be negative".into(),
            ));
        }
        if request.max_date.is_some_and(|max_date| max_date < 0) {
            return Err(SdkError::InternalError(
                "messages.deleteSavedHistory max_date cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DELETESAVEDHISTORY, request)
            .await
    }

    pub async fn messages_edit_chat_photo(
        &self,
        request: protocol::MessagesEditChatPhotoRequest,
    ) -> Result<protocol::MessagesEditChatPhotoResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.editChatPhoto chat_id must be positive".into(),
            ));
        }
        if request.photo.is_none() {
            return Err(SdkError::InternalError(
                "messages.editChatPhoto photo is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITCHATPHOTO, request)
            .await
    }

    pub async fn messages_export_chat_invite(
        &self,
        request: protocol::MessagesExportChatInviteRequest,
    ) -> Result<protocol::MessagesExportChatInviteResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.exportChatInvite peer is required".into(),
            ));
        }
        if request
            .expire_date
            .is_some_and(|expire_date| expire_date <= 0)
        {
            return Err(SdkError::InternalError(
                "messages.exportChatInvite expire_date must be positive".into(),
            ));
        }
        if request
            .usage_limit
            .is_some_and(|usage_limit| usage_limit <= 0)
        {
            return Err(SdkError::InternalError(
                "messages.exportChatInvite usage_limit must be positive".into(),
            ));
        }
        if request
            .title
            .as_deref()
            .is_some_and(|title| title.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.exportChatInvite title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EXPORTCHATINVITE, request)
            .await
    }

    pub async fn messages_import_chat_invite(
        &self,
        request: protocol::MessagesImportChatInviteRequest,
    ) -> Result<protocol::MessagesImportChatInviteResponse> {
        if request.hash.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.importChatInvite hash cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_IMPORTCHATINVITE, request)
            .await
    }

    pub async fn messages_init_history_import(
        &self,
        request: protocol::MessagesInitHistoryImportRequest,
    ) -> Result<protocol::MessagesInitHistoryImportResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.initHistoryImport peer is required".into(),
            ));
        }
        if request.file.is_none() {
            return Err(SdkError::InternalError(
                "messages.initHistoryImport file is required".into(),
            ));
        }
        if request.media_count < 0 {
            return Err(SdkError::InternalError(
                "messages.initHistoryImport media_count cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_INITHISTORYIMPORT, request)
            .await
    }

    pub async fn messages_install_sticker_set(
        &self,
        request: protocol::MessagesInstallStickerSetRequest,
    ) -> Result<protocol::MessagesInstallStickerSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "messages.installStickerSet stickerset is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_INSTALLSTICKERSET, request)
            .await
    }

    pub async fn messages_migrate_chat(
        &self,
        request: protocol::MessagesMigrateChatRequest,
    ) -> Result<protocol::MessagesMigrateChatResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.migrateChat chat_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_MIGRATECHAT, request)
            .await
    }

    pub async fn messages_read_saved_history(
        &self,
        request: protocol::MessagesReadSavedHistoryRequest,
    ) -> Result<protocol::MessagesReadSavedHistoryResponse> {
        if request.parent_peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readSavedHistory parent_peer is required".into(),
            ));
        }
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readSavedHistory peer is required".into(),
            ));
        }
        if request.max_id < 0 {
            return Err(SdkError::InternalError(
                "messages.readSavedHistory max_id cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READSAVEDHISTORY, request)
            .await
    }

    pub async fn messages_reorder_sticker_sets(
        &self,
        request: protocol::MessagesReorderStickerSetsRequest,
    ) -> Result<protocol::MessagesReorderStickerSetsResponse> {
        if request.order.is_empty() || request.order.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.reorderStickerSets order must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REORDERSTICKERSETS, request)
            .await
    }

    pub async fn messages_set_game_score(
        &self,
        request: protocol::MessagesSetGameScoreRequest,
    ) -> Result<protocol::MessagesSetGameScoreResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setGameScore peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.setGameScore id must be positive".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.setGameScore user_id is required".into(),
            ));
        }
        if request.score < 0 {
            return Err(SdkError::InternalError(
                "messages.setGameScore score cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETGAMESCORE, request)
            .await
    }

    pub async fn messages_set_inline_game_score(
        &self,
        request: protocol::MessagesSetInlineGameScoreRequest,
    ) -> Result<protocol::MessagesSetInlineGameScoreResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.setInlineGameScore id is required".into(),
            ));
        }
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.setInlineGameScore user_id is required".into(),
            ));
        }
        if request.score < 0 {
            return Err(SdkError::InternalError(
                "messages.setInlineGameScore score cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETINLINEGAMESCORE, request)
            .await
    }

    pub async fn messages_start_history_import(
        &self,
        request: protocol::MessagesStartHistoryImportRequest,
    ) -> Result<protocol::MessagesStartHistoryImportResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.startHistoryImport peer is required".into(),
            ));
        }
        if request.import_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.startHistoryImport import_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_STARTHISTORYIMPORT, request)
            .await
    }

    pub async fn messages_uninstall_sticker_set(
        &self,
        request: protocol::MessagesUninstallStickerSetRequest,
    ) -> Result<protocol::MessagesUninstallStickerSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "messages.uninstallStickerSet stickerset is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UNINSTALLSTICKERSET, request)
            .await
    }

    pub async fn messages_upload_imported_media(
        &self,
        request: protocol::MessagesUploadImportedMediaRequest,
    ) -> Result<protocol::MessagesUploadImportedMediaResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadImportedMedia peer is required".into(),
            ));
        }
        if request.import_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.uploadImportedMedia import_id must be positive".into(),
            ));
        }
        if request.file_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.uploadImportedMedia file_name cannot be empty".into(),
            ));
        }
        if request.media.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadImportedMedia media is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPLOADIMPORTEDMEDIA, request)
            .await
    }

    pub async fn messages_accept_encryption(
        &self,
        request: protocol::MessagesAcceptEncryptionRequest,
    ) -> Result<protocol::MessagesAcceptEncryptionResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.acceptEncryption peer is required".into(),
            ));
        }
        if request.g_b.is_empty() {
            return Err(SdkError::InternalError(
                "messages.acceptEncryption g_b cannot be empty".into(),
            ));
        }
        if request.key_fingerprint == 0 {
            return Err(SdkError::InternalError(
                "messages.acceptEncryption key_fingerprint cannot be zero".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_ACCEPTENCRYPTION, request)
            .await
    }

    pub async fn messages_discard_encryption(
        &self,
        request: protocol::MessagesDiscardEncryptionRequest,
    ) -> Result<protocol::MessagesDiscardEncryptionResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.discardEncryption chat_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_DISCARDENCRYPTION, request)
            .await
    }

    pub async fn messages_edit_chat_default_banned_rights(
        &self,
        request: protocol::MessagesEditChatDefaultBannedRightsRequest,
    ) -> Result<protocol::MessagesEditChatDefaultBannedRightsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.editChatDefaultBannedRights peer is required".into(),
            ));
        }
        if request.banned_rights.is_none() {
            return Err(SdkError::InternalError(
                "messages.editChatDefaultBannedRights banned_rights is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITCHATDEFAULTBANNEDRIGHTS, request)
            .await
    }

    pub async fn messages_edit_inline_bot_message(
        &self,
        request: protocol::MessagesEditInlineBotMessageRequest,
    ) -> Result<protocol::MessagesEditInlineBotMessageResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.editInlineBotMessage id is required".into(),
            ));
        }
        if request.message.is_none()
            && request.media.is_none()
            && request.reply_markup.is_none()
            && request.entities.is_empty()
        {
            return Err(SdkError::InternalError(
                "messages.editInlineBotMessage no edit payload provided".into(),
            ));
        }
        if request
            .message
            .as_deref()
            .is_some_and(|message| message.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "messages.editInlineBotMessage message cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_EDITINLINEBOTMESSAGE, request)
            .await
    }

    pub async fn messages_fave_sticker(
        &self,
        request: protocol::MessagesFaveStickerRequest,
    ) -> Result<protocol::MessagesFaveStickerResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.faveSticker id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_FAVESTICKER, request)
            .await
    }

    pub async fn messages_read_encrypted_history(
        &self,
        request: protocol::MessagesReadEncryptedHistoryRequest,
    ) -> Result<protocol::MessagesReadEncryptedHistoryResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readEncryptedHistory peer is required".into(),
            ));
        }
        if request.max_date < 0 {
            return Err(SdkError::InternalError(
                "messages.readEncryptedHistory max_date cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READENCRYPTEDHISTORY, request)
            .await
    }

    pub async fn messages_received_queue(
        &self,
        request: protocol::MessagesReceivedQueueRequest,
    ) -> Result<protocol::MessagesReceivedQueueResponse> {
        if request.max_qts < 0 {
            return Err(SdkError::InternalError(
                "messages.receivedQueue max_qts cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_RECEIVEDQUEUE, request)
            .await
    }

    pub async fn messages_reorder_pinned_forum_topics(
        &self,
        request: protocol::MessagesReorderPinnedForumTopicsRequest,
    ) -> Result<protocol::MessagesReorderPinnedForumTopicsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reorderPinnedForumTopics peer is required".into(),
            ));
        }
        if request.order.is_empty() || request.order.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.reorderPinnedForumTopics order must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REORDERPINNEDFORUMTOPICS, request)
            .await
    }

    pub async fn messages_report(
        &self,
        request: protocol::MessagesReportRequest,
    ) -> Result<protocol::MessagesReportResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.report peer is required".into(),
            ));
        }
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.report id must contain positive values".into(),
            ));
        }
        if request.option.is_empty() {
            return Err(SdkError::InternalError(
                "messages.report option cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORT, request)
            .await
    }

    pub async fn messages_report_encrypted_spam(
        &self,
        request: protocol::MessagesReportEncryptedSpamRequest,
    ) -> Result<protocol::MessagesReportEncryptedSpamResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.reportEncryptedSpam peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REPORTENCRYPTEDSPAM, request)
            .await
    }

    pub async fn messages_request_encryption(
        &self,
        request: protocol::MessagesRequestEncryptionRequest,
    ) -> Result<protocol::MessagesRequestEncryptionResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.requestEncryption user_id is required".into(),
            ));
        }
        if request.random_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.requestEncryption random_id must be positive".into(),
            ));
        }
        if request.g_a.is_empty() {
            return Err(SdkError::InternalError(
                "messages.requestEncryption g_a cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REQUESTENCRYPTION, request)
            .await
    }

    pub async fn messages_send_encrypted(
        &self,
        request: protocol::MessagesSendEncryptedRequest,
    ) -> Result<protocol::MessagesSendEncryptedResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendEncrypted peer is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendEncrypted random_id cannot be zero".into(),
            ));
        }
        if request.data.is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendEncrypted data cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDENCRYPTED, request)
            .await
    }

    pub async fn messages_send_encrypted_file(
        &self,
        request: protocol::MessagesSendEncryptedFileRequest,
    ) -> Result<protocol::MessagesSendEncryptedFileResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedFile peer is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedFile random_id cannot be zero".into(),
            ));
        }
        if request.data.is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedFile data cannot be empty".into(),
            ));
        }
        if request.file.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedFile file is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDENCRYPTEDFILE, request)
            .await
    }

    pub async fn messages_send_encrypted_service(
        &self,
        request: protocol::MessagesSendEncryptedServiceRequest,
    ) -> Result<protocol::MessagesSendEncryptedServiceResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedService peer is required".into(),
            ));
        }
        if request.random_id == 0 {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedService random_id cannot be zero".into(),
            ));
        }
        if request.data.is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendEncryptedService data cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDENCRYPTEDSERVICE, request)
            .await
    }

    pub async fn messages_set_encrypted_typing(
        &self,
        request: protocol::MessagesSetEncryptedTypingRequest,
    ) -> Result<protocol::MessagesSetEncryptedTypingResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setEncryptedTyping peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETENCRYPTEDTYPING, request)
            .await
    }

    pub async fn messages_get_common_chats(
        &self,
        request: protocol::MessagesGetCommonChatsRequest,
    ) -> Result<protocol::MessagesGetCommonChatsResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "messages.getCommonChats user_id is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getCommonChats limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETCOMMONCHATS, request)
            .await
    }

    pub async fn messages_get_poll_results(
        &self,
        request: protocol::MessagesGetPollResultsRequest,
    ) -> Result<protocol::MessagesGetPollResultsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getPollResults peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getPollResults msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPOLLRESULTS, request)
            .await
    }

    pub async fn messages_get_onlines(
        &self,
        request: protocol::MessagesGetOnlinesRequest,
    ) -> Result<protocol::MessagesGetOnlinesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getOnlines peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETONLINES, request)
            .await
    }

    pub async fn messages_get_emoji_keywords(
        &self,
        request: protocol::MessagesGetEmojiKeywordsRequest,
    ) -> Result<protocol::MessagesGetEmojiKeywordsResponse> {
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getEmojiKeywords lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIKEYWORDS, request)
            .await
    }

    pub async fn messages_get_emoji_keywords_difference(
        &self,
        request: protocol::MessagesGetEmojiKeywordsDifferenceRequest,
    ) -> Result<protocol::MessagesGetEmojiKeywordsDifferenceResponse> {
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getEmojiKeywordsDifference lang_code cannot be empty".into(),
            ));
        }
        if request.from_version < 0 {
            return Err(SdkError::InternalError(
                "messages.getEmojiKeywordsDifference from_version cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIKEYWORDSDIFFERENCE, request)
            .await
    }

    pub async fn messages_get_emoji_keywords_languages(
        &self,
        request: protocol::MessagesGetEmojiKeywordsLanguagesRequest,
    ) -> Result<protocol::MessagesGetEmojiKeywordsLanguagesResponse> {
        if request.lang_codes.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getEmojiKeywordsLanguages lang_codes cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIKEYWORDSLANGUAGES, request)
            .await
    }

    pub async fn messages_get_emoji_url(
        &self,
        request: protocol::MessagesGetEmojiUrlRequest,
    ) -> Result<protocol::MessagesGetEmojiUrlResponse> {
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.getEmojiURL lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIURL, request)
            .await
    }

    pub async fn messages_get_poll_votes(
        &self,
        request: protocol::MessagesGetPollVotesRequest,
    ) -> Result<protocol::MessagesGetPollVotesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getPollVotes peer is required".into(),
            ));
        }
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getPollVotes id must be positive".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getPollVotes limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPOLLVOTES, request)
            .await
    }

    pub async fn messages_get_dialogs_page(
        &self,
        limit: i32,
        offset_date: i32,
        offset_id: i32,
        offset_peer: Option<InputPeer>,
    ) -> Result<protocol::MessagesGetDialogsResponse> {
        self.messages_get_dialogs(protocol::MessagesGetDialogsRequest {
            exclude_pinned: None,
            folder_id: None,
            offset_date,
            offset_id,
            offset_peer: Some(offset_peer.unwrap_or_else(input_peer_empty)),
            limit,
            hash: 0,
            ..Default::default()
        })
        .await
    }

    pub async fn messages_get_messages(
        &self,
        request: protocol::MessagesGetMessagesRequest,
    ) -> Result<protocol::MessagesGetMessagesResponse> {
        if request.id.len() > 200 {
            return Err(SdkError::InternalError(
                "messages.getMessages id batch size cannot exceed 200".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGES, request)
            .await
    }

    pub async fn messages_get_messages_by_ids(
        &self,
        message_ids: Vec<i32>,
    ) -> Result<protocol::MessagesGetMessagesResponse> {
        let ids = message_ids
            .into_iter()
            .filter(|value| *value > 0)
            .map(|msg_id| protocol::InputMessage {
                kind: Some(protocol::input_message::Kind::InputMessageId(
                    protocol::InputMessageIdCtor { id: msg_id },
                )),
            })
            .collect();
        self.messages_get_messages(MessagesGetMessagesRequest { id: ids })
            .await
    }

    pub async fn messages_get_chats(
        &self,
        request: protocol::MessagesGetChatsRequest,
    ) -> Result<protocol::MessagesGetChatsResponse> {
        if request.id.len() > 200 {
            return Err(SdkError::InternalError(
                "messages.getChats id batch size cannot exceed 200".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETCHATS, request)
            .await
    }

    pub async fn messages_get_chats_by_ids(
        &self,
        chat_ids: Vec<i64>,
    ) -> Result<protocol::MessagesGetChatsResponse> {
        let mut seen_chat_ids = HashSet::new();
        let ids = chat_ids
            .into_iter()
            .filter(|chat_id| *chat_id > 0)
            .filter(|chat_id| seen_chat_ids.insert(*chat_id))
            .collect::<Vec<_>>();
        self.messages_get_chats(MessagesGetChatsRequest { id: ids })
            .await
    }

    pub async fn messages_get_full_chat(
        &self,
        request: protocol::MessagesGetFullChatRequest,
    ) -> Result<protocol::MessagesGetFullChatResponse> {
        if request.chat_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getFullChat chat_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETFULLCHAT, request)
            .await
    }

    pub async fn messages_get_full_chat_by_id(
        &self,
        chat_id: i64,
    ) -> Result<protocol::MessagesGetFullChatResponse> {
        self.messages_get_full_chat(MessagesGetFullChatRequest { chat_id })
            .await
    }

    /// Fetches history with legacy peer coordinates or a negotiated Wire2 conversation.
    pub async fn messages_get_history(
        &self,
        request: protocol::MessagesGetHistoryRequest,
    ) -> Result<protocol::MessagesGetHistoryResponse> {
        if request.conversation.is_some()
            || request.before_conv_seq != 0
            || request.after_conv_seq != 0
            || request.around_conv_seq != 0
        {
            if !self.rpc_transport.has_negotiated_capability(
                im_protocol::wire2::control::MESSAGE_ENVELOPE_V2,
            ) {
                return Err(SdkError::Config("canonical history requires Wire2 envelope v2".into()));
            }
            return self
                .send_uk_request_with_response(API_METHOD_MESSAGES_GETHISTORY, request)
                .await;
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getHistory limit must be positive".into(),
            ));
        }
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getHistory peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETHISTORY, request)
            .await
    }

    pub async fn messages_get_history_page(
        &self,
        peer: InputPeer,
        limit: i32,
        offset_id: i32,
    ) -> Result<protocol::MessagesGetHistoryResponse> {
        self.messages_get_history(protocol::MessagesGetHistoryRequest {
            peer: Some(peer),
            offset_id,
            offset_date: 0,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
            hash: 0,
            ..Default::default()
        })
        .await
    }

    /// Marks canonical private history as read at a full-width position.
    pub async fn messages_read_history(
        &self,
        request: protocol::MessagesReadHistoryRequest,
    ) -> Result<protocol::MessagesReadHistoryResponse> {
        if !self.rpc_transport.has_negotiated_capability(
            im_protocol::wire2::control::MESSAGE_ENVELOPE_V2,
        ) {
            return Err(SdkError::Config("canonical read history requires Wire2 envelope v2".into()));
        }
        let conversation = request.conversation.as_ref().filter(|conversation| {
            conversation.kind == protocol::ConversationKind::Dm as i32
                && conversation.id == 0
                && conversation.user_lo > 0
                && conversation.user_lo <= conversation.user_hi
                && [conversation.user_lo, conversation.user_hi].contains(&self.user_id)
        });
        if conversation.is_none()
            || request.max_conv_seq <= 0
            || request.max_hlc != 0
            || request.still_unread.is_some()
            || request.peer.is_some()
            || request.max_id != 0
        {
            return Err(SdkError::invalid_input("canonical read history requires a PLAIN DM and a positive max_conv_seq"));
        }
        let max_conv_seq = request.max_conv_seq;
        let response: protocol::MessagesReadHistoryResponse = self
            .send_uk_request_with_response(ApiMethodId::ApiMessagesReadhistory as i32, request)
            .await?;
        tracing::debug!(max_conv_seq, receipt = response.result.is_some(), "received canonical read history response");
        Ok(response)
    }

    /// Sends a canonical batch after establishing the negotiated Wire2 account baseline.
    pub async fn messages_send(
        &self,
        request: protocol::MessagesSendRequest,
    ) -> Result<protocol::MessagesSendResponse> {
        if !self.rpc_transport.has_negotiated_capability(
            im_protocol::wire2::control::MESSAGE_ENVELOPE_V2,
        ) {
            return Err(SdkError::Config("canonical send requires Wire2 envelope v2".into()));
        }
        let envelope_count = request.envelopes.len();
        if !(1..=30).contains(&envelope_count) {
            return Err(SdkError::invalid_input("messages.send requires one to 30 envelopes"));
        }
        let response: protocol::MessagesSendResponse = self
            .send_uk_request_with_response(ApiMethodId::ApiMessagesSend as i32, request)
            .await?;
        tracing::debug!(envelope_count, result_count = response.results.len(), "received Wire2 send receipts");
        Ok(response)
    }

    pub async fn messages_send_message(
        &self,
        request: protocol::MessagesSendMessageRequest,
    ) -> Result<protocol::MessagesSendMessageResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendMessage peer is required".into(),
            ));
        }
        if request.message.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.sendMessage message cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_MESSAGES_SENDMESSAGE, request)
            .await
    }

    pub async fn messages_send_message_to_peer(
        &self,
        peer: InputPeer,
        message: impl Into<String>,
    ) -> Result<protocol::MessagesSendMessageResponse> {
        let message = message.into();
        self.messages_send_message(protocol::MessagesSendMessageRequest {
            no_webpage: None,
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(peer),
            reply_to: None,
            message,
            random_id: next_random_id(),
            reply_markup: None,
            entities: Vec::new(),
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        })
        .await
    }

    pub async fn messages_set_typing(
        &self,
        request: protocol::MessagesSetTypingRequest,
    ) -> Result<protocol::MessagesSetTypingResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.setTyping peer is required".into(),
            ));
        }
        if request.action.is_none() {
            return Err(SdkError::InternalError(
                "messages.setTyping action is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SETTYPING, request)
            .await
    }

    pub async fn messages_get_messages_views(
        &self,
        request: protocol::MessagesGetMessagesViewsRequest,
    ) -> Result<protocol::MessagesGetMessagesViewsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews peer is required".into(),
            ));
        }
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id cannot be empty".into(),
            ));
        }
        if request.id.len() > 200 {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id batch size cannot exceed 200".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMESSAGESVIEWS, request)
            .await
    }

    pub async fn messages_get_messages_views_for_peer(
        &self,
        peer: InputPeer,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> Result<Vec<i32>> {
        let ids = message_ids
            .into_iter()
            .filter(|value| *value > 0)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id cannot be empty".into(),
            ));
        }
        let request = MessagesGetMessagesViewsRequest {
            peer: Some(peer),
            id: checked_i32_vec(&ids, "message_id")?,
            increment,
        };
        let response = self.messages_get_messages_views(request).await?;
        extract_message_view_counts(response)
    }

    pub async fn messages_get_messages_views_summary_for_peer(
        &self,
        peer: InputPeer,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> Result<Vec<MessageViewSummary>> {
        let ids = message_ids
            .into_iter()
            .filter(|value| *value > 0)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getMessagesViews id cannot be empty".into(),
            ));
        }
        let request = MessagesGetMessagesViewsRequest {
            peer: Some(peer),
            id: checked_i32_vec(&ids, "message_id")?,
            increment,
        };
        let response = self.messages_get_messages_views(request).await?;
        extract_message_views_summary(response, &ids)
    }

    pub async fn messages_get_replies(
        &self,
        request: protocol::MessagesGetRepliesRequest,
    ) -> Result<protocol::MessagesGetRepliesResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getReplies peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getReplies msg_id must be positive".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getReplies limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETREPLIES, request)
            .await
    }

    pub async fn messages_get_replies_count_for_peer(
        &self,
        peer: InputPeer,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Result<i32> {
        let request = MessagesGetRepliesRequest {
            peer: Some(peer),
            msg_id: checked_i32(msg_id, "msg_id")?,
            offset_id,
            offset_date: 0,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
            hash: 0,
        };
        let response = self.messages_get_replies(request).await?;
        extract_messages_count(response)
    }

    pub async fn messages_get_replies_summary_for_peer(
        &self,
        peer: InputPeer,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Result<Vec<ReplySummary>> {
        let request = MessagesGetRepliesRequest {
            peer: Some(peer),
            msg_id: checked_i32(msg_id, "msg_id")?,
            offset_id,
            offset_date: 0,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
            hash: 0,
        };
        let response = self.messages_get_replies(request).await?;
        extract_replies_summary(response)
    }

    pub async fn messages_get_unread_mentions(
        &self,
        request: protocol::MessagesGetUnreadMentionsRequest,
    ) -> Result<protocol::MessagesGetUnreadMentionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getUnreadMentions peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getUnreadMentions limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETUNREADMENTIONS, request)
            .await
    }

    pub async fn messages_get_unread_mentions_count_for_peer(
        &self,
        peer: InputPeer,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<i32> {
        let request = MessagesGetUnreadMentionsRequest {
            peer: Some(peer),
            top_msg_id,
            offset_id,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
        };
        let response = self.messages_get_unread_mentions(request).await?;
        extract_unread_mentions_count(response)
    }

    pub async fn messages_get_unread_mentions_summary_for_peer(
        &self,
        peer: InputPeer,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Result<Vec<UnreadMentionSummary>> {
        let request = MessagesGetUnreadMentionsRequest {
            peer: Some(peer),
            top_msg_id,
            offset_id,
            add_offset: 0,
            limit,
            max_id: 0,
            min_id: 0,
        };
        let response = self.messages_get_unread_mentions(request).await?;
        extract_unread_mentions_summary(response)
    }

    pub async fn messages_get_recent_locations(
        &self,
        request: protocol::MessagesGetRecentLocationsRequest,
    ) -> Result<protocol::MessagesGetRecentLocationsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getRecentLocations peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getRecentLocations limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTLOCATIONS, request)
            .await
    }

    pub async fn messages_get_recent_locations_count_for_peer(
        &self,
        peer: InputPeer,
        limit: i32,
        hash: i64,
    ) -> Result<i32> {
        let request = MessagesGetRecentLocationsRequest {
            peer: Some(peer),
            limit,
            hash,
        };
        let response = self.messages_get_recent_locations(request).await?;
        extract_recent_locations_count(response)
    }

    pub async fn messages_get_recent_locations_summary_for_peer(
        &self,
        peer: InputPeer,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<RecentLocationSummary>> {
        let request = MessagesGetRecentLocationsRequest {
            peer: Some(peer),
            limit,
            hash,
        };
        let response = self.messages_get_recent_locations(request).await?;
        extract_recent_locations_summary(response)
    }

    pub async fn messages_get_peer_settings(
        &self,
        request: protocol::MessagesGetPeerSettingsRequest,
    ) -> Result<protocol::MessagesGetPeerSettingsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getPeerSettings peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERSETTINGS, request)
            .await
    }

    pub async fn messages_get_peer_settings_related_count_for_peer(
        &self,
        peer: InputPeer,
    ) -> Result<i32> {
        let response = self
            .messages_get_peer_settings(MessagesGetPeerSettingsRequest { peer: Some(peer) })
            .await?;
        extract_peer_settings_related_count(response)
    }

    pub async fn messages_get_peer_settings_summary_for_peer(
        &self,
        peer: InputPeer,
    ) -> Result<PeerSettingsSummary> {
        let response = self
            .messages_get_peer_settings(MessagesGetPeerSettingsRequest { peer: Some(peer) })
            .await?;
        extract_peer_settings_summary(response)
    }

    pub async fn messages_get_peer_dialogs(
        &self,
        request: protocol::MessagesGetPeerDialogsRequest,
    ) -> Result<protocol::MessagesGetPeerDialogsResponse> {
        if request.peers.is_empty() && request.session_ref.is_none() {
            return Err(SdkError::InternalError(
                "messages.getPeerDialogs peers must not be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPEERDIALOGS, request)
            .await
    }

    /// Resolves a V2 DM notification after the authenticated connection has opened its sync gate.
    pub async fn resolve_push_dialog(&self, session_ref: &str) -> Result<Option<crate::DialogId>> {
        let scope = self.rpc_transport.envelope_sync_scope().ok_or_else(|| {
            SdkError::Config("push dialog resolution requires an authenticated Wire2 account".into())
        })?;
        let response = self
            .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
                peers: Vec::new(),
                session_ref: Some(session_ref.to_owned()),
            })
            .await?;
        if self.rpc_transport.envelope_sync_scope().as_ref() != Some(&scope) {
            return Err(SdkError::Config(
                "authenticated Wire2 account changed during push dialog resolution".into(),
            ));
        }
        let invalid = || SdkError::Serialization("invalid Wire2 push dialog response".into());
        if response.state.is_none() || response.has_more {
            return Err(invalid());
        }
        match response.items.as_slice() {
            [] => Ok(None),
            [item] if item.policy == protocol::ConversationPolicy::Plain as i32 => {
                let peer_id = item
                    .conversation
                    .as_ref()
                    .and_then(|conversation| crate::updates::private_peer(conversation, self.user_id))
                    .ok_or_else(invalid)?;
                Ok(Some(crate::DialogId::new(
                    scope.app_id,
                    crate::DialogPeerType::User,
                    peer_id,
                )))
            }
            _ => Err(invalid()),
        }
    }

    pub async fn messages_get_peer_dialogs_count_for_peer(&self, peer: InputPeer) -> Result<i32> {
        let response = self
            .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
                session_ref: None,
                peers: vec![InputDialogPeer {
                    kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                        InputDialogPeerCtor { peer: Some(peer) },
                    )),
                }],
            })
            .await?;
        extract_peer_dialogs_count(response)
    }

    pub async fn messages_get_peer_dialogs_summary_for_peer(
        &self,
        peer: InputPeer,
    ) -> Result<Vec<PeerDialogSummary>> {
        let response = self
            .messages_get_peer_dialogs(MessagesGetPeerDialogsRequest {
                session_ref: None,
                peers: vec![InputDialogPeer {
                    kind: Some(protocol::input_dialog_peer::Kind::InputDialogPeer(
                        InputDialogPeerCtor { peer: Some(peer) },
                    )),
                }],
            })
            .await?;
        extract_peer_dialogs_summary(response)
    }

    pub async fn messages_get_dialog_filters(
        &self,
        request: protocol::MessagesGetDialogFiltersRequest,
    ) -> Result<protocol::MessagesGetDialogFiltersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDIALOGFILTERS, request)
            .await
    }

    pub async fn messages_get_dialog_filters_count(&self) -> Result<i32> {
        let response = self
            .messages_get_dialog_filters(protocol::MessagesGetDialogFiltersRequest {})
            .await?;
        extract_dialog_filters_count(response)
    }

    pub async fn messages_get_dialog_filters_summary(&self) -> Result<Vec<DialogFilterSummary>> {
        let response = self
            .messages_get_dialog_filters(protocol::MessagesGetDialogFiltersRequest {})
            .await?;
        extract_dialog_filters_summary(response)
    }

    pub async fn messages_get_suggested_dialog_filters(
        &self,
        request: protocol::MessagesGetSuggestedDialogFiltersRequest,
    ) -> Result<protocol::MessagesGetSuggestedDialogFiltersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSUGGESTEDDIALOGFILTERS, request)
            .await
    }

    pub async fn messages_get_suggested_dialog_filters_count(&self) -> Result<i32> {
        let response = self
            .messages_get_suggested_dialog_filters(
                protocol::MessagesGetSuggestedDialogFiltersRequest {},
            )
            .await?;
        extract_suggested_dialog_filters_count(response)
    }

    pub async fn messages_get_suggested_dialog_filters_summary(
        &self,
    ) -> Result<Vec<SuggestedDialogFilterSummary>> {
        let response = self
            .messages_get_suggested_dialog_filters(
                protocol::MessagesGetSuggestedDialogFiltersRequest {},
            )
            .await?;
        Ok(extract_suggested_dialog_filters_summary(response))
    }

    pub async fn messages_update_dialog_filter(
        &self,
        request: protocol::MessagesUpdateDialogFilterRequest,
    ) -> Result<protocol::MessagesUpdateDialogFilterResponse> {
        if request.id <= 0 {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPDATEDIALOGFILTER, request)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn messages_upsert_dialog_filter_basic(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        contacts: bool,
        non_contacts: bool,
        groups: bool,
        broadcasts: bool,
        bots: bool,
        exclude_muted: bool,
        exclude_read: bool,
        exclude_archived: bool,
    ) -> Result<bool> {
        if id <= 0 {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter id must be positive".into(),
            ));
        }
        let normalized_title = title.trim().to_string();
        if normalized_title.is_empty() {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter title must not be empty".into(),
            ));
        }

        let request = protocol::MessagesUpdateDialogFilterRequest {
            id,
            filter: Some(protocol::DialogFilter {
                kind: Some(protocol::dialog_filter::Kind::DialogFilter(
                    protocol::DialogFilterCtor {
                        contacts: contacts.then_some(true),
                        non_contacts: non_contacts.then_some(true),
                        groups: groups.then_some(true),
                        broadcasts: broadcasts.then_some(true),
                        bots: bots.then_some(true),
                        exclude_muted: exclude_muted.then_some(true),
                        exclude_read: exclude_read.then_some(true),
                        exclude_archived: exclude_archived.then_some(true),
                        title_noanimate: title_noanimate.then_some(true),
                        id,
                        title: Some(text_with_entities_plain(&normalized_title)),
                        emoticon: normalize_optional_string(emoticon),
                        color,
                        pinned_peers: vec![],
                        include_peers: vec![],
                        exclude_peers: vec![],
                    },
                )),
            }),
        };
        let response = self.messages_update_dialog_filter(request).await?;
        Ok(response.result)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn messages_upsert_dialog_filter_with_peers(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        contacts: bool,
        non_contacts: bool,
        groups: bool,
        broadcasts: bool,
        bots: bool,
        exclude_muted: bool,
        exclude_read: bool,
        exclude_archived: bool,
        pinned_peers: Vec<PeerId>,
        include_peers: Vec<PeerId>,
        exclude_peers: Vec<PeerId>,
    ) -> Result<bool> {
        if id <= 0 {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter id must be positive".into(),
            ));
        }
        let normalized_title = title.trim().to_string();
        if normalized_title.is_empty() {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter title must not be empty".into(),
            ));
        }
        let request = protocol::MessagesUpdateDialogFilterRequest {
            id,
            filter: Some(protocol::DialogFilter {
                kind: Some(protocol::dialog_filter::Kind::DialogFilter(
                    protocol::DialogFilterCtor {
                        contacts: contacts.then_some(true),
                        non_contacts: non_contacts.then_some(true),
                        groups: groups.then_some(true),
                        broadcasts: broadcasts.then_some(true),
                        bots: bots.then_some(true),
                        exclude_muted: exclude_muted.then_some(true),
                        exclude_read: exclude_read.then_some(true),
                        exclude_archived: exclude_archived.then_some(true),
                        title_noanimate: title_noanimate.then_some(true),
                        id,
                        title: Some(text_with_entities_plain(&normalized_title)),
                        emoticon: normalize_optional_string(emoticon),
                        color,
                        pinned_peers: pinned_peers
                            .iter()
                            .map(input_peer_from_dialog_filter_peer)
                            .collect::<Result<Vec<_>>>()?,
                        include_peers: include_peers
                            .iter()
                            .map(input_peer_from_dialog_filter_peer)
                            .collect::<Result<Vec<_>>>()?,
                        exclude_peers: exclude_peers
                            .iter()
                            .map(input_peer_from_dialog_filter_peer)
                            .collect::<Result<Vec<_>>>()?,
                    },
                )),
            }),
        };
        let response = self.messages_update_dialog_filter(request).await?;
        Ok(response.result)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn messages_upsert_dialog_filter_chatlist(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        has_my_invites: bool,
        pinned_peers: Vec<PeerId>,
        include_peers: Vec<PeerId>,
    ) -> Result<bool> {
        if id <= 0 {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter id must be positive".into(),
            ));
        }
        let normalized_title = title.trim().to_string();
        if normalized_title.is_empty() {
            return Err(SdkError::InternalError(
                "messages.updateDialogFilter title must not be empty".into(),
            ));
        }
        let request = protocol::MessagesUpdateDialogFilterRequest {
            id,
            filter: Some(protocol::DialogFilter {
                kind: Some(protocol::dialog_filter::Kind::DialogFilterChatlist(
                    protocol::DialogFilterChatlistCtor {
                        has_my_invites: has_my_invites.then_some(true),
                        title_noanimate: title_noanimate.then_some(true),
                        id,
                        title: Some(text_with_entities_plain(&normalized_title)),
                        emoticon: normalize_optional_string(emoticon),
                        color,
                        pinned_peers: pinned_peers
                            .iter()
                            .map(input_peer_from_dialog_filter_peer)
                            .collect::<Result<Vec<_>>>()?,
                        include_peers: include_peers
                            .iter()
                            .map(input_peer_from_dialog_filter_peer)
                            .collect::<Result<Vec<_>>>()?,
                    },
                )),
            }),
        };
        let response = self.messages_update_dialog_filter(request).await?;
        Ok(response.result)
    }

    pub async fn messages_delete_dialog_filter(&self, id: i32) -> Result<bool> {
        let response = self
            .messages_update_dialog_filter(protocol::MessagesUpdateDialogFilterRequest {
                id,
                filter: None,
            })
            .await?;
        Ok(response.result)
    }

    pub async fn messages_update_dialog_filters_order(
        &self,
        request: protocol::MessagesUpdateDialogFiltersOrderRequest,
    ) -> Result<protocol::MessagesUpdateDialogFiltersOrderResponse> {
        if request.order.is_empty() {
            return Err(SdkError::InternalError(
                "messages.updateDialogFiltersOrder order must not be empty".into(),
            ));
        }
        if request.order.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "messages.updateDialogFiltersOrder order ids must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPDATEDIALOGFILTERSORDER, request)
            .await
    }

    pub async fn messages_update_dialog_filters_order_apply(
        &self,
        order: Vec<i32>,
    ) -> Result<bool> {
        let response = self
            .messages_update_dialog_filters_order(
                protocol::MessagesUpdateDialogFiltersOrderRequest { order },
            )
            .await?;
        Ok(response.result)
    }

    pub async fn messages_toggle_dialog_filter_tags(
        &self,
        request: protocol::MessagesToggleDialogFilterTagsRequest,
    ) -> Result<protocol::MessagesToggleDialogFilterTagsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLEDIALOGFILTERTAGS, request)
            .await
    }

    pub async fn messages_toggle_dialog_filter_tags_enabled(&self, enabled: bool) -> Result<bool> {
        let response = self
            .messages_toggle_dialog_filter_tags(protocol::MessagesToggleDialogFilterTagsRequest {
                enabled,
            })
            .await?;
        Ok(response.result)
    }

    pub async fn messages_mark_dialog_unread(
        &self,
        request: MessagesMarkDialogUnreadRequest,
    ) -> Result<MessagesMarkDialogUnreadResponse> {
        let has_peer_kind = request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref())
            .is_some();
        if !has_peer_kind {
            return Err(SdkError::InternalError(
                "messages.markDialogUnread peer is required".into(),
            ));
        }
        if let Some(parent_peer) = request.parent_peer.as_ref() {
            if parent_peer.kind.is_none() {
                return Err(SdkError::InternalError(
                    "messages.markDialogUnread parent_peer kind is required".into(),
                ));
            }
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_MARKDIALOGUNREAD, request)
            .await
    }

    pub async fn messages_mark_dialog_unread_for_peer(
        &self,
        peer: InputPeer,
        unread: bool,
    ) -> Result<bool> {
        let response = self
            .messages_mark_dialog_unread(MessagesMarkDialogUnreadRequest {
                unread: Some(unread),
                parent_peer: None,
                peer: Some(input_dialog_peer(peer)),
            })
            .await?;
        Ok(response.result)
    }

    pub async fn messages_get_dialog_unread_marks(
        &self,
        request: protocol::MessagesGetDialogUnreadMarksRequest,
    ) -> Result<protocol::MessagesGetDialogUnreadMarksResponse> {
        if let Some(parent_peer) = request.parent_peer.as_ref() {
            if parent_peer.kind.is_none() {
                return Err(SdkError::InternalError(
                    "messages.getDialogUnreadMarks parent_peer kind is required".into(),
                ));
            }
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDIALOGUNREADMARKS, request)
            .await
    }

    pub async fn messages_get_dialog_unread_marks_count(
        &self,
        parent_peer: Option<InputPeer>,
    ) -> Result<i32> {
        let response = self
            .messages_get_dialog_unread_marks(protocol::MessagesGetDialogUnreadMarksRequest {
                parent_peer,
            })
            .await?;
        extract_dialog_unread_marks_count(response)
    }

    pub async fn messages_get_dialog_unread_marks_summary(
        &self,
        parent_peer: Option<InputPeer>,
    ) -> Result<Vec<DialogUnreadMarkSummary>> {
        let response = self
            .messages_get_dialog_unread_marks(protocol::MessagesGetDialogUnreadMarksRequest {
                parent_peer,
            })
            .await?;
        Ok(extract_dialog_unread_marks_summary(response))
    }

    pub async fn messages_get_saved_dialogs(
        &self,
        request: protocol::MessagesGetSavedDialogsRequest,
    ) -> Result<protocol::MessagesGetSavedDialogsResponse> {
        if request.offset_peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getSavedDialogs offset_peer is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getSavedDialogs limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSAVEDDIALOGS, request)
            .await
    }

    pub async fn messages_get_saved_dialogs_count_for_peer(
        &self,
        offset_peer: InputPeer,
        limit: i32,
        hash: i64,
    ) -> Result<i32> {
        let response = self
            .messages_get_saved_dialogs(MessagesGetSavedDialogsRequest {
                exclude_pinned: None,
                parent_peer: None,
                offset_date: 0,
                offset_id: 0,
                offset_peer: Some(offset_peer),
                limit,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    pub async fn messages_get_saved_dialogs_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<SavedDialogSummary>> {
        let response = self
            .messages_get_saved_dialogs(MessagesGetSavedDialogsRequest {
                exclude_pinned: None,
                parent_peer: None,
                offset_date: 0,
                offset_id: 0,
                offset_peer: Some(input_peer_self()),
                limit,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    pub async fn messages_get_saved_dialogs_count(&self, limit: i32, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_saved_dialogs(MessagesGetSavedDialogsRequest {
                exclude_pinned: None,
                parent_peer: None,
                offset_date: 0,
                offset_id: 0,
                offset_peer: Some(input_peer_self()),
                limit,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    pub async fn messages_get_saved_dialogs_summary_for_peer(
        &self,
        offset_peer: InputPeer,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<SavedDialogSummary>> {
        let response = self
            .messages_get_saved_dialogs(MessagesGetSavedDialogsRequest {
                exclude_pinned: None,
                parent_peer: None,
                offset_date: 0,
                offset_id: 0,
                offset_peer: Some(offset_peer),
                limit,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogs result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    pub async fn messages_get_saved_dialogs_by_id(
        &self,
        request: protocol::MessagesGetSavedDialogsByIdRequest,
    ) -> Result<protocol::MessagesGetSavedDialogsByIdResponse> {
        if request.ids.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getSavedDialogsByID ids must not be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSAVEDDIALOGSBYID, request)
            .await
    }

    pub async fn messages_get_saved_dialogs_by_id_count_for_peer(
        &self,
        peer: InputPeer,
    ) -> Result<i32> {
        let response = self
            .messages_get_saved_dialogs_by_id(MessagesGetSavedDialogsByIdRequest {
                parent_peer: None,
                ids: vec![peer],
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    pub async fn messages_get_saved_dialogs_by_id_summary_for_peer(
        &self,
        peer: InputPeer,
    ) -> Result<Vec<SavedDialogSummary>> {
        let response = self
            .messages_get_saved_dialogs_by_id(MessagesGetSavedDialogsByIdRequest {
                parent_peer: None,
                ids: vec![peer],
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getSavedDialogsByID result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    pub async fn messages_get_pinned_saved_dialogs(
        &self,
        request: protocol::MessagesGetPinnedSavedDialogsRequest,
    ) -> Result<protocol::MessagesGetPinnedSavedDialogsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETPINNEDSAVEDDIALOGS, request)
            .await
    }

    pub async fn messages_get_pinned_saved_dialogs_count(&self) -> Result<i32> {
        let response = self
            .messages_get_pinned_saved_dialogs(MessagesGetPinnedSavedDialogsRequest {})
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getPinnedSavedDialogs result".into())
        })?;
        extract_saved_dialogs_count(result)
    }

    pub async fn messages_get_pinned_saved_dialogs_summary(
        &self,
    ) -> Result<Vec<SavedDialogSummary>> {
        let response = self
            .messages_get_pinned_saved_dialogs(MessagesGetPinnedSavedDialogsRequest {})
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getPinnedSavedDialogs result".into())
        })?;
        Ok(extract_saved_dialogs_summary(result))
    }

    pub async fn messages_toggle_saved_dialog_pin(
        &self,
        request: protocol::MessagesToggleSavedDialogPinRequest,
    ) -> Result<protocol::MessagesToggleSavedDialogPinResponse> {
        let has_peer_kind = request
            .peer
            .as_ref()
            .and_then(|peer| peer.kind.as_ref())
            .is_some();
        if !has_peer_kind {
            return Err(SdkError::InternalError(
                "messages.toggleSavedDialogPin peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_TOGGLESAVEDDIALOGPIN, request)
            .await
    }

    pub async fn messages_toggle_saved_dialog_pin_for_peer(
        &self,
        peer: InputPeer,
        pinned: bool,
    ) -> Result<bool> {
        let response = self
            .messages_toggle_saved_dialog_pin(MessagesToggleSavedDialogPinRequest {
                pinned: Some(pinned),
                peer: Some(input_dialog_peer(peer)),
            })
            .await?;
        Ok(response.result)
    }

    pub async fn messages_toggle_saved_dialog_pin_for_peer_id(
        &self,
        peer: PeerId,
        pinned: bool,
    ) -> Result<bool> {
        let input_peer = input_peer_from_peer_id(&peer)?;
        self.messages_toggle_saved_dialog_pin_for_peer(input_peer, pinned)
            .await
    }

    pub async fn messages_reorder_pinned_saved_dialogs(
        &self,
        request: protocol::MessagesReorderPinnedSavedDialogsRequest,
    ) -> Result<protocol::MessagesReorderPinnedSavedDialogsResponse> {
        if request
            .order
            .iter()
            .any(|peer| peer.kind.as_ref().is_none())
        {
            return Err(SdkError::InternalError(
                "messages.reorderPinnedSavedDialogs order items must have peer kind".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_REORDERPINNEDSAVEDDIALOGS, request)
            .await
    }

    pub async fn messages_reorder_pinned_saved_dialogs_for_peers(
        &self,
        order: Vec<InputPeer>,
        force: bool,
    ) -> Result<bool> {
        let response = self
            .messages_reorder_pinned_saved_dialogs(MessagesReorderPinnedSavedDialogsRequest {
                force: Some(force),
                order: order.into_iter().map(input_dialog_peer).collect(),
            })
            .await?;
        Ok(response.result)
    }

    pub async fn messages_reorder_pinned_saved_dialogs_for_peer_ids(
        &self,
        order: Vec<PeerId>,
        force: bool,
    ) -> Result<bool> {
        let mut input_peers = Vec::with_capacity(order.len());
        for peer in order {
            input_peers.push(input_peer_from_peer_id(&peer)?);
        }
        self.messages_reorder_pinned_saved_dialogs_for_peers(input_peers, force)
            .await
    }

    pub async fn messages_get_discussion_message(
        &self,
        request: protocol::MessagesGetDiscussionMessageRequest,
    ) -> Result<protocol::MessagesGetDiscussionMessageResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.getDiscussionMessage peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getDiscussionMessage msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDISCUSSIONMESSAGE, request)
            .await
    }

    pub async fn messages_get_discussion_unread_count_for_peer(
        &self,
        peer: InputPeer,
        msg_id: i64,
    ) -> Result<i32> {
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(peer),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response = self.messages_get_discussion_message(request).await?;
        extract_discussion_unread_count(response)
    }

    pub async fn messages_get_discussion_summary_for_peer(
        &self,
        peer: InputPeer,
        msg_id: i64,
    ) -> Result<DiscussionSummary> {
        let request = MessagesGetDiscussionMessageRequest {
            peer: Some(peer),
            msg_id: checked_i32(msg_id, "msg_id")?,
        };
        let response = self.messages_get_discussion_message(request).await?;
        extract_discussion_summary(response)
    }

    pub async fn messages_read_discussion(
        &self,
        request: protocol::MessagesReadDiscussionRequest,
    ) -> Result<protocol::MessagesReadDiscussionResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readDiscussion peer is required".into(),
            ));
        }
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.readDiscussion msg_id must be positive".into(),
            ));
        }
        if request.read_max_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.readDiscussion read_max_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READDISCUSSION, request)
            .await
    }

    pub async fn messages_read_discussion_for_peer(
        &self,
        peer: InputPeer,
        msg_id: i64,
        read_max_id: i64,
    ) -> Result<bool> {
        let request = MessagesReadDiscussionRequest {
            peer: Some(peer),
            msg_id: checked_i32(msg_id, "msg_id")?,
            read_max_id: checked_i32(read_max_id, "read_max_id")?,
        };
        let response = self.messages_read_discussion(request).await?;
        Ok(response.result)
    }

    pub async fn messages_read_mentions(
        &self,
        request: protocol::MessagesReadMentionsRequest,
    ) -> Result<protocol::MessagesReadMentionsResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.readMentions peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READMENTIONS, request)
            .await
    }

    pub async fn messages_read_mentions_for_peer(
        &self,
        peer: InputPeer,
        top_msg_id: Option<i32>,
    ) -> Result<i32> {
        let request = MessagesReadMentionsRequest {
            peer: Some(peer),
            top_msg_id,
        };
        let response = self.messages_read_mentions(request).await?;
        extract_read_mentions_pts(response)
    }

    pub async fn messages_send_multi_media(
        &self,
        request: protocol::MessagesSendMultiMediaRequest,
    ) -> Result<protocol::MessagesSendMultiMediaResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.sendMultiMedia peer is required".into(),
            ));
        }
        validate_input_single_media_items(&request.multi_media)?;
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SENDMULTIMEDIA, request)
            .await
    }

    pub async fn messages_send_multi_media_for_peer(
        &self,
        peer: InputPeer,
        multi_media: Vec<InputSingleMedia>,
    ) -> Result<protocol::MessagesSendMultiMediaResponse> {
        let request = MessagesSendMultiMediaRequest {
            silent: None,
            background: None,
            clear_draft: None,
            noforwards: None,
            update_stickersets_order: None,
            invert_media: None,
            allow_paid_floodskip: None,
            peer: Some(peer),
            reply_to: None,
            multi_media,
            schedule_date: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
        };
        self.messages_send_multi_media(request).await
    }

    pub async fn messages_search_sticker_sets(
        &self,
        request: protocol::MessagesSearchStickerSetsRequest,
    ) -> Result<protocol::MessagesSearchStickerSetsResponse> {
        if request.q.chars().count() > 256 {
            return Err(SdkError::InternalError(
                "messages.searchStickerSets q is too long".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHSTICKERSETS, request)
            .await
    }

    pub async fn messages_search_sticker_sets_count(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> Result<i32> {
        let request = MessagesSearchStickerSetsRequest {
            exclude_featured: exclude_featured.then_some(true),
            q: query,
            hash,
        };
        let response = self.messages_search_sticker_sets(request).await?;
        extract_sticker_set_search_count(response)
    }

    pub async fn messages_search_sticker_sets_summary(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> Result<Vec<StickerSetSearchSummary>> {
        let request = MessagesSearchStickerSetsRequest {
            exclude_featured: exclude_featured.then_some(true),
            q: query,
            hash,
        };
        let response = self.messages_search_sticker_sets(request).await?;
        extract_sticker_set_search_summary(response)
    }

    pub async fn messages_get_featured_stickers(
        &self,
        request: protocol::MessagesGetFeaturedStickersRequest,
    ) -> Result<protocol::MessagesGetFeaturedStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETFEATUREDSTICKERS, request)
            .await
    }

    pub async fn messages_get_featured_stickers_count(&self, hash: i64) -> Result<i32> {
        let request = MessagesGetFeaturedStickersRequest { hash };
        let response = self.messages_get_featured_stickers(request).await?;
        extract_featured_stickers_count(response)
    }

    pub async fn messages_get_featured_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<FeaturedStickerSummary>> {
        let request = MessagesGetFeaturedStickersRequest { hash };
        let response = self.messages_get_featured_stickers(request).await?;
        extract_featured_stickers_summary(response)
    }

    pub async fn messages_get_old_featured_stickers(
        &self,
        request: protocol::MessagesGetOldFeaturedStickersRequest,
    ) -> Result<protocol::MessagesGetOldFeaturedStickersResponse> {
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "messages.getOldFeaturedStickers offset must be non-negative".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getOldFeaturedStickers limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETOLDFEATUREDSTICKERS, request)
            .await
    }

    pub async fn messages_get_old_featured_stickers_count(
        &self,
        offset: i32,
        limit: i32,
        hash: i64,
    ) -> Result<i32> {
        let request = MessagesGetOldFeaturedStickersRequest {
            offset,
            limit,
            hash,
        };
        let response = self.messages_get_old_featured_stickers(request).await?;
        extract_featured_stickers_count(MessagesGetFeaturedStickersResponse {
            result: response.result,
        })
    }

    pub async fn messages_get_old_featured_stickers_summary(
        &self,
        offset: i32,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<FeaturedStickerSummary>> {
        let request = MessagesGetOldFeaturedStickersRequest {
            offset,
            limit,
            hash,
        };
        let response = self.messages_get_old_featured_stickers(request).await?;
        extract_featured_stickers_summary(MessagesGetFeaturedStickersResponse {
            result: response.result,
        })
    }

    pub async fn messages_get_archived_stickers(
        &self,
        request: protocol::MessagesGetArchivedStickersRequest,
    ) -> Result<protocol::MessagesGetArchivedStickersResponse> {
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getArchivedStickers limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETARCHIVEDSTICKERS, request)
            .await
    }

    pub async fn messages_get_archived_stickers_count(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> Result<i32> {
        let request = MessagesGetArchivedStickersRequest {
            masks: masks.then_some(true),
            emojis: emojis.then_some(true),
            offset_id,
            limit,
        };
        let response = self.messages_get_archived_stickers(request).await?;
        extract_archived_stickers_count(response)
    }

    pub async fn messages_get_archived_stickers_summary(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> Result<Vec<ArchivedStickerSummary>> {
        let request = MessagesGetArchivedStickersRequest {
            masks: masks.then_some(true),
            emojis: emojis.then_some(true),
            offset_id,
            limit,
        };
        let response = self.messages_get_archived_stickers(request).await?;
        extract_archived_stickers_summary(response)
    }

    pub async fn messages_get_all_stickers(
        &self,
        request: protocol::MessagesGetAllStickersRequest,
    ) -> Result<protocol::MessagesGetAllStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETALLSTICKERS, request)
            .await
    }

    pub async fn messages_get_all_stickers_count(&self, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_all_stickers(MessagesGetAllStickersRequest { hash })
            .await?;
        extract_all_stickers_count(response)
    }

    pub async fn messages_get_all_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<AllStickerSummary>> {
        let response = self
            .messages_get_all_stickers(MessagesGetAllStickersRequest { hash })
            .await?;
        extract_all_stickers_summary(response)
    }

    pub async fn messages_get_sticker_set(
        &self,
        request: protocol::MessagesGetStickerSetRequest,
    ) -> Result<protocol::MessagesGetStickerSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "messages.getStickerSet stickerset is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSTICKERSET, request)
            .await
    }

    pub async fn messages_get_sticker_set_documents_count(
        &self,
        stickerset: InputStickerSet,
        hash: i32,
    ) -> Result<i32> {
        let response = self
            .messages_get_sticker_set(MessagesGetStickerSetRequest {
                stickerset: Some(stickerset),
                hash,
            })
            .await?;
        extract_sticker_set_documents_count(response)
    }

    pub async fn messages_get_sticker_set_documents_summary(
        &self,
        stickerset: InputStickerSet,
        hash: i32,
    ) -> Result<Vec<StickerSetDocumentSummary>> {
        let response = self
            .messages_get_sticker_set(MessagesGetStickerSetRequest {
                stickerset: Some(stickerset),
                hash,
            })
            .await?;
        extract_sticker_set_documents_summary(response)
    }

    pub async fn messages_get_sticker_set_documents_count_by_short_name(
        &self,
        short_name: String,
        hash: i32,
    ) -> Result<i32> {
        let normalized = short_name.trim().to_string();
        if normalized.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getStickerSet short_name must not be empty".into(),
            ));
        }
        self.messages_get_sticker_set_documents_count(
            InputStickerSet {
                kind: Some(input_sticker_set::Kind::InputStickerSetShortName(
                    InputStickerSetShortNameCtor {
                        short_name: normalized,
                    },
                )),
            },
            hash,
        )
        .await
    }

    pub async fn messages_get_sticker_set_documents_summary_by_short_name(
        &self,
        short_name: String,
        hash: i32,
    ) -> Result<Vec<StickerSetDocumentSummary>> {
        let normalized = short_name.trim().to_string();
        if normalized.is_empty() {
            return Err(SdkError::InternalError(
                "messages.getStickerSet short_name must not be empty".into(),
            ));
        }
        self.messages_get_sticker_set_documents_summary(
            InputStickerSet {
                kind: Some(input_sticker_set::Kind::InputStickerSetShortName(
                    InputStickerSetShortNameCtor {
                        short_name: normalized,
                    },
                )),
            },
            hash,
        )
        .await
    }

    pub async fn messages_read_featured_stickers(
        &self,
        request: protocol::MessagesReadFeaturedStickersRequest,
    ) -> Result<protocol::MessagesReadFeaturedStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_READFEATUREDSTICKERS, request)
            .await
    }

    pub async fn messages_read_featured_stickers_by_ids(
        &self,
        sticker_set_ids: Vec<i64>,
    ) -> Result<bool> {
        let request = MessagesReadFeaturedStickersRequest {
            id: sticker_set_ids,
        };
        let response = self.messages_read_featured_stickers(request).await?;
        Ok(response.result)
    }

    pub async fn messages_get_mask_stickers(
        &self,
        request: protocol::MessagesGetMaskStickersRequest,
    ) -> Result<protocol::MessagesGetMaskStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETMASKSTICKERS, request)
            .await
    }

    pub async fn messages_get_mask_stickers_count(&self, hash: i64) -> Result<i32> {
        let request = MessagesGetMaskStickersRequest { hash };
        let response = self.messages_get_mask_stickers(request).await?;
        extract_mask_stickers_count(response)
    }

    pub async fn messages_get_mask_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<AllStickerSummary>> {
        let request = MessagesGetMaskStickersRequest { hash };
        let response = self.messages_get_mask_stickers(request).await?;
        extract_mask_stickers_summary(response)
    }

    pub async fn messages_get_emoji_stickers(
        &self,
        request: protocol::MessagesGetEmojiStickersRequest,
    ) -> Result<protocol::MessagesGetEmojiStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJISTICKERS, request)
            .await
    }

    pub async fn messages_get_emoji_stickers_count(&self, hash: i64) -> Result<i32> {
        let request = MessagesGetEmojiStickersRequest { hash };
        let response = self.messages_get_emoji_stickers(request).await?;
        extract_emoji_stickers_count(response)
    }

    pub async fn messages_get_emoji_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<AllStickerSummary>> {
        let request = MessagesGetEmojiStickersRequest { hash };
        let response = self.messages_get_emoji_stickers(request).await?;
        extract_emoji_stickers_summary(response)
    }

    pub async fn messages_get_featured_emoji_stickers(
        &self,
        request: protocol::MessagesGetFeaturedEmojiStickersRequest,
    ) -> Result<protocol::MessagesGetFeaturedEmojiStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETFEATUREDEMOJISTICKERS, request)
            .await
    }

    pub async fn messages_get_featured_emoji_stickers_count(&self, hash: i64) -> Result<i32> {
        let request = MessagesGetFeaturedEmojiStickersRequest { hash };
        let response = self.messages_get_featured_emoji_stickers(request).await?;
        extract_featured_stickers_count(MessagesGetFeaturedStickersResponse {
            result: response.result,
        })
    }

    pub async fn messages_get_featured_emoji_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<FeaturedStickerSummary>> {
        let request = MessagesGetFeaturedEmojiStickersRequest { hash };
        let response = self.messages_get_featured_emoji_stickers(request).await?;
        extract_featured_stickers_summary(MessagesGetFeaturedStickersResponse {
            result: response.result,
        })
    }

    pub async fn messages_get_top_reactions(
        &self,
        request: protocol::MessagesGetTopReactionsRequest,
    ) -> Result<protocol::MessagesGetTopReactionsResponse> {
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getTopReactions limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETTOPREACTIONS, request)
            .await
    }

    pub async fn messages_get_top_reactions_count(&self, limit: i32, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_top_reactions(MessagesGetTopReactionsRequest { limit, hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getTopReactions result".into())
        })?;
        extract_reactions_count(result, "messages.getTopReactions")
    }

    pub async fn messages_get_top_reactions_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<ReactionSummary>> {
        let response = self
            .messages_get_top_reactions(MessagesGetTopReactionsRequest { limit, hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getTopReactions result".into())
        })?;
        extract_reactions_summary(result, "messages.getTopReactions")
    }

    pub async fn messages_get_recent_reactions(
        &self,
        request: protocol::MessagesGetRecentReactionsRequest,
    ) -> Result<protocol::MessagesGetRecentReactionsResponse> {
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "messages.getRecentReactions limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTREACTIONS, request)
            .await
    }

    pub async fn messages_get_recent_reactions_count(&self, limit: i32, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_recent_reactions(MessagesGetRecentReactionsRequest { limit, hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentReactions result".into())
        })?;
        extract_reactions_count(result, "messages.getRecentReactions")
    }

    pub async fn messages_get_recent_reactions_summary(
        &self,
        limit: i32,
        hash: i64,
    ) -> Result<Vec<ReactionSummary>> {
        let response = self
            .messages_get_recent_reactions(MessagesGetRecentReactionsRequest { limit, hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getRecentReactions result".into())
        })?;
        extract_reactions_summary(result, "messages.getRecentReactions")
    }

    pub async fn messages_get_default_tag_reactions(
        &self,
        request: protocol::MessagesGetDefaultTagReactionsRequest,
    ) -> Result<protocol::MessagesGetDefaultTagReactionsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETDEFAULTTAGREACTIONS, request)
            .await
    }

    pub async fn messages_get_default_tag_reactions_count(&self, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_default_tag_reactions(MessagesGetDefaultTagReactionsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getDefaultTagReactions result".into())
        })?;
        extract_reactions_count(result, "messages.getDefaultTagReactions")
    }

    pub async fn messages_get_default_tag_reactions_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<ReactionSummary>> {
        let response = self
            .messages_get_default_tag_reactions(MessagesGetDefaultTagReactionsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getDefaultTagReactions result".into())
        })?;
        extract_reactions_summary(result, "messages.getDefaultTagReactions")
    }

    pub async fn messages_get_custom_emoji_documents(
        &self,
        request: protocol::MessagesGetCustomEmojiDocumentsRequest,
    ) -> Result<protocol::MessagesGetCustomEmojiDocumentsResponse> {
        if request.document_id.iter().any(|value| *value <= 0) {
            return Err(SdkError::InternalError(
                "messages.getCustomEmojiDocuments document_id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETCUSTOMEMOJIDOCUMENTS, request)
            .await
    }

    pub async fn messages_get_custom_emoji_documents_count(
        &self,
        document_ids: Vec<i64>,
    ) -> Result<i32> {
        let response = self
            .messages_get_custom_emoji_documents(MessagesGetCustomEmojiDocumentsRequest {
                document_id: document_ids,
            })
            .await?;
        extract_custom_emoji_documents_count(response)
    }

    pub async fn messages_get_custom_emoji_documents_summary(
        &self,
        document_ids: Vec<i64>,
    ) -> Result<Vec<CustomEmojiDocumentSummary>> {
        let response = self
            .messages_get_custom_emoji_documents(MessagesGetCustomEmojiDocumentsRequest {
                document_id: document_ids,
            })
            .await?;
        extract_custom_emoji_documents_summary(response)
    }

    pub async fn messages_get_emoji_groups(
        &self,
        request: protocol::MessagesGetEmojiGroupsRequest,
    ) -> Result<protocol::MessagesGetEmojiGroupsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIGROUPS, request)
            .await
    }

    pub async fn messages_get_emoji_groups_count(&self, hash: i32) -> Result<i32> {
        let response = self
            .messages_get_emoji_groups(MessagesGetEmojiGroupsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiGroups result".into())
        })?;
        extract_emoji_groups_count(result, "messages.getEmojiGroups")
    }

    pub async fn messages_get_emoji_groups_summary(
        &self,
        hash: i32,
    ) -> Result<Vec<EmojiGroupSummary>> {
        let response = self
            .messages_get_emoji_groups(MessagesGetEmojiGroupsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiGroups result".into())
        })?;
        extract_emoji_groups_summary(result, "messages.getEmojiGroups")
    }

    pub async fn messages_get_emoji_status_groups(
        &self,
        request: protocol::MessagesGetEmojiStatusGroupsRequest,
    ) -> Result<protocol::MessagesGetEmojiStatusGroupsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJISTATUSGROUPS, request)
            .await
    }

    pub async fn messages_get_emoji_status_groups_count(&self, hash: i32) -> Result<i32> {
        let response = self
            .messages_get_emoji_status_groups(MessagesGetEmojiStatusGroupsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiStatusGroups result".into())
        })?;
        extract_emoji_groups_count(result, "messages.getEmojiStatusGroups")
    }

    pub async fn messages_get_emoji_status_groups_summary(
        &self,
        hash: i32,
    ) -> Result<Vec<EmojiGroupSummary>> {
        let response = self
            .messages_get_emoji_status_groups(MessagesGetEmojiStatusGroupsRequest { hash })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiStatusGroups result".into())
        })?;
        extract_emoji_groups_summary(result, "messages.getEmojiStatusGroups")
    }

    pub async fn messages_get_emoji_profile_photo_groups(
        &self,
        request: protocol::MessagesGetEmojiProfilePhotoGroupsRequest,
    ) -> Result<protocol::MessagesGetEmojiProfilePhotoGroupsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETEMOJIPROFILEPHOTOGROUPS, request)
            .await
    }

    pub async fn messages_get_emoji_profile_photo_groups_count(&self, hash: i32) -> Result<i32> {
        let response = self
            .messages_get_emoji_profile_photo_groups(
                protocol::MessagesGetEmojiProfilePhotoGroupsRequest { hash },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiProfilePhotoGroups result".into())
        })?;
        extract_emoji_groups_count(result, "messages.getEmojiProfilePhotoGroups")
    }

    pub async fn messages_get_emoji_profile_photo_groups_summary(
        &self,
        hash: i32,
    ) -> Result<Vec<EmojiGroupSummary>> {
        let response = self
            .messages_get_emoji_profile_photo_groups(
                protocol::MessagesGetEmojiProfilePhotoGroupsRequest { hash },
            )
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.getEmojiProfilePhotoGroups result".into())
        })?;
        extract_emoji_groups_summary(result, "messages.getEmojiProfilePhotoGroups")
    }

    pub async fn messages_search_custom_emoji(
        &self,
        request: protocol::MessagesSearchCustomEmojiRequest,
    ) -> Result<protocol::MessagesSearchCustomEmojiResponse> {
        if request.emoticon.trim().is_empty() {
            return Err(SdkError::InternalError(
                "messages.searchCustomEmoji emoticon must not be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SEARCHCUSTOMEMOJI, request)
            .await
    }

    pub async fn messages_search_custom_emoji_count(
        &self,
        emoticon: String,
        hash: i64,
    ) -> Result<i32> {
        let response = self
            .messages_search_custom_emoji(protocol::MessagesSearchCustomEmojiRequest {
                emoticon,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.searchCustomEmoji result".into())
        })?;
        extract_emoji_list_count(result, "messages.searchCustomEmoji")
    }

    pub async fn messages_search_custom_emoji_summary(
        &self,
        emoticon: String,
        hash: i64,
    ) -> Result<Vec<EmojiListDocumentSummary>> {
        let response = self
            .messages_search_custom_emoji(protocol::MessagesSearchCustomEmojiRequest {
                emoticon,
                hash,
            })
            .await?;
        let result = response.result.ok_or_else(|| {
            SdkError::InternalError("missing messages.searchCustomEmoji result".into())
        })?;
        extract_emoji_list_summary(result, "messages.searchCustomEmoji")
    }

    pub async fn messages_get_recent_stickers(
        &self,
        request: protocol::MessagesGetRecentStickersRequest,
    ) -> Result<protocol::MessagesGetRecentStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETRECENTSTICKERS, request)
            .await
    }

    pub async fn messages_get_recent_stickers_count(
        &self,
        attached: bool,
        hash: i64,
    ) -> Result<i32> {
        let request = MessagesGetRecentStickersRequest {
            attached: attached.then_some(true),
            hash,
        };
        let response = self.messages_get_recent_stickers(request).await?;
        extract_recent_stickers_count(response)
    }

    pub async fn messages_get_recent_stickers_summary(
        &self,
        attached: bool,
        hash: i64,
    ) -> Result<Vec<RecentStickerSummary>> {
        let request = MessagesGetRecentStickersRequest {
            attached: attached.then_some(true),
            hash,
        };
        let response = self.messages_get_recent_stickers(request).await?;
        extract_recent_stickers_summary(response)
    }

    pub async fn messages_get_saved_gifs(
        &self,
        request: protocol::MessagesGetSavedGifsRequest,
    ) -> Result<protocol::MessagesGetSavedGifsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETSAVEDGIFS, request)
            .await
    }

    pub async fn messages_get_saved_gifs_count(&self, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_saved_gifs(MessagesGetSavedGifsRequest { hash })
            .await?;
        extract_saved_gifs_count(response)
    }

    pub async fn messages_get_saved_gifs_summary(&self, hash: i64) -> Result<Vec<SavedGifSummary>> {
        let response = self
            .messages_get_saved_gifs(MessagesGetSavedGifsRequest { hash })
            .await?;
        extract_saved_gifs_summary(response)
    }

    pub async fn messages_get_faved_stickers(
        &self,
        request: protocol::MessagesGetFavedStickersRequest,
    ) -> Result<protocol::MessagesGetFavedStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETFAVEDSTICKERS, request)
            .await
    }

    pub async fn messages_get_faved_stickers_count(&self, hash: i64) -> Result<i32> {
        let response = self
            .messages_get_faved_stickers(MessagesGetFavedStickersRequest { hash })
            .await?;
        extract_faved_stickers_count(response)
    }

    pub async fn messages_get_faved_stickers_summary(
        &self,
        hash: i64,
    ) -> Result<Vec<FavedStickerSummary>> {
        let response = self
            .messages_get_faved_stickers(MessagesGetFavedStickersRequest { hash })
            .await?;
        extract_faved_stickers_summary(response)
    }

    pub async fn messages_save_recent_sticker(
        &self,
        request: protocol::MessagesSaveRecentStickerRequest,
    ) -> Result<protocol::MessagesSaveRecentStickerResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "messages.saveRecentSticker id is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_SAVERECENTSTICKER, request)
            .await
    }

    pub async fn messages_save_recent_sticker_by_document(
        &self,
        attached: bool,
        document_id: i64,
        document_access_hash: i64,
        unsave: bool,
    ) -> Result<bool> {
        if document_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.saveRecentSticker document_id must be positive".into(),
            ));
        }
        let request = MessagesSaveRecentStickerRequest {
            attached: attached.then_some(true),
            id: Some(InputDocument {
                kind: Some(input_document::Kind::InputDocument(InputDocumentCtor {
                    id: document_id,
                    access_hash: document_access_hash,
                    file_reference: vec![],
                })),
            }),
            unsave,
        };
        let response = self.messages_save_recent_sticker(request).await?;
        Ok(response.result)
    }

    pub async fn messages_get_attached_stickers(
        &self,
        request: protocol::MessagesGetAttachedStickersRequest,
    ) -> Result<protocol::MessagesGetAttachedStickersResponse> {
        if request.media.is_none() {
            return Err(SdkError::InternalError(
                "messages.getAttachedStickers media is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_GETATTACHEDSTICKERS, request)
            .await
    }

    pub async fn messages_get_attached_stickers_count(
        &self,
        media: InputStickeredMedia,
    ) -> Result<i32> {
        let response = self
            .messages_get_attached_stickers(MessagesGetAttachedStickersRequest {
                media: Some(media),
            })
            .await?;
        extract_attached_stickers_count(response)
    }

    pub async fn messages_get_attached_stickers_summary(
        &self,
        media: InputStickeredMedia,
    ) -> Result<Vec<AttachedStickerSetSummary>> {
        let response = self
            .messages_get_attached_stickers(MessagesGetAttachedStickersRequest {
                media: Some(media),
            })
            .await?;
        extract_attached_stickers_summary(response)
    }

    pub async fn messages_get_attached_stickers_count_by_document(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> Result<i32> {
        if document_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getAttachedStickers document_id must be positive".into(),
            ));
        }
        self.messages_get_attached_stickers_count(InputStickeredMedia {
            kind: Some(input_stickered_media::Kind::InputStickeredMediaDocument(
                InputStickeredMediaDocumentCtor {
                    id: Some(InputDocument {
                        kind: Some(input_document::Kind::InputDocument(InputDocumentCtor {
                            id: document_id,
                            access_hash: document_access_hash,
                            file_reference: vec![],
                        })),
                    }),
                },
            )),
        })
        .await
    }

    pub async fn messages_get_attached_stickers_summary_by_document(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> Result<Vec<AttachedStickerSetSummary>> {
        if document_id <= 0 {
            return Err(SdkError::InternalError(
                "messages.getAttachedStickers document_id must be positive".into(),
            ));
        }
        self.messages_get_attached_stickers_summary(InputStickeredMedia {
            kind: Some(input_stickered_media::Kind::InputStickeredMediaDocument(
                InputStickeredMediaDocumentCtor {
                    id: Some(InputDocument {
                        kind: Some(input_document::Kind::InputDocument(InputDocumentCtor {
                            id: document_id,
                            access_hash: document_access_hash,
                            file_reference: vec![],
                        })),
                    }),
                },
            )),
        })
        .await
    }

    pub async fn messages_clear_all_drafts(
        &self,
        request: protocol::MessagesClearAllDraftsRequest,
    ) -> Result<protocol::MessagesClearAllDraftsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CLEARALLDRAFTS, request)
            .await
    }

    pub async fn messages_clear_all_drafts_now(&self) -> Result<bool> {
        let response = self
            .messages_clear_all_drafts(MessagesClearAllDraftsRequest {})
            .await?;
        Ok(response.result)
    }

    pub async fn messages_clear_recent_stickers(
        &self,
        request: protocol::MessagesClearRecentStickersRequest,
    ) -> Result<protocol::MessagesClearRecentStickersResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CLEARRECENTSTICKERS, request)
            .await
    }

    pub async fn messages_clear_recent_stickers_by_attached(&self, attached: bool) -> Result<bool> {
        let request = MessagesClearRecentStickersRequest {
            attached: attached.then_some(true),
        };
        let response = self.messages_clear_recent_stickers(request).await?;
        Ok(response.result)
    }

    pub async fn messages_clear_recent_reactions(
        &self,
        request: protocol::MessagesClearRecentReactionsRequest,
    ) -> Result<protocol::MessagesClearRecentReactionsResponse> {
        self.send_uk_request_with_response(API_METHOD_MESSAGES_CLEARRECENTREACTIONS, request)
            .await
    }

    pub async fn messages_clear_recent_reactions_now(&self) -> Result<bool> {
        let response = self
            .messages_clear_recent_reactions(MessagesClearRecentReactionsRequest {})
            .await?;
        Ok(response.result)
    }

    pub async fn messages_upload_encrypted_file(
        &self,
        request: protocol::MessagesUploadEncryptedFileRequest,
    ) -> Result<protocol::MessagesUploadEncryptedFileResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadEncryptedFile peer is required".into(),
            ));
        }
        if request.file.is_none() {
            return Err(SdkError::InternalError(
                "messages.uploadEncryptedFile file is required".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_MESSAGES_UPLOADENCRYPTEDFILE, request)
            .await
    }

    pub async fn messages_upload_encrypted_file_by_ids(
        &self,
        encrypted_chat_id: i32,
        encrypted_chat_access_hash: i64,
        backend_file_id: String,
        key_fingerprint: i32,
    ) -> Result<i64> {
        if encrypted_chat_id <= 0 {
            return Err(SdkError::InternalError(
                "encrypted_chat_id must be positive".into(),
            ));
        }
        if backend_file_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "backend_file_id must not be empty".into(),
            ));
        }
        let request = MessagesUploadEncryptedFileRequest {
            peer: Some(InputEncryptedChat {
                kind: Some(protocol::input_encrypted_chat::Kind::InputEncryptedChat(
                    InputEncryptedChatCtor {
                        chat_id: encrypted_chat_id,
                        access_hash: encrypted_chat_access_hash,
                    },
                )),
            }),
            file: Some(InputEncryptedFile {
                kind: Some(
                    protocol::input_encrypted_file::Kind::InputEncryptedFileUploaded(
                        InputEncryptedFileUploadedCtor {
                            id: backend_file_id,
                            parts: 1,
                            md5_checksum: String::new(),
                            key_fingerprint,
                        },
                    ),
                ),
            }),
        };
        let response = self.messages_upload_encrypted_file(request).await?;
        extract_uploaded_encrypted_file_id(response)
    }

    pub async fn contacts_get_statuses(&self) -> Result<protocol::ContactsGetStatusesResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CONTACTS_GETSTATUSES,
            protocol::ContactsGetStatusesRequest {},
        )
        .await
    }

    pub async fn contacts_get_contacts(
        &self,
        request: protocol::ContactsGetContactsRequest,
    ) -> Result<protocol::ContactsGetContactsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETCONTACTS, request)
            .await
    }

    pub async fn contacts_import_contacts(
        &self,
        request: protocol::ContactsImportContactsRequest,
    ) -> Result<protocol::ContactsImportContactsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_IMPORTCONTACTS, request)
            .await
    }

    pub async fn contacts_delete_contacts(
        &self,
        request: protocol::ContactsDeleteContactsRequest,
    ) -> Result<protocol::ContactsDeleteContactsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_DELETECONTACTS, request)
            .await
    }

    pub async fn contacts_block(
        &self,
        request: protocol::ContactsBlockRequest,
    ) -> Result<protocol::ContactsBlockResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_BLOCK, request)
            .await
    }

    pub async fn contacts_unblock(
        &self,
        request: protocol::ContactsUnblockRequest,
    ) -> Result<protocol::ContactsUnblockResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_UNBLOCK, request)
            .await
    }

    pub async fn contacts_get_blocked(
        &self,
        request: protocol::ContactsGetBlockedRequest,
    ) -> Result<protocol::ContactsGetBlockedResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETBLOCKED, request)
            .await
    }

    pub async fn contacts_get_contact_ids(
        &self,
        request: protocol::ContactsGetContactIDsRequest,
    ) -> Result<protocol::ContactsGetContactIDsResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETCONTACTIDS, request)
            .await
    }

    pub async fn contacts_delete_by_phones(
        &self,
        request: protocol::ContactsDeleteByPhonesRequest,
    ) -> Result<protocol::ContactsDeleteByPhonesResponse> {
        if request.phones.is_empty() || request.phones.iter().any(|phone| phone.trim().is_empty()) {
            return Err(SdkError::InternalError(
                "contacts.deleteByPhones phones cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_DELETEBYPHONES, request)
            .await
    }

    pub async fn contacts_search(
        &self,
        request: protocol::ContactsSearchRequest,
    ) -> Result<protocol::ContactsSearchResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.search q cannot be empty".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "contacts.search limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_SEARCH, request)
            .await
    }

    pub async fn contacts_resolve_username(
        &self,
        request: protocol::ContactsResolveUsernameRequest,
    ) -> Result<protocol::ContactsResolveUsernameResponse> {
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.resolveUsername username cannot be empty".into(),
            ));
        }
        if request
            .referer
            .as_deref()
            .is_some_and(|referer| referer.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "contacts.resolveUsername referer cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_RESOLVEUSERNAME, request)
            .await
    }

    pub async fn contacts_get_top_peers(
        &self,
        request: protocol::ContactsGetTopPeersRequest,
    ) -> Result<protocol::ContactsGetTopPeersResponse> {
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "contacts.getTopPeers offset cannot be negative".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "contacts.getTopPeers limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETTOPPEERS, request)
            .await
    }

    pub async fn contacts_reset_top_peer_rating(
        &self,
        request: protocol::ContactsResetTopPeerRatingRequest,
    ) -> Result<protocol::ContactsResetTopPeerRatingResponse> {
        if request.category.is_none() {
            return Err(SdkError::InternalError(
                "contacts.resetTopPeerRating category is required".into(),
            ));
        }
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "contacts.resetTopPeerRating peer is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_RESETTOPPEERRATING, request)
            .await
    }

    pub async fn contacts_reset_saved(&self) -> Result<protocol::ContactsResetSavedResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CONTACTS_RESETSAVED,
            protocol::ContactsResetSavedRequest {},
        )
        .await
    }

    pub async fn contacts_get_saved(&self) -> Result<protocol::ContactsGetSavedResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CONTACTS_GETSAVED,
            protocol::ContactsGetSavedRequest {},
        )
        .await
    }

    pub async fn contacts_toggle_top_peers(
        &self,
        request: protocol::ContactsToggleTopPeersRequest,
    ) -> Result<protocol::ContactsToggleTopPeersResponse> {
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_TOGGLETOPPEERS, request)
            .await
    }

    pub async fn contacts_add_contact(
        &self,
        request: protocol::ContactsAddContactRequest,
    ) -> Result<protocol::ContactsAddContactResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "contacts.addContact id is required".into(),
            ));
        }
        if request.first_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.addContact first_name cannot be empty".into(),
            ));
        }
        if request.phone.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.addContact phone cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_ADDCONTACT, request)
            .await
    }

    pub async fn contacts_accept_contact(
        &self,
        request: protocol::ContactsAcceptContactRequest,
    ) -> Result<protocol::ContactsAcceptContactResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "contacts.acceptContact id is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_ACCEPTCONTACT, request)
            .await
    }

    pub async fn contacts_get_located(
        &self,
        request: protocol::ContactsGetLocatedRequest,
    ) -> Result<protocol::ContactsGetLocatedResponse> {
        if request.geo_point.is_none() {
            return Err(SdkError::InternalError(
                "contacts.getLocated geo_point is required".into(),
            ));
        }
        if request
            .self_expires
            .is_some_and(|self_expires| self_expires <= 0)
        {
            return Err(SdkError::InternalError(
                "contacts.getLocated self_expires must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETLOCATED, request)
            .await
    }

    pub async fn contacts_block_from_replies(
        &self,
        request: protocol::ContactsBlockFromRepliesRequest,
    ) -> Result<protocol::ContactsBlockFromRepliesResponse> {
        if request.msg_id <= 0 {
            return Err(SdkError::InternalError(
                "contacts.blockFromReplies msg_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_BLOCKFROMREPLIES, request)
            .await
    }

    pub async fn contacts_resolve_phone(
        &self,
        request: protocol::ContactsResolvePhoneRequest,
    ) -> Result<protocol::ContactsResolvePhoneResponse> {
        if request.phone.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.resolvePhone phone cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_RESOLVEPHONE, request)
            .await
    }

    pub async fn contacts_export_contact_token(
        &self,
    ) -> Result<protocol::ContactsExportContactTokenResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CONTACTS_EXPORTCONTACTTOKEN,
            protocol::ContactsExportContactTokenRequest {},
        )
        .await
    }

    pub async fn contacts_import_contact_token(
        &self,
        request: protocol::ContactsImportContactTokenRequest,
    ) -> Result<protocol::ContactsImportContactTokenResponse> {
        if request.token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.importContactToken token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_IMPORTCONTACTTOKEN, request)
            .await
    }

    pub async fn contacts_edit_close_friends(
        &self,
        request: protocol::ContactsEditCloseFriendsRequest,
    ) -> Result<protocol::ContactsEditCloseFriendsResponse> {
        if request.id.is_empty() || request.id.iter().any(|id| *id <= 0) {
            return Err(SdkError::InternalError(
                "contacts.editCloseFriends id must contain positive values".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_EDITCLOSEFRIENDS, request)
            .await
    }

    pub async fn contacts_set_blocked(
        &self,
        request: protocol::ContactsSetBlockedRequest,
    ) -> Result<protocol::ContactsSetBlockedResponse> {
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "contacts.setBlocked id cannot be empty".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "contacts.setBlocked limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_SETBLOCKED, request)
            .await
    }

    pub async fn contacts_get_birthdays(&self) -> Result<protocol::ContactsGetBirthdaysResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_CONTACTS_GETBIRTHDAYS,
            protocol::ContactsGetBirthdaysRequest {},
        )
        .await
    }

    pub async fn contacts_get_sponsored_peers(
        &self,
        request: protocol::ContactsGetSponsoredPeersRequest,
    ) -> Result<protocol::ContactsGetSponsoredPeersResponse> {
        if request.q.trim().is_empty() {
            return Err(SdkError::InternalError(
                "contacts.getSponsoredPeers q cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_GETSPONSOREDPEERS, request)
            .await
    }

    pub async fn contacts_update_contact_note(
        &self,
        request: protocol::ContactsUpdateContactNoteRequest,
    ) -> Result<protocol::ContactsUpdateContactNoteResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "contacts.updateContactNote id is required".into(),
            ));
        }
        if request.note.is_none() {
            return Err(SdkError::InternalError(
                "contacts.updateContactNote note is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_CONTACTS_UPDATECONTACTNOTE, request)
            .await
    }

    pub async fn account_set_privacy(
        &self,
        request: protocol::AccountSetPrivacyRequest,
    ) -> Result<protocol::AccountSetPrivacyResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SETPRIVACY, request)
            .await
    }

    pub async fn account_get_privacy(
        &self,
        request: protocol::AccountGetPrivacyRequest,
    ) -> Result<protocol::AccountGetPrivacyResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_GETPRIVACY, request)
            .await
    }

    pub async fn account_update_notify_settings(
        &self,
        request: protocol::AccountUpdateNotifySettingsRequest,
    ) -> Result<protocol::AccountUpdateNotifySettingsResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_UPDATENOTIFYSETTINGS, request)
            .await
    }

    pub async fn account_get_notify_settings(
        &self,
        request: protocol::AccountGetNotifySettingsRequest,
    ) -> Result<protocol::AccountGetNotifySettingsResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_GETNOTIFYSETTINGS, request)
            .await
    }

    pub async fn account_reset_notify_settings(
        &self,
    ) -> Result<protocol::AccountResetNotifySettingsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_RESETNOTIFYSETTINGS,
            protocol::AccountResetNotifySettingsRequest {},
        )
        .await
    }

    pub async fn account_get_global_privacy_settings(
        &self,
    ) -> Result<protocol::AccountGetGlobalPrivacySettingsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_GETGLOBALPRIVACYSETTINGS,
            protocol::AccountGetGlobalPrivacySettingsRequest {},
        )
        .await
    }

    pub async fn account_set_global_privacy_settings(
        &self,
        request: protocol::AccountSetGlobalPrivacySettingsRequest,
    ) -> Result<protocol::AccountSetGlobalPrivacySettingsResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SETGLOBALPRIVACYSETTINGS, request)
            .await
    }

    pub async fn account_update_profile(
        &self,
        request: protocol::AccountUpdateProfileRequest,
    ) -> Result<protocol::AccountUpdateProfileResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_UPDATEPROFILE, request)
            .await
    }

    pub async fn users_get_full_user(
        &self,
        request: protocol::UsersGetFullUserRequest,
    ) -> Result<protocol::UsersGetFullUserResponse> {
        self.send_uk_request_with_response(UK_METHOD_USERS_GETFULLUSER, request)
            .await
    }

    pub async fn users_get_users(
        &self,
        request: protocol::UsersGetUsersRequest,
    ) -> Result<protocol::UsersGetUsersResponse> {
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "users.getUsers id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_GETUSERS, request)
            .await
    }

    pub async fn users_set_secure_value_errors(
        &self,
        request: protocol::UsersSetSecureValueErrorsRequest,
    ) -> Result<protocol::UsersSetSecureValueErrorsResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "users.setSecureValueErrors id is required".into(),
            ));
        }
        if request.errors.is_empty() {
            return Err(SdkError::InternalError(
                "users.setSecureValueErrors errors cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_SETSECUREVALUEERRORS, request)
            .await
    }

    pub async fn users_get_requirements_to_contact(
        &self,
        request: protocol::UsersGetRequirementsToContactRequest,
    ) -> Result<protocol::UsersGetRequirementsToContactResponse> {
        if request.id.is_empty() {
            return Err(SdkError::InternalError(
                "users.getRequirementsToContact id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_GETREQUIREMENTSTOCONTACT, request)
            .await
    }

    pub async fn users_get_saved_music(
        &self,
        request: protocol::UsersGetSavedMusicRequest,
    ) -> Result<protocol::UsersGetSavedMusicResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "users.getSavedMusic id is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "users.getSavedMusic limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_GETSAVEDMUSIC, request)
            .await
    }

    pub async fn users_get_saved_music_by_id(
        &self,
        request: protocol::UsersGetSavedMusicByIdRequest,
    ) -> Result<protocol::UsersGetSavedMusicByIdResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "users.getSavedMusicByID id is required".into(),
            ));
        }
        if request.documents.is_empty() {
            return Err(SdkError::InternalError(
                "users.getSavedMusicByID documents cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_GETSAVEDMUSICBYID, request)
            .await
    }

    pub async fn users_suggest_birthday(
        &self,
        request: protocol::UsersSuggestBirthdayRequest,
    ) -> Result<protocol::UsersSuggestBirthdayResponse> {
        if request.id.is_none() {
            return Err(SdkError::InternalError(
                "users.suggestBirthday id is required".into(),
            ));
        }
        if request.birthday.is_none() {
            return Err(SdkError::InternalError(
                "users.suggestBirthday birthday is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_USERS_SUGGESTBIRTHDAY, request)
            .await
    }

    pub async fn feed_bind_message(
        &self,
        request: protocol::FeedBindMessageRequest,
    ) -> Result<protocol::FeedBindMessageResponse> {
        if request.channel_id <= 0 {
            return Err(SdkError::InternalError(
                "feed.bindMessage channel_id must be positive".into(),
            ));
        }
        if request.message_id <= 0 {
            return Err(SdkError::InternalError(
                "feed.bindMessage message_id must be positive".into(),
            ));
        }
        if request.feed_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "feed.bindMessage feed_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_FEED_BIND_MESSAGE, request)
            .await
    }

    pub async fn feed_get_message_ref(
        &self,
        request: protocol::FeedGetMessageRefRequest,
    ) -> Result<protocol::FeedGetMessageRefResponse> {
        if request.channel_id <= 0 {
            return Err(SdkError::InternalError(
                "feed.getMessageRef channel_id must be positive".into(),
            ));
        }
        if request.message_id <= 0 {
            return Err(SdkError::InternalError(
                "feed.getMessageRef message_id must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_FEED_GET_MESSAGE_REF, request)
            .await
    }

    pub async fn feed_get_interaction(
        &self,
        request: protocol::FeedGetInteractionRequest,
    ) -> Result<protocol::FeedGetInteractionResponse> {
        if request.feed_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "feed.getInteraction feed_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_FEED_GET_INTERACTION, request)
            .await
    }

    pub async fn feed_set_favorite(
        &self,
        request: protocol::FeedSetFavoriteRequest,
    ) -> Result<protocol::FeedSetFavoriteResponse> {
        if request.user_id <= 0 {
            return Err(SdkError::InternalError(
                "feed.setFavorite user_id must be positive".into(),
            ));
        }
        if request.feed_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "feed.setFavorite feed_id cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(API_METHOD_FEED_SET_FAVORITE, request)
            .await
    }

    pub async fn updates_get_state(&self) -> Result<protocol::UpdatesGetStateResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_UPDATES_GETSTATE,
            protocol::UpdatesGetStateRequest {},
        )
        .await
    }

    pub async fn updates_get_difference(
        &self,
        request: protocol::UpdatesGetDifferenceRequest,
    ) -> Result<protocol::UpdatesGetDifferenceResponse> {
        self.send_uk_request_with_response(UK_METHOD_UPDATES_GETDIFFERENCE, request)
            .await
    }

    pub async fn updates_get_channel_difference(
        &self,
        request: protocol::UpdatesGetChannelDifferenceRequest,
    ) -> Result<protocol::UpdatesGetChannelDifferenceResponse> {
        if request.channel.is_none() {
            return Err(SdkError::InternalError(
                "updates.getChannelDifference channel is required".into(),
            ));
        }
        if request.filter.is_none() {
            return Err(SdkError::InternalError(
                "updates.getChannelDifference filter is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "updates.getChannelDifference limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPDATES_GETCHANNELDIFFERENCE, request)
            .await
    }

    pub async fn upload_save_file_part(
        &self,
        request: protocol::UploadSaveFilePartRequest,
    ) -> Result<protocol::UploadSaveFilePartResponse> {
        if request.file_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "upload.saveFilePart file_id cannot be empty".into(),
            ));
        }
        if request.file_part < 0 {
            return Err(SdkError::InternalError(
                "upload.saveFilePart file_part cannot be negative".into(),
            ));
        }
        if request.bytes.is_empty() {
            return Err(SdkError::InternalError(
                "upload.saveFilePart bytes cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_SAVEFILEPART, request)
            .await
    }

    pub async fn upload_get_file(
        &self,
        request: protocol::UploadGetFileRequest,
    ) -> Result<protocol::UploadGetFileResponse> {
        if request.location.is_none() {
            return Err(SdkError::InternalError(
                "upload.getFile location is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "upload.getFile limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_GETFILE, request)
            .await
    }

    pub async fn upload_save_big_file_part(
        &self,
        request: protocol::UploadSaveBigFilePartRequest,
    ) -> Result<protocol::UploadSaveBigFilePartResponse> {
        if request.file_id.trim().is_empty() {
            return Err(SdkError::InternalError(
                "upload.saveBigFilePart file_id cannot be empty".into(),
            ));
        }
        if request.file_part < 0 {
            return Err(SdkError::InternalError(
                "upload.saveBigFilePart file_part cannot be negative".into(),
            ));
        }
        if request.file_total_parts <= 0 {
            return Err(SdkError::InternalError(
                "upload.saveBigFilePart file_total_parts must be positive".into(),
            ));
        }
        if request.file_part >= request.file_total_parts {
            return Err(SdkError::InternalError(
                "upload.saveBigFilePart file_part must be less than file_total_parts".into(),
            ));
        }
        if request.bytes.is_empty() {
            return Err(SdkError::InternalError(
                "upload.saveBigFilePart bytes cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_SAVEBIGFILEPART, request)
            .await
    }

    pub async fn upload_get_web_file(
        &self,
        request: protocol::UploadGetWebFileRequest,
    ) -> Result<protocol::UploadGetWebFileResponse> {
        if request.location.is_none() {
            return Err(SdkError::InternalError(
                "upload.getWebFile location is required".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "upload.getWebFile limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_GETWEBFILE, request)
            .await
    }

    pub async fn upload_get_cdn_file(
        &self,
        mut request: protocol::UploadGetCdnFileRequest,
    ) -> Result<protocol::UploadGetCdnFileResponse> {
        request.file_token = normalize_cdn_file_token("upload.getCdnFile", &request.file_token)?;
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "upload.getCdnFile offset cannot be negative".into(),
            ));
        }
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "upload.getCdnFile limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_GETCDNFILE, request)
            .await
    }

    pub async fn upload_reupload_cdn_file(
        &self,
        mut request: protocol::UploadReuploadCdnFileRequest,
    ) -> Result<protocol::UploadReuploadCdnFileResponse> {
        request.file_token =
            normalize_cdn_file_token("upload.reuploadCdnFile", &request.file_token)?;
        if request.request_token.is_empty() {
            return Err(SdkError::InternalError(
                "upload.reuploadCdnFile request_token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_REUPLOADCDNFILE, request)
            .await
    }

    pub async fn upload_get_cdn_file_hashes(
        &self,
        mut request: protocol::UploadGetCdnFileHashesRequest,
    ) -> Result<protocol::UploadGetCdnFileHashesResponse> {
        request.file_token =
            normalize_cdn_file_token("upload.getCdnFileHashes", &request.file_token)?;
        if request.offset < 0 {
            return Err(SdkError::InternalError(
                "upload.getCdnFileHashes offset cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_GETCDNFILEHASHES, request)
            .await
    }

    pub async fn upload_get_file_hashes(
        &self,
        request: protocol::UploadGetFileHashesRequest,
    ) -> Result<protocol::UploadGetFileHashesResponse> {
        if request.location.is_none() {
            return Err(SdkError::InternalError(
                "upload.getFileHashes location is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_UPLOAD_GETFILEHASHES, request)
            .await
    }

    pub async fn auth_log_out_uk(&self) -> Result<protocol::AuthLogOutResponse> {
        self.send_uk_request_with_response(UK_METHOD_TL_AUTH_LOGOUT, protocol::AuthLogOutRequest {})
            .await
    }

    pub async fn stickers_create_sticker_set(
        &self,
        request: protocol::StickersCreateStickerSetRequest,
    ) -> Result<protocol::StickersCreateStickerSetResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "stickers.createStickerSet user_id is required".into(),
            ));
        }
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "stickers.createStickerSet title cannot be empty".into(),
            ));
        }
        if request.short_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "stickers.createStickerSet short_name cannot be empty".into(),
            ));
        }
        if request.stickers.is_empty() {
            return Err(SdkError::InternalError(
                "stickers.createStickerSet stickers cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_CREATESTICKERSET, request)
            .await
    }

    pub async fn stickers_remove_sticker_from_set(
        &self,
        request: protocol::StickersRemoveStickerFromSetRequest,
    ) -> Result<protocol::StickersRemoveStickerFromSetResponse> {
        if request.sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.removeStickerFromSet sticker is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_REMOVESTICKERFROMSET, request)
            .await
    }

    pub async fn stickers_change_sticker_position(
        &self,
        request: protocol::StickersChangeStickerPositionRequest,
    ) -> Result<protocol::StickersChangeStickerPositionResponse> {
        if request.sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.changeStickerPosition sticker is required".into(),
            ));
        }
        if request.position < 0 {
            return Err(SdkError::InternalError(
                "stickers.changeStickerPosition position cannot be negative".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_CHANGESTICKERPOSITION, request)
            .await
    }

    pub async fn stickers_add_sticker_to_set(
        &self,
        request: protocol::StickersAddStickerToSetRequest,
    ) -> Result<protocol::StickersAddStickerToSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "stickers.addStickerToSet stickerset is required".into(),
            ));
        }
        if request.sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.addStickerToSet sticker is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_ADDSTICKERTOSET, request)
            .await
    }

    pub async fn stickers_set_sticker_set_thumb(
        &self,
        request: protocol::StickersSetStickerSetThumbRequest,
    ) -> Result<protocol::StickersSetStickerSetThumbResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "stickers.setStickerSetThumb stickerset is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_SETSTICKERSETTHUMB, request)
            .await
    }

    pub async fn stickers_check_short_name(
        &self,
        request: protocol::StickersCheckShortNameRequest,
    ) -> Result<protocol::StickersCheckShortNameResponse> {
        if request.short_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "stickers.checkShortName short_name cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_CHECKSHORTNAME, request)
            .await
    }

    pub async fn stickers_suggest_short_name(
        &self,
        request: protocol::StickersSuggestShortNameRequest,
    ) -> Result<protocol::StickersSuggestShortNameResponse> {
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "stickers.suggestShortName title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_SUGGESTSHORTNAME, request)
            .await
    }

    pub async fn stickers_change_sticker(
        &self,
        request: protocol::StickersChangeStickerRequest,
    ) -> Result<protocol::StickersChangeStickerResponse> {
        if request.sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.changeSticker sticker is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_CHANGESTICKER, request)
            .await
    }

    pub async fn stickers_rename_sticker_set(
        &self,
        request: protocol::StickersRenameStickerSetRequest,
    ) -> Result<protocol::StickersRenameStickerSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "stickers.renameStickerSet stickerset is required".into(),
            ));
        }
        if request.title.trim().is_empty() {
            return Err(SdkError::InternalError(
                "stickers.renameStickerSet title cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_RENAMESTICKERSET, request)
            .await
    }

    pub async fn stickers_delete_sticker_set(
        &self,
        request: protocol::StickersDeleteStickerSetRequest,
    ) -> Result<protocol::StickersDeleteStickerSetResponse> {
        if request.stickerset.is_none() {
            return Err(SdkError::InternalError(
                "stickers.deleteStickerSet stickerset is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_DELETESTICKERSET, request)
            .await
    }

    pub async fn stickers_replace_sticker(
        &self,
        request: protocol::StickersReplaceStickerRequest,
    ) -> Result<protocol::StickersReplaceStickerResponse> {
        if request.sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.replaceSticker sticker is required".into(),
            ));
        }
        if request.new_sticker.is_none() {
            return Err(SdkError::InternalError(
                "stickers.replaceSticker new_sticker is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_STICKERS_REPLACESTICKER, request)
            .await
    }

    pub async fn langpack_get_lang_pack(
        &self,
        request: protocol::LangpackGetLangPackRequest,
    ) -> Result<protocol::LangpackGetLangPackResponse> {
        if request.lang_pack.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getLangPack lang_pack cannot be empty".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getLangPack lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_LANGPACK_GETLANGPACK, request)
            .await
    }

    pub async fn langpack_get_strings(
        &self,
        request: protocol::LangpackGetStringsRequest,
    ) -> Result<protocol::LangpackGetStringsResponse> {
        if request.lang_pack.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getStrings lang_pack cannot be empty".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getStrings lang_code cannot be empty".into(),
            ));
        }
        if request.keys.is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getStrings keys cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_LANGPACK_GETSTRINGS, request)
            .await
    }

    pub async fn langpack_get_difference(
        &self,
        request: protocol::LangpackGetDifferenceRequest,
    ) -> Result<protocol::LangpackGetDifferenceResponse> {
        if request.lang_pack.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getDifference lang_pack cannot be empty".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getDifference lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_LANGPACK_GETDIFFERENCE, request)
            .await
    }

    pub async fn langpack_get_languages(
        &self,
        request: protocol::LangpackGetLanguagesRequest,
    ) -> Result<protocol::LangpackGetLanguagesResponse> {
        if request.lang_pack.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getLanguages lang_pack cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_LANGPACK_GETLANGUAGES, request)
            .await
    }

    pub async fn langpack_get_language(
        &self,
        request: protocol::LangpackGetLanguageRequest,
    ) -> Result<protocol::LangpackGetLanguageResponse> {
        if request.lang_pack.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getLanguage lang_pack cannot be empty".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "langpack.getLanguage lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_LANGPACK_GETLANGUAGE, request)
            .await
    }

    pub async fn folders_edit_peer_folders(
        &self,
        request: protocol::FoldersEditPeerFoldersRequest,
    ) -> Result<protocol::FoldersEditPeerFoldersResponse> {
        if request.folder_peers.is_empty() {
            return Err(SdkError::InternalError(
                "folders.editPeerFolders folder_peers cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_FOLDERS_EDITPEERFOLDERS, request)
            .await
    }

    pub async fn folders_edit_single_peer_folder(
        &self,
        peer: PeerId,
        folder_id: i32,
    ) -> Result<bool> {
        if folder_id < 0 {
            return Err(SdkError::InternalError(
                "folders.editPeerFolders folder_id must be non-negative".into(),
            ));
        }
        let input_peer = input_peer_from_dialog_filter_peer(&peer)?;
        let response = self
            .folders_edit_peer_folders(protocol::FoldersEditPeerFoldersRequest {
                folder_peers: vec![InputFolderPeer {
                    kind: Some(input_folder_peer::Kind::InputFolderPeer(
                        InputFolderPeerCtor {
                            peer: Some(input_peer),
                            folder_id,
                        },
                    )),
                }],
            })
            .await?;
        Ok(response.result.is_some())
    }

    pub async fn init_connection(
        &self,
        request: protocol::InitConnectionRequest,
    ) -> Result<protocol::InitConnectionResponse> {
        if request.api_id <= 0 {
            return Err(SdkError::InternalError(
                "initConnection api_id must be positive".into(),
            ));
        }
        if request.device_model.trim().is_empty() {
            return Err(SdkError::InternalError(
                "initConnection device_model cannot be empty".into(),
            ));
        }
        if request.query.is_empty() {
            return Err(SdkError::InternalError(
                "initConnection query cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_INITCONNECTION, request)
            .await
    }

    pub async fn help_get_config(&self) -> Result<protocol::HelpGetConfigResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETCONFIG,
            protocol::HelpGetConfigRequest {},
        )
        .await
    }

    pub async fn help_get_dc_options(&self) -> Result<protocol::HelpGetDcOptionsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETDCOPTIONS,
            protocol::HelpGetDcOptionsRequest {},
        )
        .await
    }

    pub async fn help_get_nearest_dc(&self) -> Result<protocol::HelpGetNearestDcResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETNEARESTDC,
            protocol::HelpGetNearestDcRequest {},
        )
        .await
    }

    pub async fn help_get_app_update(
        &self,
        request: protocol::HelpGetAppUpdateRequest,
    ) -> Result<protocol::HelpGetAppUpdateResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETAPPUPDATE, request)
            .await
    }

    pub async fn help_get_invite_text(&self) -> Result<protocol::HelpGetInviteTextResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETINVITETEXT,
            protocol::HelpGetInviteTextRequest {},
        )
        .await
    }

    pub async fn help_get_support(&self) -> Result<protocol::HelpGetSupportResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETSUPPORT,
            protocol::HelpGetSupportRequest {},
        )
        .await
    }

    pub async fn help_set_bot_updates_status(
        &self,
        request: protocol::HelpSetBotUpdatesStatusRequest,
    ) -> Result<protocol::HelpSetBotUpdatesStatusResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_SETBOTUPDATESSTATUS, request)
            .await
    }

    pub async fn help_get_cdn_config(&self) -> Result<protocol::HelpGetCdnConfigResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETCDNCONFIG,
            protocol::HelpGetCdnConfigRequest {},
        )
        .await
    }

    pub async fn help_get_recent_me_urls(
        &self,
        request: protocol::HelpGetRecentMeUrlsRequest,
    ) -> Result<protocol::HelpGetRecentMeUrlsResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETRECENTMEURLS, request)
            .await
    }

    pub async fn help_get_terms_of_service_update(
        &self,
    ) -> Result<protocol::HelpGetTermsOfServiceUpdateResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETTERMSOFSERVICEUPDATE,
            protocol::HelpGetTermsOfServiceUpdateRequest {},
        )
        .await
    }

    pub async fn help_accept_terms_of_service(
        &self,
        request: protocol::HelpAcceptTermsOfServiceRequest,
    ) -> Result<protocol::HelpAcceptTermsOfServiceResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_ACCEPTTERMSOFSERVICE, request)
            .await
    }

    pub async fn help_get_deep_link_info(
        &self,
        request: protocol::HelpGetDeepLinkInfoRequest,
    ) -> Result<protocol::HelpGetDeepLinkInfoResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETDEEPLINKINFO, request)
            .await
    }

    pub async fn help_get_app_config(
        &self,
        request: protocol::HelpGetAppConfigRequest,
    ) -> Result<protocol::HelpGetAppConfigResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETAPPCONFIG, request)
            .await
    }

    pub async fn help_save_app_log(
        &self,
        request: protocol::HelpSaveAppLogRequest,
    ) -> Result<protocol::HelpSaveAppLogResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_SAVEAPPLOG, request)
            .await
    }

    pub async fn help_get_passport_config(
        &self,
        request: protocol::HelpGetPassportConfigRequest,
    ) -> Result<protocol::HelpGetPassportConfigResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETPASSPORTCONFIG, request)
            .await
    }

    pub async fn help_get_support_name(&self) -> Result<protocol::HelpGetSupportNameResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETSUPPORTNAME,
            protocol::HelpGetSupportNameRequest {},
        )
        .await
    }

    pub async fn help_get_user_info(
        &self,
        request: protocol::HelpGetUserInfoRequest,
    ) -> Result<protocol::HelpGetUserInfoResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETUSERINFO, request)
            .await
    }

    pub async fn help_edit_user_info(
        &self,
        request: protocol::HelpEditUserInfoRequest,
    ) -> Result<protocol::HelpEditUserInfoResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_EDITUSERINFO, request)
            .await
    }

    pub async fn help_get_promo_data(&self) -> Result<protocol::HelpGetPromoDataResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETPROMODATA,
            protocol::HelpGetPromoDataRequest {},
        )
        .await
    }

    pub async fn help_hide_promo_data(
        &self,
        request: protocol::HelpHidePromoDataRequest,
    ) -> Result<protocol::HelpHidePromoDataResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_HIDEPROMODATA, request)
            .await
    }

    pub async fn help_dismiss_suggestion(
        &self,
        request: protocol::HelpDismissSuggestionRequest,
    ) -> Result<protocol::HelpDismissSuggestionResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_DISMISSSUGGESTION, request)
            .await
    }

    pub async fn help_get_countries_list(
        &self,
        request: protocol::HelpGetCountriesListRequest,
    ) -> Result<protocol::HelpGetCountriesListResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETCOUNTRIESLIST, request)
            .await
    }

    pub async fn help_get_premium_promo(&self) -> Result<protocol::HelpGetPremiumPromoResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_HELP_GETPREMIUMPROMO,
            protocol::HelpGetPremiumPromoRequest {},
        )
        .await
    }

    pub async fn help_get_peer_colors(
        &self,
        request: protocol::HelpGetPeerColorsRequest,
    ) -> Result<protocol::HelpGetPeerColorsResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETPEERCOLORS, request)
            .await
    }

    pub async fn help_get_peer_profile_colors(
        &self,
        request: protocol::HelpGetPeerProfileColorsRequest,
    ) -> Result<protocol::HelpGetPeerProfileColorsResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETPEERPROFILECOLORS, request)
            .await
    }

    pub async fn help_get_timezones_list(
        &self,
        request: protocol::HelpGetTimezonesListRequest,
    ) -> Result<protocol::HelpGetTimezonesListResponse> {
        self.send_uk_request_with_response(UK_METHOD_HELP_GETTIMEZONESLIST, request)
            .await
    }

    pub async fn account_update_status(&self, offline: bool) -> Result<bool> {
        let response: protocol::AccountUpdateStatusResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_UPDATESTATUS,
                protocol::AccountUpdateStatusRequest { offline },
            )
            .await?;
        Ok(response.result)
    }

    pub async fn account_check_username(&self, username: impl Into<String>) -> Result<bool> {
        let username = username.into();
        if username.trim().is_empty() {
            return Err(SdkError::InternalError("username cannot be empty".into()));
        }
        let response: protocol::AccountCheckUsernameResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_CHECKUSERNAME,
                protocol::AccountCheckUsernameRequest { username },
            )
            .await?;
        Ok(response.result)
    }

    pub async fn account_update_username(
        &self,
        username: impl Into<String>,
    ) -> Result<protocol::AccountUpdateUsernameResponse> {
        let username = username.into();
        if username.trim().is_empty() {
            return Err(SdkError::InternalError("username cannot be empty".into()));
        }
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_UPDATEUSERNAME,
            protocol::AccountUpdateUsernameRequest { username },
        )
        .await
    }

    pub async fn account_delete_account(
        &self,
        request: protocol::AccountDeleteAccountRequest,
    ) -> Result<protocol::AccountDeleteAccountResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_DELETEACCOUNT, request)
            .await
    }

    pub async fn account_send_change_phone_code(
        &self,
        request: protocol::AccountSendChangePhoneCodeRequest,
    ) -> Result<protocol::AccountSendChangePhoneCodeResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SENDCHANGEPHONECODE, request)
            .await
    }

    pub async fn account_change_phone(
        &self,
        request: protocol::AccountChangePhoneRequest,
    ) -> Result<protocol::AccountChangePhoneResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_CHANGEPHONE, request)
            .await
    }

    pub async fn account_send_confirm_phone_code(
        &self,
        request: protocol::AccountSendConfirmPhoneCodeRequest,
    ) -> Result<protocol::AccountSendConfirmPhoneCodeResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SENDCONFIRMPHONECODE, request)
            .await
    }

    pub async fn account_confirm_phone(
        &self,
        request: protocol::AccountConfirmPhoneRequest,
    ) -> Result<protocol::AccountConfirmPhoneResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_CONFIRMPHONE, request)
            .await
    }

    pub async fn account_send_verify_phone_code(
        &self,
        request: protocol::AccountSendVerifyPhoneCodeRequest,
    ) -> Result<protocol::AccountSendVerifyPhoneCodeResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SENDVERIFYPHONECODE, request)
            .await
    }

    pub async fn account_verify_phone(
        &self,
        request: protocol::AccountVerifyPhoneRequest,
    ) -> Result<protocol::AccountVerifyPhoneResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_VERIFYPHONE, request)
            .await
    }

    pub async fn account_send_verify_email_code(
        &self,
        request: protocol::AccountSendVerifyEmailCodeRequest,
    ) -> Result<protocol::AccountSendVerifyEmailCodeResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SENDVERIFYEMAILCODE, request)
            .await
    }

    pub async fn account_verify_email(
        &self,
        request: protocol::AccountVerifyEmailRequest,
    ) -> Result<protocol::AccountVerifyEmailResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_VERIFYEMAIL, request)
            .await
    }

    pub async fn account_get_authorizations(
        &self,
    ) -> Result<protocol::AccountGetAuthorizationsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_GETAUTHORIZATIONS,
            protocol::AccountGetAuthorizationsRequest {},
        )
        .await
    }

    pub async fn account_reset_authorization(&self, hash: i64) -> Result<bool> {
        let response: protocol::AccountResetAuthorizationResponse = self
            .send_uk_request_with_response(
                UK_METHOD_ACCOUNT_RESETAUTHORIZATION,
                protocol::AccountResetAuthorizationRequest { hash },
            )
            .await?;
        Ok(response.result)
    }

    pub async fn account_get_password(&self) -> Result<protocol::AccountGetPasswordResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_GETPASSWORD,
            protocol::AccountGetPasswordRequest {},
        )
        .await
    }

    pub async fn account_get_password_settings(
        &self,
        request: protocol::AccountGetPasswordSettingsRequest,
    ) -> Result<protocol::AccountGetPasswordSettingsResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_GETPASSWORDSETTINGS, request)
            .await
    }

    pub async fn account_register_device(
        &self,
        request: protocol::AccountRegisterDeviceRequest,
    ) -> Result<protocol::AccountRegisterDeviceResponse> {
        if request.token_type < 0 {
            return Err(SdkError::InternalError(
                "account.registerDevice token_type cannot be negative".into(),
            ));
        }
        if request.token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "account.registerDevice token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_REGISTERDEVICE, request)
            .await
    }

    /// Removes one token or all bindings for the current authenticated device.
    pub async fn account_unregister_device(
        &self,
        request: protocol::AccountUnregisterDeviceRequest,
    ) -> Result<protocol::AccountUnregisterDeviceResponse> {
        if request.token_type < 0 {
            return Err(SdkError::InternalError(
                "account.unregisterDevice token_type cannot be negative".into(),
            ));
        }
        if !request.unregister_current_device && request.token.trim().is_empty() {
            return Err(SdkError::InternalError(
                "account.unregisterDevice token cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_UNREGISTERDEVICE, request)
            .await
    }

    pub async fn account_report_peer(
        &self,
        request: protocol::AccountReportPeerRequest,
    ) -> Result<protocol::AccountReportPeerResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "account.reportPeer peer is required".into(),
            ));
        }
        if request.reason.is_none() {
            return Err(SdkError::InternalError(
                "account.reportPeer reason is required".into(),
            ));
        }
        if request.message.trim().is_empty() {
            return Err(SdkError::InternalError(
                "account.reportPeer message cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_REPORTPEER, request)
            .await
    }

    pub async fn account_report_profile_photo(
        &self,
        request: protocol::AccountReportProfilePhotoRequest,
    ) -> Result<protocol::AccountReportProfilePhotoResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "account.reportProfilePhoto peer is required".into(),
            ));
        }
        if request.photo_id.is_none() {
            return Err(SdkError::InternalError(
                "account.reportProfilePhoto photo_id is required".into(),
            ));
        }
        if request.reason.is_none() {
            return Err(SdkError::InternalError(
                "account.reportProfilePhoto reason is required".into(),
            ));
        }
        if request.message.trim().is_empty() {
            return Err(SdkError::InternalError(
                "account.reportProfilePhoto message cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_REPORTPROFILEPHOTO, request)
            .await
    }

    pub async fn account_cancel_password_email(
        &self,
    ) -> Result<protocol::AccountCancelPasswordEmailResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_CANCELPASSWORDEMAIL,
            protocol::AccountCancelPasswordEmailRequest {},
        )
        .await
    }

    pub async fn account_get_notify_exceptions(
        &self,
        request: protocol::AccountGetNotifyExceptionsRequest,
    ) -> Result<protocol::AccountGetNotifyExceptionsResponse> {
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_GETNOTIFYEXCEPTIONS, request)
            .await
    }

    pub async fn account_reset_password(&self) -> Result<protocol::AccountResetPasswordResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_RESETPASSWORD,
            protocol::AccountResetPasswordRequest {},
        )
        .await
    }

    pub async fn account_decline_password_reset(
        &self,
    ) -> Result<protocol::AccountDeclinePasswordResetResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_ACCOUNT_DECLINEPASSWORDRESET,
            protocol::AccountDeclinePasswordResetRequest {},
        )
        .await
    }

    pub async fn account_set_authorization_ttl(
        &self,
        request: protocol::AccountSetAuthorizationTtlRequest,
    ) -> Result<protocol::AccountSetAuthorizationTtlResponse> {
        if !(1..=MAX_AUTHORIZATION_TTL_DAYS).contains(&request.authorization_ttl_days) {
            return Err(SdkError::InternalError(
                format!(
                    "account.setAuthorizationTTL authorization_ttl_days must be in 1..={MAX_AUTHORIZATION_TTL_DAYS}"
                ),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_SETAUTHORIZATIONTTL, request)
            .await
    }

    pub async fn account_change_authorization_settings(
        &self,
        request: protocol::AccountChangeAuthorizationSettingsRequest,
    ) -> Result<protocol::AccountChangeAuthorizationSettingsResponse> {
        if request.hash == 0 {
            return Err(SdkError::InternalError(
                "account.changeAuthorizationSettings hash cannot be zero".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_CHANGEAUTHORIZATIONSETTINGS, request)
            .await
    }

    pub async fn account_invalidate_sign_in_codes(
        &self,
        request: protocol::AccountInvalidateSignInCodesRequest,
    ) -> Result<protocol::AccountInvalidateSignInCodesResponse> {
        if request.codes.is_empty() || request.codes.iter().any(|code| code.trim().is_empty()) {
            return Err(SdkError::InternalError(
                "account.invalidateSignInCodes codes cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_ACCOUNT_INVALIDATESIGNINCODES, request)
            .await
    }

    pub async fn account_update_password_settings(
        &self,
        request: protocol::AccountUpdatePasswordSettingsRequest,
    ) -> Result<bool> {
        let response: protocol::AccountUpdatePasswordSettingsResponse = self
            .send_uk_request_with_response(UK_METHOD_ACCOUNT_UPDATEPASSWORDSETTINGS, request)
            .await?;
        Ok(response.result)
    }

    pub async fn photos_update_profile_photo(
        &self,
        request: protocol::PhotosUpdateProfilePhotoRequest,
    ) -> Result<protocol::PhotosUpdateProfilePhotoResponse> {
        self.send_uk_request_with_response(UK_METHOD_PHOTOS_UPDATEPROFILEPHOTO, request)
            .await
    }

    pub async fn photos_upload_profile_photo(
        &self,
        request: protocol::PhotosUploadProfilePhotoRequest,
    ) -> Result<protocol::PhotosUploadProfilePhotoResponse> {
        self.send_uk_request_with_response(UK_METHOD_PHOTOS_UPLOADPROFILEPHOTO, request)
            .await
    }

    pub async fn photos_upload_contact_profile_photo(
        &self,
        request: protocol::PhotosUploadContactProfilePhotoRequest,
    ) -> Result<protocol::PhotosUploadContactProfilePhotoResponse> {
        self.send_uk_request_with_response(UK_METHOD_PHOTOS_UPLOADCONTACTPROFILEPHOTO, request)
            .await
    }

    pub async fn photos_delete_photos(
        &self,
        request: protocol::PhotosDeletePhotosRequest,
    ) -> Result<protocol::PhotosDeletePhotosResponse> {
        self.send_uk_request_with_response(UK_METHOD_PHOTOS_DELETEPHOTOS, request)
            .await
    }

    pub async fn photos_get_user_photos(
        &self,
        request: protocol::PhotosGetUserPhotosRequest,
    ) -> Result<protocol::PhotosGetUserPhotosResponse> {
        self.send_uk_request_with_response(UK_METHOD_PHOTOS_GETUSERPHOTOS, request)
            .await
    }

    pub async fn bots_answer_webhook_json_query(
        &self,
        request: protocol::BotsAnswerWebhookJsonQueryRequest,
    ) -> Result<protocol::BotsAnswerWebhookJsonQueryResponse> {
        if request.query_id <= 0 {
            return Err(SdkError::InternalError(
                "bots.answerWebhookJSONQuery query_id must be positive".into(),
            ));
        }
        if request.data.is_none() {
            return Err(SdkError::InternalError(
                "bots.answerWebhookJSONQuery data is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_ANSWERWEBHOOKJSONQUERY, request)
            .await
    }

    pub async fn bots_set_bot_commands(
        &self,
        request: protocol::BotsSetBotCommandsRequest,
    ) -> Result<protocol::BotsSetBotCommandsResponse> {
        if request.scope.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotCommands scope is required".into(),
            ));
        }
        if request.commands.is_empty() {
            return Err(SdkError::InternalError(
                "bots.setBotCommands commands cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_SETBOTCOMMANDS, request)
            .await
    }

    pub async fn bots_reset_bot_commands(
        &self,
        request: protocol::BotsResetBotCommandsRequest,
    ) -> Result<protocol::BotsResetBotCommandsResponse> {
        if request.scope.is_none() {
            return Err(SdkError::InternalError(
                "bots.resetBotCommands scope is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_RESETBOTCOMMANDS, request)
            .await
    }

    pub async fn bots_set_bot_menu_button(
        &self,
        request: protocol::BotsSetBotMenuButtonRequest,
    ) -> Result<protocol::BotsSetBotMenuButtonResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotMenuButton user_id is required".into(),
            ));
        }
        if request.button.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotMenuButton button is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_SETBOTMENUBUTTON, request)
            .await
    }

    pub async fn bots_get_bot_menu_button(
        &self,
        request: protocol::BotsGetBotMenuButtonRequest,
    ) -> Result<protocol::BotsGetBotMenuButtonResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "bots.getBotMenuButton user_id is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETBOTMENUBUTTON, request)
            .await
    }

    pub async fn bots_set_bot_broadcast_default_admin_rights(
        &self,
        request: protocol::BotsSetBotBroadcastDefaultAdminRightsRequest,
    ) -> Result<protocol::BotsSetBotBroadcastDefaultAdminRightsResponse> {
        if request.admin_rights.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotBroadcastDefaultAdminRights admin_rights is required".into(),
            ));
        }
        self.send_uk_request_with_response(
            UK_METHOD_BOTS_SETBOTBROADCASTDEFAULTADMINRIGHTS,
            request,
        )
        .await
    }

    pub async fn bots_set_bot_group_default_admin_rights(
        &self,
        request: protocol::BotsSetBotGroupDefaultAdminRightsRequest,
    ) -> Result<protocol::BotsSetBotGroupDefaultAdminRightsResponse> {
        if request.admin_rights.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotGroupDefaultAdminRights admin_rights is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_SETBOTGROUPDEFAULTADMINRIGHTS, request)
            .await
    }

    pub async fn bots_set_bot_info(
        &self,
        request: protocol::BotsSetBotInfoRequest,
    ) -> Result<protocol::BotsSetBotInfoResponse> {
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.setBotInfo lang_code cannot be empty".into(),
            ));
        }
        if request.name.is_none() && request.about.is_none() && request.description.is_none() {
            return Err(SdkError::InternalError(
                "bots.setBotInfo name/about/description cannot all be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_SETBOTINFO, request)
            .await
    }

    pub async fn bots_get_bot_info(
        &self,
        request: protocol::BotsGetBotInfoRequest,
    ) -> Result<protocol::BotsGetBotInfoResponse> {
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.getBotInfo lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETBOTINFO, request)
            .await
    }

    pub async fn bots_reorder_usernames(
        &self,
        request: protocol::BotsReorderUsernamesRequest,
    ) -> Result<protocol::BotsReorderUsernamesResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.reorderUsernames bot is required".into(),
            ));
        }
        if request.order.is_empty()
            || request
                .order
                .iter()
                .any(|username| username.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "bots.reorderUsernames order cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_REORDERUSERNAMES, request)
            .await
    }

    pub async fn bots_toggle_username(
        &self,
        request: protocol::BotsToggleUsernameRequest,
    ) -> Result<protocol::BotsToggleUsernameResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.toggleUsername bot is required".into(),
            ));
        }
        if request.username.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.toggleUsername username cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_TOGGLEUSERNAME, request)
            .await
    }

    pub async fn bots_can_send_message(
        &self,
        request: protocol::BotsCanSendMessageRequest,
    ) -> Result<protocol::BotsCanSendMessageResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.canSendMessage bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_CANSENDMESSAGE, request)
            .await
    }

    pub async fn bots_allow_send_message(
        &self,
        request: protocol::BotsAllowSendMessageRequest,
    ) -> Result<protocol::BotsAllowSendMessageResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.allowSendMessage bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_ALLOWSENDMESSAGE, request)
            .await
    }

    pub async fn bots_invoke_web_view_custom_method(
        &self,
        request: protocol::BotsInvokeWebViewCustomMethodRequest,
    ) -> Result<protocol::BotsInvokeWebViewCustomMethodResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.invokeWebViewCustomMethod bot is required".into(),
            ));
        }
        if request.custom_method.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.invokeWebViewCustomMethod custom_method cannot be empty".into(),
            ));
        }
        if request.params.is_none() {
            return Err(SdkError::InternalError(
                "bots.invokeWebViewCustomMethod params is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_INVOKEWEBVIEWCUSTOMMETHOD, request)
            .await
    }

    pub async fn bots_get_popular_app_bots(
        &self,
        request: protocol::BotsGetPopularAppBotsRequest,
    ) -> Result<protocol::BotsGetPopularAppBotsResponse> {
        if request.limit <= 0 {
            return Err(SdkError::InternalError(
                "bots.getPopularAppBots limit must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETPOPULARAPPBOTS, request)
            .await
    }

    pub async fn bots_check_download_file_params(
        &self,
        request: protocol::BotsCheckDownloadFileParamsRequest,
    ) -> Result<protocol::BotsCheckDownloadFileParamsResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.checkDownloadFileParams bot is required".into(),
            ));
        }
        if request.file_name.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.checkDownloadFileParams file_name cannot be empty".into(),
            ));
        }
        if request.url.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.checkDownloadFileParams url cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_CHECKDOWNLOADFILEPARAMS, request)
            .await
    }

    pub async fn bots_get_admined_bots(&self) -> Result<protocol::BotsGetAdminedBotsResponse> {
        self.send_uk_request_with_response(
            UK_METHOD_BOTS_GETADMINEDBOTS,
            protocol::BotsGetAdminedBotsRequest {},
        )
        .await
    }

    pub async fn bots_get_bot_recommendations(
        &self,
        request: protocol::BotsGetBotRecommendationsRequest,
    ) -> Result<protocol::BotsGetBotRecommendationsResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.getBotRecommendations bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETBOTRECOMMENDATIONS, request)
            .await
    }

    pub async fn bots_add_preview_media(
        &self,
        request: protocol::BotsAddPreviewMediaRequest,
    ) -> Result<protocol::BotsAddPreviewMediaResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.addPreviewMedia bot is required".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.addPreviewMedia lang_code cannot be empty".into(),
            ));
        }
        if request.media.is_none() {
            return Err(SdkError::InternalError(
                "bots.addPreviewMedia media is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_ADDPREVIEWMEDIA, request)
            .await
    }

    pub async fn bots_edit_preview_media(
        &self,
        request: protocol::BotsEditPreviewMediaRequest,
    ) -> Result<protocol::BotsEditPreviewMediaResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.editPreviewMedia bot is required".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.editPreviewMedia lang_code cannot be empty".into(),
            ));
        }
        if request.media.is_none() {
            return Err(SdkError::InternalError(
                "bots.editPreviewMedia media is required".into(),
            ));
        }
        if request.new_media.is_none() {
            return Err(SdkError::InternalError(
                "bots.editPreviewMedia new_media is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_EDITPREVIEWMEDIA, request)
            .await
    }

    pub async fn bots_delete_preview_media(
        &self,
        request: protocol::BotsDeletePreviewMediaRequest,
    ) -> Result<protocol::BotsDeletePreviewMediaResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.deletePreviewMedia bot is required".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.deletePreviewMedia lang_code cannot be empty".into(),
            ));
        }
        if request.media.is_empty() {
            return Err(SdkError::InternalError(
                "bots.deletePreviewMedia media cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_DELETEPREVIEWMEDIA, request)
            .await
    }

    pub async fn bots_reorder_preview_medias(
        &self,
        request: protocol::BotsReorderPreviewMediasRequest,
    ) -> Result<protocol::BotsReorderPreviewMediasResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.reorderPreviewMedias bot is required".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.reorderPreviewMedias lang_code cannot be empty".into(),
            ));
        }
        if request.order.is_empty() {
            return Err(SdkError::InternalError(
                "bots.reorderPreviewMedias order cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_REORDERPREVIEWMEDIAS, request)
            .await
    }

    pub async fn bots_get_preview_info(
        &self,
        request: protocol::BotsGetPreviewInfoRequest,
    ) -> Result<protocol::BotsGetPreviewInfoResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.getPreviewInfo bot is required".into(),
            ));
        }
        if request.lang_code.trim().is_empty() {
            return Err(SdkError::InternalError(
                "bots.getPreviewInfo lang_code cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETPREVIEWINFO, request)
            .await
    }

    pub async fn bots_get_preview_medias(
        &self,
        request: protocol::BotsGetPreviewMediasRequest,
    ) -> Result<protocol::BotsGetPreviewMediasResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.getPreviewMedias bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_GETPREVIEWMEDIAS, request)
            .await
    }

    pub async fn bots_update_user_emoji_status(
        &self,
        request: protocol::BotsUpdateUserEmojiStatusRequest,
    ) -> Result<protocol::BotsUpdateUserEmojiStatusResponse> {
        if request.user_id.is_none() {
            return Err(SdkError::InternalError(
                "bots.updateUserEmojiStatus user_id is required".into(),
            ));
        }
        if request.emoji_status.is_none() {
            return Err(SdkError::InternalError(
                "bots.updateUserEmojiStatus emoji_status is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_UPDATEUSEREMOJISTATUS, request)
            .await
    }

    pub async fn bots_toggle_user_emoji_status_permission(
        &self,
        request: protocol::BotsToggleUserEmojiStatusPermissionRequest,
    ) -> Result<protocol::BotsToggleUserEmojiStatusPermissionResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.toggleUserEmojiStatusPermission bot is required".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_TOGGLEUSEREMOJISTATUSPERMISSION, request)
            .await
    }

    pub async fn bots_update_star_ref_program(
        &self,
        request: protocol::BotsUpdateStarRefProgramRequest,
    ) -> Result<protocol::BotsUpdateStarRefProgramResponse> {
        if request.bot.is_none() {
            return Err(SdkError::InternalError(
                "bots.updateStarRefProgram bot is required".into(),
            ));
        }
        if request.commission_permille <= 0 {
            return Err(SdkError::InternalError(
                "bots.updateStarRefProgram commission_permille must be positive".into(),
            ));
        }
        if request
            .duration_months
            .is_some_and(|duration_months| duration_months <= 0)
        {
            return Err(SdkError::InternalError(
                "bots.updateStarRefProgram duration_months must be positive".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_UPDATESTARREFPROGRAM, request)
            .await
    }

    pub async fn bots_set_custom_verification(
        &self,
        request: protocol::BotsSetCustomVerificationRequest,
    ) -> Result<protocol::BotsSetCustomVerificationResponse> {
        if request.peer.is_none() {
            return Err(SdkError::InternalError(
                "bots.setCustomVerification peer is required".into(),
            ));
        }
        if request
            .custom_description
            .as_deref()
            .is_some_and(|custom_description| custom_description.trim().is_empty())
        {
            return Err(SdkError::InternalError(
                "bots.setCustomVerification custom_description cannot be empty".into(),
            ));
        }
        self.send_uk_request_with_response(UK_METHOD_BOTS_SETCUSTOMVERIFICATION, request)
            .await
    }

    pub async fn send_assistant_command(
        &self,
        command: impl Into<String>,
        options: AssistantCommandOptions,
    ) -> Result<AssistantCommandResponse> {
        let command = normalize_bot_command(command.into())?;
        let payload = serde_json::json!({
            "command": command,
            "argument": normalize_optional_string(options.argument),
            "limit": options.limit,
        });
        let request = BotsSendCustomRequestRequest {
            custom_method: "assistant.command".to_string(),
            params: Some(data_json_value(payload.to_string())),
        };
        let response: BotsSendCustomRequestResponse = self
            .send_uk_request_with_response(UK_METHOD_BOTS_SENDCUSTOMREQUEST, request)
            .await?;
        decode_assistant_response_data_json(response.result)
    }

    pub async fn get_bot_commands(&self) -> Result<Vec<BotCommandInfo>> {
        let request = BotsGetBotCommandsRequest {
            scope: Some(BotCommandScope {
                kind: Some(bot_command_scope::Kind::BotCommandScopeDefault(
                    BotCommandScopeDefaultCtor {},
                )),
            }),
            lang_code: "zh-CN".to_string(),
        };
        let response: BotsGetBotCommandsResponse = self
            .send_uk_request_with_response(UK_METHOD_BOTS_GETBOTCOMMANDS, request)
            .await?;
        Ok(response
            .result
            .into_iter()
            .filter_map(decode_bot_command_info)
            .collect())
    }
}

fn normalize_bot_command(raw: String) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Err(SdkError::InternalError("command cannot be empty".into()));
    }
    if trimmed.starts_with('/') {
        Ok(trimmed)
    } else {
        Ok(format!("/{}", trimmed))
    }
}

fn data_json_value(raw: String) -> DataJson {
    DataJson {
        kind: Some(data_json::Kind::DataJson(DataJsonCtor { data: raw })),
    }
}

fn decode_assistant_response_data_json(data: Option<DataJson>) -> Result<AssistantCommandResponse> {
    let raw = data
        .and_then(|value| value.kind)
        .map(|kind| match kind {
            data_json::Kind::DataJson(inner) => inner.data,
        })
        .ok_or_else(|| SdkError::Serialization("missing bots.sendCustomRequest result".into()))?;

    serde_json::from_str::<AssistantCommandResponse>(&raw).map_err(|_| {
        const CONTEXT: &str = "failed to parse assistant response payload";
        SdkError::Serialization(CONTEXT.into()).with_debug_context(CONTEXT)
    })
}

fn decode_bot_command_info(raw: BotCommand) -> Option<BotCommandInfo> {
    let command = raw.kind.and_then(|kind| match kind {
        bot_command::Kind::BotCommand(BotCommandCtor {
            command,
            description,
        }) => {
            let normalized = command.trim();
            if normalized.is_empty() {
                None
            } else {
                Some(BotCommandInfo {
                    command: normalized.to_string(),
                    description,
                })
            }
        }
    })?;
    Some(command)
}

#[cfg(test)]
mod account_session_cdn_token_tests {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use im_protocol::protocol::{
        UploadGetCdnFileHashesRequest, UploadGetCdnFileRequest, UploadReuploadCdnFileRequest,
    };

    #[test]
    fn normalize_cdn_file_token_accepts_plain_file_id() {
        let token = normalize_cdn_file_token("upload.getCdnFile", b"file_plain_123")
            .expect("plain token should normalize");
        let decoded = URL_SAFE_NO_PAD
            .decode(&token)
            .expect("normalized token should be base64url");
        assert_eq!(decoded, b"file_plain_123");
    }

    #[test]
    fn normalize_cdn_file_token_accepts_download_url() {
        let token = normalize_cdn_file_token(
            "upload.getCdnFile",
            b"https://example.com/api/fs/download/file_from_url?x=1",
        )
        .expect("url token should normalize");
        let decoded = URL_SAFE_NO_PAD
            .decode(&token)
            .expect("normalized token should be base64url");
        assert_eq!(decoded, b"file_from_url");
    }

    #[tokio::test]
    async fn upload_get_cdn_file_rejects_non_utf8_token() {
        let session = AccountSession::new(1001);
        let err =
            session.upload_get_cdn_file(UploadGetCdnFileRequest {
                file_token: vec![0xff, 0xfe, 0xfd],
                offset: 0,
                limit: 128,
            })
        .await
            .expect_err("non-utf8 token should fail");
        let message = format!("{}", err);
        assert!(message.contains("file_token must be UTF-8/base64 text"));
    }

    #[tokio::test]
    async fn upload_reupload_cdn_file_validates_request_token() {
        let session = AccountSession::new(1001);
        let err = session.upload_reupload_cdn_file(
            UploadReuploadCdnFileRequest {
                file_token: b"file_1".to_vec(),
                request_token: Vec::new(),
            },
        )
        .await
        .expect_err("empty request_token should fail");
        let message = format!("{}", err);
        assert!(message.contains("request_token cannot be empty"));
    }

    #[tokio::test]
    async fn upload_get_cdn_file_hashes_rejects_empty_token() {
        let session = AccountSession::new(1001);
        let err = session.upload_get_cdn_file_hashes(
            UploadGetCdnFileHashesRequest {
                file_token: Vec::new(),
                offset: 0,
            },
        )
        .await
        .expect_err("empty token should fail");
        let message = format!("{}", err);
        assert!(message.contains("file_token cannot be empty"));
    }

    #[tokio::test]
    async fn upload_get_cdn_file_rejects_negative_offset() {
        let session = AccountSession::new(1001);
        let err =
            session.upload_get_cdn_file(UploadGetCdnFileRequest {
                file_token: b"file_1".to_vec(),
                offset: -1,
                limit: 128,
            })
        .await
            .expect_err("negative offset should fail");
        let message = format!("{}", err);
        assert!(message.contains("offset cannot be negative"));
    }

    #[tokio::test]
    async fn upload_get_cdn_file_hashes_rejects_negative_offset() {
        let session = AccountSession::new(1001);
        let err = session.upload_get_cdn_file_hashes(
            UploadGetCdnFileHashesRequest {
                file_token: b"file_1".to_vec(),
                offset: -1,
            },
        )
        .await
        .expect_err("negative offset should fail");
        let message = format!("{}", err);
        assert!(message.contains("offset cannot be negative"));
    }

    #[tokio::test]
    async fn should_validate_authorization_ttl_with_server_bounds_before_transport() {
        let session = AccountSession::new(1001);

        for ttl in [1, 3650] {
            let error = session.account_set_authorization_ttl(
                protocol::AccountSetAuthorizationTtlRequest {
                    authorization_ttl_days: ttl,
                },
            )
        .await
            .expect_err("the local transport cannot await a response");
            assert!(format!("{error}").contains("transport does not support"));
        }

        for ttl in [0, 3651] {
            let error = session.account_set_authorization_ttl(
                protocol::AccountSetAuthorizationTtlRequest {
                    authorization_ttl_days: ttl,
                },
            )
        .await
            .expect_err("out-of-range authorization TTL must fail before transport");
            assert!(format!("{error}").contains("must be in 1..=3650"));
        }
    }
}
