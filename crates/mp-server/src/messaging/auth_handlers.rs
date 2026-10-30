//! Auth RPC handlers
//!
//! 为 `API_AUTH_*` 提供网关 handler，实现注册、登录、登出、刷新令牌与设备校验。

use std::collections::{hash_map::DefaultHasher, HashMap};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    auth_authorization, auth_code_type, auth_login_token, auth_passkey_login_options,
    auth_sent_code, auth_sent_code_type, authorization, data_json, input_passkey_credential,
    input_passkey_response, user, AccountSetAuthorizationTtlRequest,
    AccountSetAuthorizationTtlResponse, ApiMethodId, AuthAcceptLoginTokenRequest,
    AuthAcceptLoginTokenResponse, AuthAuthorization, AuthAuthorizationCtor,
    AuthAuthorizationSignUpRequiredCtor, AuthBindTempAuthKeyRequest, AuthBindTempAuthKeyResponse,
    AuthCancelCodeRequest, AuthCancelCodeResponse, AuthCheckPaidAuthRequest,
    AuthCheckPaidAuthResponse, AuthCheckPasswordRequest, AuthCheckRecoveryPasswordRequest,
    AuthCheckRecoveryPasswordResponse, AuthCodeType, AuthCodeTypeSmsCtor,
    AuthDropTempAuthKeysRequest, AuthDropTempAuthKeysResponse, AuthExportAuthorizationRequest,
    AuthExportLoginTokenRequest, AuthExportLoginTokenResponse, AuthFinishPasskeyLoginRequest,
    AuthFinishPasskeyLoginResponse, AuthImportAuthorizationRequest,
    AuthImportBotAuthorizationRequest, AuthImportBotAuthorizationResponse,
    AuthImportLoginTokenRequest, AuthImportLoginTokenResponse,
    AuthImportWebTokenAuthorizationRequest, AuthImportWebTokenAuthorizationResponse,
    AuthInitPasskeyLoginRequest, AuthInitPasskeyLoginResponse, AuthLoginToken, AuthLoginTokenCtor,
    AuthLoginTokenSuccessCtor, AuthPasskeyLoginOptions, AuthPasskeyLoginOptionsCtor,
    AuthRecoverPasswordRequest, AuthReportMissingCodeRequest, AuthReportMissingCodeResponse,
    AuthRequestFirebaseSmsRequest, AuthRequestFirebaseSmsResponse,
    AuthRequestPasswordRecoveryRequest, AuthResendCodeRequest, AuthResendCodeResponse,
    AuthResetAuthorizationsRequest, AuthResetLoginEmailRequest, AuthResetLoginEmailResponse,
    AuthSendCodeRequest, AuthSendCodeResponse, AuthSentCode, AuthSentCodeCtor, AuthSentCodeType,
    AuthSentCodeTypeSmsCtor, AuthSignInRequest, AuthSignInResponse, AuthSignUpRequest,
    AuthSignUpResponse, Authorization, AuthorizationCtor, DataJson, DataJsonCtor,
    InputPasskeyCredentialPublicKeyCtor, InputPasskeyResponseLoginCtor,
    LoginRequest as ProtocolLoginRequest, LoginResponse as ProtocolLoginResponse,
    RefreshTokenRequest as ProtocolRefreshTokenRequest,
    RefreshTokenResponse as ProtocolRefreshTokenResponse,
    RegisterRequest as ProtocolRegisterRequest, RegisterResponse as ProtocolRegisterResponse, User,
    UserCtor, VerifyDeviceRequest, VerifyDeviceResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::{rpc::RpcHandler, MessageServer};
use prost::Message;
use uuid::Uuid;

use crate::errors::ErrorCode;
use crate::messaging::connection_manager::ConnectionManager;
use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::messaging::protocol_id_allocator::ProtocolIdAllocator;
use crate::messaging::protocol_storage::SharedServerStorage;
use crate::messaging::tenant_app_scope::require_tenant_app_scope;
use crate::models::LoginRequest as ModelLoginRequest;
use crate::repository::{
    AuthSessionScope, AuthorizationPolicyScope, NewUserEntity, RepositoryError,
    TenantAppMappingRepository, UserRepository,
};
use crate::services::{account_security::AccountSecurityService, AuthService};

fn default_tenant_id() -> Uuid {
    Uuid::parse_str("00000000-0000-0000-0000-000000000001")
        .expect("default tenant uuid must be valid")
}

fn account_security_dependencies_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} account security dependencies are not implemented"),
    }
}

fn generate_business_user_id() -> i64 {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0);
    let entropy = (Uuid::new_v4().as_u128() & 0xffff) as i64;
    ts.saturating_mul(100_000).saturating_add(entropy).max(1)
}

#[derive(Debug, Clone)]
struct PendingPhoneCode {
    phone_number: String,
    phone_code: String,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct PendingPasskeyChallenge {
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct PendingLoginToken {
    protocol_user_id: i64,
    api_id: i32,
    expires_at: Instant,
}

fn pending_phone_codes() -> &'static Mutex<HashMap<String, PendingPhoneCode>> {
    static STORE: OnceLock<Mutex<HashMap<String, PendingPhoneCode>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pending_passkey_challenges() -> &'static Mutex<HashMap<String, PendingPasskeyChallenge>> {
    static STORE: OnceLock<Mutex<HashMap<String, PendingPasskeyChallenge>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pending_login_tokens() -> &'static Mutex<HashMap<String, PendingLoginToken>> {
    static STORE: OnceLock<Mutex<HashMap<String, PendingLoginToken>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_phone_number(value: &str) -> ProtocolResult<String> {
    let normalized = value.trim();
    if normalized.len() < 5 || normalized.len() > 20 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PHONE_NUMBER_INVALID".to_string(),
        });
    }
    if !normalized
        .chars()
        .enumerate()
        .all(|(index, ch)| ch.is_ascii_digit() || (index == 0 && ch == '+'))
    {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PHONE_NUMBER_INVALID".to_string(),
        });
    }
    Ok(normalized.to_string())
}

fn derive_phone_username(phone_number: &str) -> String {
    let mut digits: String = phone_number
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        digits = Uuid::new_v4().simple().to_string();
    }
    let suffix: String = digits
        .chars()
        .rev()
        .take(30)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("u{suffix}")
}

fn generate_phone_code() -> String {
    let value = (Uuid::new_v4().as_u128() % 1_000_000) as u32;
    format!("{value:06}")
}

fn generate_phone_code_hash() -> String {
    format!("pch_{}", Uuid::new_v4().simple())
}

fn build_auth_sent_code(phone_code_hash: String, timeout_secs: i32) -> AuthSentCode {
    AuthSentCode {
        kind: Some(auth_sent_code::Kind::AuthSentCode(AuthSentCodeCtor {
            r#type: Some(AuthSentCodeType {
                kind: Some(auth_sent_code_type::Kind::AuthSentCodeTypeSms(
                    AuthSentCodeTypeSmsCtor { length: 6 },
                )),
            }),
            phone_code_hash,
            next_type: Some(AuthCodeType {
                kind: Some(auth_code_type::Kind::AuthCodeTypeSms(
                    AuthCodeTypeSmsCtor {},
                )),
            }),
            timeout: Some(timeout_secs),
        })),
    }
}

fn resolve_signup_username(
    user_repo: &Arc<dyn UserRepository>,
    tenant_id: Uuid,
    first_name: &str,
    last_name: &str,
    phone_number: &str,
) -> ProtocolResult<String> {
    let mut seed = format!("{first_name}_{last_name}")
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if seed.is_empty() {
        seed = derive_phone_username(phone_number);
    }
    if !seed
        .chars()
        .next()
        .map(|ch| ch.is_ascii_alphabetic())
        .unwrap_or(false)
    {
        seed = format!("u_{seed}");
    }
    if seed.len() > 24 {
        seed = seed.chars().take(24).collect();
    }
    if seed.len() < 3 {
        seed = derive_phone_username(phone_number);
    }

    if !block_on_repo(user_repo.username_exists(tenant_id, &seed))? {
        return Ok(seed);
    }

    for index in 1..=999 {
        let suffix = format!("{index}");
        let max_base_len = 32usize.saturating_sub(suffix.len());
        let mut candidate: String = seed.chars().take(max_base_len).collect();
        candidate.push_str(&suffix);
        if !block_on_repo(user_repo.username_exists(tenant_id, &candidate))? {
            return Ok(candidate);
        }
    }

    Err(ProtocolError::InternalError(
        "unable to allocate unique username".to_string(),
    ))
}

fn resolve_signup_email(
    user_repo: &Arc<dyn UserRepository>,
    tenant_id: Uuid,
    username: &str,
) -> ProtocolResult<String> {
    let mut candidate = format!("{username}@im.local");
    if !block_on_repo(user_repo.email_exists(tenant_id, &candidate))? {
        return Ok(candidate);
    }

    for index in 1..=999 {
        candidate = format!("{username}+{index}@im.local");
        if !block_on_repo(user_repo.email_exists(tenant_id, &candidate))? {
            return Ok(candidate);
        }
    }

    Err(ProtocolError::InternalError(
        "unable to allocate unique email".to_string(),
    ))
}

fn normalize_required(field: &str, value: &str) -> ProtocolResult<String> {
    let normalized = value.trim();
    if normalized.is_empty() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: format!("{field} must not be empty"),
        });
    }
    Ok(normalized.to_string())
}

fn map_repository_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

fn map_authorization_policy_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        RepositoryError::Connection(message)
        | RepositoryError::Query(message)
        | RepositoryError::Configuration(message)
        | RepositoryError::Serialization(message)
        | RepositoryError::Internal(message) => ProtocolError::RpcError { code: 503, message },
    }
}

fn map_error_code(err: ErrorCode) -> ProtocolError {
    match err {
        ErrorCode::AuthFailed => ProtocolError::RpcError {
            code: 401,
            message: "AUTH_FAILED".to_string(),
        },
        ErrorCode::TokenExpired => ProtocolError::RpcError {
            code: 401,
            message: "TOKEN_EXPIRED".to_string(),
        },
        ErrorCode::TokenInvalid => ProtocolError::RpcError {
            code: 401,
            message: "TOKEN_INVALID".to_string(),
        },
        ErrorCode::UserDisabled => ProtocolError::RpcError {
            code: 403,
            message: "USER_DISABLED".to_string(),
        },
        ErrorCode::UserExists => ProtocolError::RpcError {
            code: 409,
            message: "USER_EXISTS".to_string(),
        },
        ErrorCode::ServiceUnavailable => ProtocolError::RpcError {
            code: 503,
            message: "SERVICE_UNAVAILABLE".to_string(),
        },
        ErrorCode::InvalidParams
        | ErrorCode::PasswordMismatch
        | ErrorCode::PasswordWrong
        | ErrorCode::UsernameRequired
        | ErrorCode::UsernameTooShort
        | ErrorCode::UsernameTooLong
        | ErrorCode::PasswordRequired
        | ErrorCode::PasswordTooShort
        | ErrorCode::EmailRequired
        | ErrorCode::EmailInvalid => ProtocolError::RpcError {
            code: 400,
            message: "INVALID_PARAMS".to_string(),
        },
        _ => ProtocolError::InternalError(format!("auth error: {err:?}")),
    }
}

/// Convert only the gateway-verified RPC identity into a durable auth scope.
/// Missing or malformed fields fail closed instead of falling back to defaults.
pub(crate) fn auth_session_scope_from_context(
    context: &RpcContext,
) -> ProtocolResult<AuthSessionScope> {
    let tenant_id = context
        .tenant_id()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_TENANT_REQUIRED".to_string(),
        })?;
    let auth_session_id = context
        .auth_session_id()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_ID_REQUIRED".to_string(),
        })?;
    let app_id = context.app_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "AUTH_SESSION_APP_REQUIRED".to_string(),
    })?;
    let user_id = context.user_id().ok_or_else(|| ProtocolError::RpcError {
        code: 401,
        message: "AUTH_SESSION_USER_REQUIRED".to_string(),
    })?;
    let device_id = context.device_id();
    let protocol_session_id = context.session_id();
    if app_id <= 0 || user_id <= 0 || device_id <= 0 || protocol_session_id <= 0 {
        return Err(ProtocolError::RpcError {
            code: 401,
            message: "AUTH_SESSION_SCOPE_INVALID".to_string(),
        });
    }
    Ok(AuthSessionScope {
        tenant_id,
        app_id,
        user_id,
        device_id,
        protocol_session_id,
        auth_session_id,
    })
}

fn authorization_policy_scope_from_context(
    context: &RpcContext,
) -> ProtocolResult<(AuthorizationPolicyScope, Uuid)> {
    let session_scope = auth_session_scope_from_context(context)?;
    Ok((
        AuthorizationPolicyScope {
            tenant_id: session_scope.tenant_id,
            app_id: session_scope.app_id,
            user_id: session_scope.user_id,
        },
        session_scope.auth_session_id,
    ))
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
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {e}")))?;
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

fn block_on_authorization_policy<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::RpcError {
                code: 503,
                message: format!("authorization policy runtime unavailable: {e}"),
            })?;
        runtime
            .block_on(future)
            .map_err(map_authorization_policy_error)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::RpcError {
                code: 503,
                message: "authorization policy runtime bridge failed".to_string(),
            }),
        }
    } else {
        run()
    }
}

fn block_on_auth<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, ErrorCode>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {e}")))?;
        runtime.block_on(future).map_err(map_error_code)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "auth runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn block_on_protocol<F, T>(future: F) -> ProtocolResult<T>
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
                "protocol runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn split_real_name(real_name: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(name) = real_name.map(str::trim).filter(|value| !value.is_empty()) else {
        return (None, None);
    };
    let mut segments = name.split_whitespace();
    let first = segments.next().map(str::to_string);
    let last_joined = segments.collect::<Vec<_>>().join(" ");
    let last = if last_joined.is_empty() {
        None
    } else {
        Some(last_joined)
    };
    (first, last)
}

fn build_protocol_user(
    protocol_user_id: i64,
    username: Option<&str>,
    real_name: Option<&str>,
    phone: Option<&str>,
) -> User {
    let (first_name, last_name) = split_real_name(real_name);
    User {
        kind: Some(user::Kind::User(UserCtor {
            id: protocol_user_id,
            first_name: first_name.or_else(|| username.map(str::to_string)),
            last_name,
            username: username.map(str::to_string),
            phone: phone.map(str::to_string),
            ..Default::default()
        })),
    }
}

fn build_auth_authorization(user: User) -> AuthAuthorization {
    AuthAuthorization {
        kind: Some(auth_authorization::Kind::AuthAuthorization(
            AuthAuthorizationCtor {
                user: Some(user),
                ..Default::default()
            },
        )),
    }
}

fn build_auth_signup_required() -> AuthAuthorization {
    AuthAuthorization {
        kind: Some(auth_authorization::Kind::AuthAuthorizationSignUpRequired(
            AuthAuthorizationSignUpRequiredCtor {
                terms_of_service: None,
            },
        )),
    }
}

fn data_json_text(raw: &str) -> DataJson {
    DataJson {
        kind: Some(data_json::Kind::DataJson(DataJsonCtor {
            data: raw.to_string(),
        })),
    }
}

fn extract_data_json_text(value: Option<DataJson>, field: &str) -> ProtocolResult<String> {
    value
        .and_then(|raw| raw.kind)
        .and_then(|kind| match kind {
            data_json::Kind::DataJson(inner) => Some(inner.data),
        })
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: format!("{field} is required"),
        })
}

fn extract_passkey_challenge(client_data_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(client_data_json)
        .ok()
        .and_then(|value| {
            value
                .get("challenge")
                .and_then(|raw| raw.as_str())
                .map(str::trim)
                .filter(|raw| !raw.is_empty())
                .map(str::to_string)
        })
}

fn consume_passkey_challenge(challenge: &str) -> ProtocolResult<()> {
    let mut store = pending_passkey_challenges().lock().map_err(|_| {
        ProtocolError::InternalError("passkey challenge store lock poisoned".to_string())
    })?;
    let now = Instant::now();
    store.retain(|_, item| item.expires_at > now);

    if store.remove(challenge).is_none() {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PASSKEY_CHALLENGE_INVALID".to_string(),
        });
    }
    Ok(())
}

fn protocol_user_id_from_handle(handle: &str) -> i64 {
    if let Ok(parsed) = handle.trim().parse::<i64>() {
        if parsed > 0 {
            return parsed;
        }
    }
    let mut hasher = DefaultHasher::new();
    handle.hash(&mut hasher);
    let value = (hasher.finish() as i64) & i64::MAX;
    if value <= 0 {
        1
    } else {
        value
    }
}

fn login_token_store_key(token: &[u8]) -> String {
    token.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Production Account Security adapter for the durable TTL aggregate.
///
/// Registration proves the gateway path only; the remediation checklist still
/// tracks its remaining cluster, observability, recovery, and SDK evidence.
struct AccountSetAuthorizationTtlHandler {
    account_security: Arc<AccountSecurityService>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
}

impl AccountSetAuthorizationTtlHandler {
    fn new(
        account_security: Arc<AccountSecurityService>,
        tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
    ) -> Self {
        Self {
            account_security,
            tenant_app_mappings,
        }
    }
}

impl RpcHandler for AccountSetAuthorizationTtlHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let (scope, actor_session_id) = authorization_policy_scope_from_context(context)?;
        require_tenant_app_scope(context, &*self.tenant_app_mappings).map_err(
            |error| match error {
                ProtocolError::AuthenticationFailed(message)
                    if message == "TENANT_APP_SCOPE_MISMATCH" =>
                {
                    ProtocolError::RpcError { code: 403, message }
                }
                other => other,
            },
        )?;
        let request = AccountSetAuthorizationTtlRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;

        block_on_authorization_policy(self.account_security.set_authorization_ttl(
            scope,
            request.authorization_ttl_days,
            actor_session_id,
        ))?;

        Ok(AccountSetAuthorizationTtlResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAccountSetauthorizationttl as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Register the durable account-security policy mutation handlers.
pub fn register_account_security_handlers(
    registry: &mut MethodRegistry,
    account_security: Arc<AccountSecurityService>,
    tenant_app_mappings: Arc<dyn TenantAppMappingRepository>,
) {
    registry.register_catalogued(
        "auth_handlers",
        MethodMeta {
            method_id: ApiMethodId::ApiAccountSetauthorizationttl as i32,
            name: "account.setAuthorizationTTL".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AccountSetAuthorizationTtlHandler::new(
            account_security,
            tenant_app_mappings,
        )),
    );
}

fn build_account_authorization(protocol_user_id: i64, api_id: i32) -> Authorization {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i32;
    Authorization {
        kind: Some(authorization::Kind::Authorization(AuthorizationCtor {
            current: Some(true),
            official_app: Some(false),
            password_pending: Some(false),
            encrypted_requests_disabled: None,
            call_requests_disabled: None,
            unconfirmed: None,
            hash: protocol_user_id,
            device_model: "im-gateway".to_string(),
            platform: "server".to_string(),
            system_version: "1.0".to_string(),
            api_id,
            app_name: "im-protocol".to_string(),
            app_version: "1.0".to_string(),
            date_created: now,
            date_active: now,
            ip: "127.0.0.1".to_string(),
            country: "ZZ".to_string(),
            region: "Local".to_string(),
        })),
    }
}

fn verify_phone_code_hash(
    phone_number: &str,
    phone_code_hash: &str,
    phone_code: Option<&str>,
    consume: bool,
) -> ProtocolResult<()> {
    let mut store = pending_phone_codes()
        .lock()
        .map_err(|_| ProtocolError::InternalError("phone code store lock poisoned".to_string()))?;
    let now = Instant::now();
    store.retain(|_, item| item.expires_at > now);

    let entry = store
        .get(phone_code_hash)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "PHONE_CODE_HASH_INVALID".to_string(),
        })?;

    if entry.phone_number != phone_number {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PHONE_NUMBER_MISMATCH".to_string(),
        });
    }

    if let Some(expected_code) = phone_code {
        if entry.phone_code != expected_code.trim() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PHONE_CODE_INVALID".to_string(),
            });
        }
    }

    if consume {
        store.remove(phone_code_hash);
    }

    Ok(())
}

fn get_pending_phone_code_timeout(
    phone_number: &str,
    phone_code_hash: &str,
) -> ProtocolResult<i32> {
    let mut store = pending_phone_codes()
        .lock()
        .map_err(|_| ProtocolError::InternalError("phone code store lock poisoned".to_string()))?;
    let now = Instant::now();
    store.retain(|_, item| item.expires_at > now);

    let entry = store
        .get(phone_code_hash)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "PHONE_CODE_HASH_INVALID".to_string(),
        })?;
    if entry.phone_number != phone_number {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PHONE_NUMBER_MISMATCH".to_string(),
        });
    }

    let timeout = entry
        .expires_at
        .saturating_duration_since(now)
        .as_secs()
        .max(1) as i32;
    Ok(timeout)
}

struct AuthExportAuthorizationHandler;

impl AuthExportAuthorizationHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthExportAuthorizationHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthExportAuthorizationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending(
            "auth.exportAuthorization",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthExportauthorization as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthImportAuthorizationHandler;

impl AuthImportAuthorizationHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthImportAuthorizationHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthImportAuthorizationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending(
            "auth.importAuthorization",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthImportauthorization as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthBindTempAuthKeyHandler;

impl AuthBindTempAuthKeyHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthBindTempAuthKeyHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthBindTempAuthKeyRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.perm_auth_key_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PERM_AUTH_KEY_ID_INVALID".to_string(),
            });
        }
        if req.nonce == 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "NONCE_INVALID".to_string(),
            });
        }
        if req.expires_at <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "EXPIRES_AT_INVALID".to_string(),
            });
        }
        if req.encrypted_message.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "ENCRYPTED_MESSAGE_REQUIRED".to_string(),
            });
        }

        Ok(AuthBindTempAuthKeyResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthBindtempauthkey as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthImportBotAuthorizationHandler;

impl AuthImportBotAuthorizationHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthImportBotAuthorizationHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthImportBotAuthorizationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.api_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "API_ID_INVALID".to_string(),
            });
        }
        let _ = normalize_required("api_hash", &req.api_hash)?;
        let token = normalize_required("bot_auth_token", &req.bot_auth_token)?;
        let protocol_user_id = token
            .strip_prefix("bot:")
            .or_else(|| token.strip_prefix("uid:"))
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or_else(|| protocol_user_id_from_handle(&token));

        Ok(AuthImportBotAuthorizationResponse {
            result: Some(build_auth_authorization(build_protocol_user(
                protocol_user_id,
                Some(&format!("bot_{protocol_user_id}")),
                Some("Bot Account"),
                None,
            ))),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthImportbotauthorization as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthExportLoginTokenHandler;

impl AuthExportLoginTokenHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthExportLoginTokenHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthExportLoginTokenRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.api_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "API_ID_INVALID".to_string(),
            });
        }
        let _ = normalize_required("api_hash", &req.api_hash)?;
        let protocol_user_id = context
            .user_id()
            .filter(|value| *value > 0)
            .or_else(|| req.except_ids.iter().copied().find(|value| *value > 0))
            .unwrap_or(1);
        let token = format!(
            "login-token:{}:{}:{}",
            protocol_user_id,
            req.api_id,
            Uuid::new_v4().simple()
        )
        .into_bytes();
        let key = login_token_store_key(&token);
        let expires_secs = 300i32;

        let mut store = pending_login_tokens().lock().map_err(|_| {
            ProtocolError::InternalError("login token store lock poisoned".to_string())
        })?;
        let now = Instant::now();
        store.retain(|_, item| item.expires_at > now);
        store.insert(
            key,
            PendingLoginToken {
                protocol_user_id,
                api_id: req.api_id,
                expires_at: now + Duration::from_secs(expires_secs as u64),
            },
        );

        Ok(AuthExportLoginTokenResponse {
            result: Some(AuthLoginToken {
                kind: Some(auth_login_token::Kind::AuthLoginToken(AuthLoginTokenCtor {
                    expires: expires_secs,
                    token,
                })),
            }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthExportlogintoken as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthImportLoginTokenHandler;

impl AuthImportLoginTokenHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthImportLoginTokenHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthImportLoginTokenRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.token.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "LOGIN_TOKEN_REQUIRED".to_string(),
            });
        }
        let key = login_token_store_key(&req.token);
        let mut store = pending_login_tokens().lock().map_err(|_| {
            ProtocolError::InternalError("login token store lock poisoned".to_string())
        })?;
        let now = Instant::now();
        store.retain(|_, item| item.expires_at > now);
        let token = store.get(&key).ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "LOGIN_TOKEN_INVALID".to_string(),
        })?;
        let protocol_user_id = token.protocol_user_id;

        Ok(AuthImportLoginTokenResponse {
            result: Some(AuthLoginToken {
                kind: Some(auth_login_token::Kind::AuthLoginTokenSuccess(
                    AuthLoginTokenSuccessCtor {
                        authorization: Some(build_auth_authorization(build_protocol_user(
                            protocol_user_id,
                            Some(&format!("login_{protocol_user_id}")),
                            None,
                            None,
                        ))),
                    },
                )),
            }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthImportlogintoken as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthAcceptLoginTokenHandler;

impl AuthAcceptLoginTokenHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthAcceptLoginTokenHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthAcceptLoginTokenRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.token.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "LOGIN_TOKEN_REQUIRED".to_string(),
            });
        }
        let key = login_token_store_key(&req.token);
        let mut store = pending_login_tokens().lock().map_err(|_| {
            ProtocolError::InternalError("login token store lock poisoned".to_string())
        })?;
        let now = Instant::now();
        store.retain(|_, item| item.expires_at > now);
        let token = store.get(&key).ok_or_else(|| ProtocolError::RpcError {
            code: 401,
            message: "LOGIN_TOKEN_INVALID".to_string(),
        })?;

        Ok(AuthAcceptLoginTokenResponse {
            result: Some(build_account_authorization(
                token.protocol_user_id,
                token.api_id,
            )),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthAcceptlogintoken as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
struct AuthCheckRecoveryPasswordHandler;

impl AuthCheckRecoveryPasswordHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthCheckRecoveryPasswordHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthCheckRecoveryPasswordRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let code = normalize_required("code", &req.code)?;
        let result = code.len() >= 4 && code.chars().all(|ch| ch.is_ascii_digit());
        Ok(AuthCheckRecoveryPasswordResponse { result }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthCheckrecoverypassword as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthImportWebTokenAuthorizationHandler {
    message_server: Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
}

impl AuthImportWebTokenAuthorizationHandler {
    fn new(message_server: Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>) -> Self {
        Self { message_server }
    }
}

impl RpcHandler for AuthImportWebTokenAuthorizationHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthImportWebTokenAuthorizationRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        tracing::info!(
            "auth.importWebTokenAuthorization received: api_id={}, api_hash_len={}, token_len={}, uid_token={}, device_id={}",
            req.api_id,
            req.api_hash.len(),
            req.web_auth_token.len(),
            req.web_auth_token.starts_with("uid:"),
            context.device_id()
        );
        if req.api_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "API_ID_INVALID".to_string(),
            });
        }
        let _ = normalize_required("api_hash", &req.api_hash)?;
        let token = normalize_required("web_auth_token", &req.web_auth_token)?;

        let protocol_user_id = token
            .strip_prefix("uid:")
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .filter(|value| *value > 0)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 401,
                message: "WEB_AUTH_TOKEN_INVALID".to_string(),
            })?;

        let device_id = context.device_id();
        if device_id == 0 {
            return Err(ProtocolError::RpcError {
                code: 401,
                message: "DEVICE_ID_REQUIRED".to_string(),
            });
        }
        let app_id = i64::from(req.api_id);

        let mut in_memory_updated = false;
        match self.message_server.try_read() {
            Ok(server) => {
                if let Err(err) = server.update_device_app_id_in_memory(device_id, app_id) {
                    tracing::warn!(
                        "Failed to update in-memory app_id {} for device {}: {}",
                        app_id,
                        device_id,
                        err
                    );
                }
                if let Err(err) = server.update_user_id_in_memory(device_id, protocol_user_id) {
                    tracing::warn!(
                        "Failed to update in-memory protocol user {} for device {}: {}",
                        protocol_user_id,
                        device_id,
                        err
                    );
                } else {
                    in_memory_updated = true;
                }
            }
            Err(_) => {
                tracing::debug!(
                    "auth.importWebTokenAuthorization could not acquire message_server read lock"
                );
            }
        }

        let message_server = Arc::clone(&self.message_server);
        let persist_result = block_on_protocol(async move {
            let server = message_server.read().await;
            if in_memory_updated {
                server
                    .persist_device_user_id(device_id, protocol_user_id)
                    .await
            } else {
                server
                    .handle_user_login_with_app(device_id, protocol_user_id, app_id)
                    .await?;
                Ok(())
            }
        });
        if let Err(err) = persist_result {
            tracing::warn!(
                "Failed to finalize protocol user {} for device {}: {}",
                protocol_user_id,
                device_id,
                err
            );
        }

        Ok(AuthImportWebTokenAuthorizationResponse {
            result: Some(build_auth_authorization(build_protocol_user(
                protocol_user_id,
                Some(&format!("webtoken_{protocol_user_id}")),
                None,
                None,
            ))),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthImportwebtokenauthorization as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthInitPasskeyLoginHandler {
    message_server: Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
}

impl AuthInitPasskeyLoginHandler {
    fn new(message_server: Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>) -> Self {
        Self { message_server }
    }
}

impl RpcHandler for AuthInitPasskeyLoginHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthInitPasskeyLoginRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.api_id <= 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "API_ID_INVALID".to_string(),
            });
        }
        let _ = normalize_required("api_hash", &req.api_hash)?;
        let device_id = context.device_id();
        if device_id > 0 {
            let app_id = i64::from(req.api_id);
            match self.message_server.try_read() {
                Ok(server) => {
                    if let Err(err) = server.update_device_app_id_in_memory(device_id, app_id) {
                        tracing::warn!(
                            "auth.initPasskeyLogin failed to update app_id {} for device {}: {}",
                            app_id,
                            device_id,
                            err
                        );
                    }
                }
                Err(_) => {
                    tracing::debug!(
                        "auth.initPasskeyLogin could not acquire message_server read lock"
                    );
                }
            }
        }

        let challenge = Uuid::new_v4().simple().to_string();
        let expires_at = Instant::now() + Duration::from_secs(300);
        let mut store = pending_passkey_challenges().lock().map_err(|_| {
            ProtocolError::InternalError("passkey challenge store lock poisoned".to_string())
        })?;
        let now = Instant::now();
        store.retain(|_, item| item.expires_at > now);
        store.insert(challenge.clone(), PendingPasskeyChallenge { expires_at });

        let options_raw = serde_json::json!({
            "challenge": challenge,
            "rpId": "im.local",
            "timeout": 300000,
            "userVerification": "preferred"
        })
        .to_string();

        Ok(AuthInitPasskeyLoginResponse {
            result: Some(AuthPasskeyLoginOptions {
                kind: Some(auth_passkey_login_options::Kind::AuthPasskeyLoginOptions(
                    AuthPasskeyLoginOptionsCtor {
                        options: Some(data_json_text(&options_raw)),
                    },
                )),
            }),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthInitpasskeylogin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthFinishPasskeyLoginHandler;

impl AuthFinishPasskeyLoginHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthFinishPasskeyLoginHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthFinishPasskeyLoginRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let credential =
            req.credential
                .and_then(|value| value.kind)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "PASSKEY_CREDENTIAL_REQUIRED".to_string(),
                })?;

        let input_passkey_credential::Kind::InputPasskeyCredentialPublicKey(
            InputPasskeyCredentialPublicKeyCtor { response, .. },
        ) = credential;

        let response =
            response
                .and_then(|value| value.kind)
                .ok_or_else(|| ProtocolError::RpcError {
                    code: 400,
                    message: "PASSKEY_RESPONSE_REQUIRED".to_string(),
                })?;

        let authorization = match response {
            input_passkey_response::Kind::InputPasskeyResponseLogin(
                InputPasskeyResponseLoginCtor {
                    client_data,
                    user_handle,
                    ..
                },
            ) => {
                let client_data_raw = extract_data_json_text(client_data, "client_data")?;
                let challenge = extract_passkey_challenge(&client_data_raw).ok_or_else(|| {
                    ProtocolError::RpcError {
                        code: 400,
                        message: "PASSKEY_CHALLENGE_REQUIRED".to_string(),
                    }
                })?;
                consume_passkey_challenge(&challenge)?;
                let user_handle = normalize_required("user_handle", &user_handle)?;
                let protocol_user_id = protocol_user_id_from_handle(&user_handle);
                build_auth_authorization(build_protocol_user(
                    protocol_user_id,
                    Some(&format!("passkey_{protocol_user_id}")),
                    None,
                    None,
                ))
            }
            input_passkey_response::Kind::InputPasskeyResponseRegister(register) => {
                let client_data_raw = extract_data_json_text(register.client_data, "client_data")?;
                if let Some(challenge) = extract_passkey_challenge(&client_data_raw) {
                    consume_passkey_challenge(&challenge)?;
                }
                build_auth_signup_required()
            }
        };

        Ok(AuthFinishPasskeyLoginResponse {
            result: Some(authorization),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthFinishpasskeylogin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthRegisterHandler {
    user_repo: Arc<dyn UserRepository>,
    auth_service: Arc<AuthService>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
}

impl AuthRegisterHandler {
    fn new(
        user_repo: Arc<dyn UserRepository>,
        auth_service: Arc<AuthService>,
        connection_manager: Arc<ConnectionManager>,
        protocol_id_allocator: Arc<ProtocolIdAllocator>,
    ) -> Self {
        Self {
            user_repo,
            auth_service,
            connection_manager,
            protocol_id_allocator,
        }
    }
}

impl RpcHandler for AuthRegisterHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = ProtocolRegisterRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;

        let username = normalize_required("username", &req.username)?;
        let password = normalize_required("password", &req.password)?;
        let email = normalize_required("email", &req.email)?;
        if password.len() < 6 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "password length must be at least 6".to_string(),
            });
        }

        let tenant_id = default_tenant_id();

        if block_on_repo(self.user_repo.username_exists(tenant_id, &username))? {
            return Err(ProtocolError::RpcError {
                code: 409,
                message: "USER_EXISTS".to_string(),
            });
        }
        if block_on_repo(self.user_repo.email_exists(tenant_id, &email))? {
            return Err(ProtocolError::RpcError {
                code: 409,
                message: "USER_EXISTS".to_string(),
            });
        }

        let password_hash = self
            .auth_service
            .hash_password(&password)
            .map_err(map_error_code)?;
        let created = block_on_repo(self.user_repo.create(NewUserEntity {
            id: generate_business_user_id(),
            tenant_id,
            username: username.clone(),
            email: email.clone(),
            password_hash,
            real_name: None,
            avatar: None,
            phone: Some(req.phone).filter(|value| !value.trim().is_empty()),
            is_active: true,
        }))?;

        let login = block_on_auth(self.auth_service.login(
            &ModelLoginRequest { username, password },
            None,
            None,
            None,
        ))?;

        let protocol_user_id = created.id;
        self.connection_manager
            .set_protocol_user_id(created.id, protocol_user_id);

        let response = ProtocolRegisterResponse {
            user_id: protocol_user_id,
            access_token: login.access_token,
            refresh_token: login.refresh_token,
            expires_in: login.expires_in,
            user: Some(build_protocol_user(
                protocol_user_id,
                Some(&login.user.username),
                login.user.real_name.as_deref(),
                created.phone.as_deref(),
            )),
        };

        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthRegister as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct AuthLoginHandler {
    auth_service: Arc<AuthService>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
}

impl AuthLoginHandler {
    fn new(
        auth_service: Arc<AuthService>,
        connection_manager: Arc<ConnectionManager>,
        protocol_id_allocator: Arc<ProtocolIdAllocator>,
    ) -> Self {
        Self {
            auth_service,
            connection_manager,
            protocol_id_allocator,
        }
    }
}

impl RpcHandler for AuthLoginHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = ProtocolLoginRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let username = normalize_required("username", &req.username)?;
        let password = normalize_required("password", &req.password)?;

        let login = block_on_auth(self.auth_service.login(
            &ModelLoginRequest { username, password },
            None,
            None,
            None,
        ))?;

        let protocol_user_id = login.user.id;
        self.connection_manager
            .set_protocol_user_id(login.user.id, protocol_user_id);

        let response = ProtocolLoginResponse {
            user_id: protocol_user_id,
            access_token: login.access_token,
            refresh_token: login.refresh_token,
            expires_in: login.expires_in,
            user: Some(build_protocol_user(
                protocol_user_id,
                Some(&login.user.username),
                login.user.real_name.as_deref(),
                None,
            )),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthLogin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct AuthSendCodeHandler;

impl AuthSendCodeHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthSendCodeHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthSendCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;

        let phone_code_hash = generate_phone_code_hash();
        let phone_code = generate_phone_code();
        let timeout_secs = 300i32;
        let expires_at = Instant::now() + Duration::from_secs(timeout_secs as u64);

        let mut store = pending_phone_codes().lock().map_err(|_| {
            ProtocolError::InternalError("phone code store lock poisoned".to_string())
        })?;
        store.insert(
            phone_code_hash.clone(),
            PendingPhoneCode {
                phone_number,
                phone_code,
                expires_at,
            },
        );

        let response = AuthSendCodeResponse {
            result: Some(build_auth_sent_code(phone_code_hash, timeout_secs)),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthSendcode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthResendCodeHandler;

impl AuthResendCodeHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthResendCodeHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthResendCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;

        let timeout_secs = 300i32;
        let expires_at = Instant::now() + Duration::from_secs(timeout_secs as u64);

        let mut store = pending_phone_codes().lock().map_err(|_| {
            ProtocolError::InternalError("phone code store lock poisoned".to_string())
        })?;
        store.retain(|_, item| item.expires_at > Instant::now());

        let entry = store
            .get_mut(&phone_code_hash)
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "PHONE_CODE_HASH_INVALID".to_string(),
            })?;
        if entry.phone_number != phone_number {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PHONE_NUMBER_MISMATCH".to_string(),
            });
        }

        entry.phone_code = generate_phone_code();
        entry.expires_at = expires_at;

        let response = AuthResendCodeResponse {
            result: Some(build_auth_sent_code(phone_code_hash, timeout_secs)),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthResendcode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthCancelCodeHandler;

impl AuthCancelCodeHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthCancelCodeHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthCancelCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;

        let mut store = pending_phone_codes().lock().map_err(|_| {
            ProtocolError::InternalError("phone code store lock poisoned".to_string())
        })?;
        store.retain(|_, item| item.expires_at > Instant::now());

        let can_remove = store
            .get(&phone_code_hash)
            .map(|entry| entry.phone_number == phone_number)
            .unwrap_or(false);
        if can_remove {
            store.remove(&phone_code_hash);
        }

        let response = AuthCancelCodeResponse { result: can_remove };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthCancelcode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthSignInHandler {
    user_repo: Arc<dyn UserRepository>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
}

impl AuthSignInHandler {
    fn new(
        user_repo: Arc<dyn UserRepository>,
        connection_manager: Arc<ConnectionManager>,
        protocol_id_allocator: Arc<ProtocolIdAllocator>,
    ) -> Self {
        Self {
            user_repo,
            connection_manager,
            protocol_id_allocator,
        }
    }
}

impl RpcHandler for AuthSignInHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthSignInRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let phone_code = req
            .phone_code
            .as_deref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "PHONE_CODE_REQUIRED".to_string(),
            })?;

        verify_phone_code_hash(&phone_number, &phone_code_hash, Some(phone_code), false)?;

        let username = derive_phone_username(&phone_number);
        let user = block_on_repo(self.user_repo.find_by_username_global(&username))?;
        let Some(user) = user else {
            let response = AuthSignInResponse {
                result: Some(AuthAuthorization {
                    kind: Some(auth_authorization::Kind::AuthAuthorizationSignUpRequired(
                        AuthAuthorizationSignUpRequiredCtor {
                            terms_of_service: None,
                        },
                    )),
                }),
            };
            return Ok(response.encode_to_vec());
        };

        if !user.is_active {
            return Err(ProtocolError::RpcError {
                code: 403,
                message: "USER_DISABLED".to_string(),
            });
        }

        let protocol_user_id = user.id;
        self.connection_manager
            .set_protocol_user_id(user.id, protocol_user_id);

        let response = AuthSignInResponse {
            result: Some(build_auth_authorization(build_protocol_user(
                protocol_user_id,
                Some(&user.username),
                user.real_name.as_deref(),
                user.phone.as_deref(),
            ))),
        };
        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthSignin as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct AuthSignUpHandler {
    user_repo: Arc<dyn UserRepository>,
    auth_service: Arc<AuthService>,
    connection_manager: Arc<ConnectionManager>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
}

impl AuthSignUpHandler {
    fn new(
        user_repo: Arc<dyn UserRepository>,
        auth_service: Arc<AuthService>,
        connection_manager: Arc<ConnectionManager>,
        protocol_id_allocator: Arc<ProtocolIdAllocator>,
    ) -> Self {
        Self {
            user_repo,
            auth_service,
            connection_manager,
            protocol_id_allocator,
        }
    }
}

impl RpcHandler for AuthSignUpHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthSignUpRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let first_name = normalize_required("first_name", &req.first_name)?;
        let last_name = req.last_name.trim().to_string();

        verify_phone_code_hash(&phone_number, &phone_code_hash, None, true)?;

        let tenant_id = default_tenant_id();
        let username = resolve_signup_username(
            &self.user_repo,
            tenant_id,
            &first_name,
            &last_name,
            &phone_number,
        )?;
        let email = resolve_signup_email(&self.user_repo, tenant_id, &username)?;
        let password_hash = self
            .auth_service
            .hash_password(&format!("phone-auth:{}", Uuid::new_v4()))
            .map_err(map_error_code)?;

        let created = block_on_repo(self.user_repo.create(NewUserEntity {
            id: generate_business_user_id(),
            tenant_id,
            username: username.clone(),
            email,
            password_hash,
            real_name: Some(format!("{first_name} {last_name}").trim().to_string()),
            avatar: None,
            phone: Some(phone_number),
            is_active: true,
        }))?;

        let protocol_user_id = created.id;
        self.connection_manager
            .set_protocol_user_id(created.id, protocol_user_id);

        let response = AuthSignUpResponse {
            result: Some(build_auth_authorization(build_protocol_user(
                protocol_user_id,
                Some(&created.username),
                created.real_name.as_deref(),
                created.phone.as_deref(),
            ))),
        };

        Ok(response.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthSignup as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Revoke the gateway-bound authorization session and persist its durable
/// invalidation intents. The context, not the request payload, is authoritative.
pub(crate) fn logout_current_session_from_context(
    context: &RpcContext,
    auth_service: &AuthService,
) -> ProtocolResult<()> {
    let scope = auth_session_scope_from_context(context)?;
    block_on_auth(auth_service.logout_current_session(&scope)).map(|_| ())
}

pub(crate) struct AuthLogoutHandler {
    auth_service: Arc<AuthService>,
}

impl AuthLogoutHandler {
    pub(crate) fn new(auth_service: Arc<AuthService>) -> Self {
        Self { auth_service }
    }
}

impl RpcHandler for AuthLogoutHandler {
    fn handle(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        logout_current_session_from_context(context, &self.auth_service)?;
        Ok(Vec::new())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthLogout as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Runs the legacy TL logout route through the same durable coordinator as
/// `auth.logout`; identity only comes from the gateway-bound context.
pub(crate) struct UkAuthLogoutHandler {
    auth_service: Arc<AuthService>,
}

impl UkAuthLogoutHandler {
    pub(crate) fn new(auth_service: Arc<AuthService>) -> Self {
        Self { auth_service }
    }
}

impl RpcHandler for UkAuthLogoutHandler {
    fn handle(&self, context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        logout_current_session_from_context(context, &self.auth_service)?;
        Ok(Vec::new())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiUkAuthLogout as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthRefreshTokenHandler {
    auth_service: Arc<AuthService>,
}

impl AuthRefreshTokenHandler {
    fn new(auth_service: Arc<AuthService>) -> Self {
        Self { auth_service }
    }
}

impl RpcHandler for AuthRefreshTokenHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = ProtocolRefreshTokenRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        if req.refresh_token.trim().is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "refresh_token must not be empty".to_string(),
            });
        }

        let refreshed = block_on_auth(self.auth_service.refresh_token(&req.refresh_token))?;
        Ok(ProtocolRefreshTokenResponse {
            access_token: refreshed.access_token,
            refresh_token: req.refresh_token,
            expires_in: refreshed.expires_in,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthRefreshToken as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

struct AuthCheckPasswordHandler;

impl AuthCheckPasswordHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthCheckPasswordHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthCheckPasswordRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending("auth.checkPassword"))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthCheckpassword as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthRequestPasswordRecoveryHandler;

impl AuthRequestPasswordRecoveryHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthRequestPasswordRecoveryHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthRequestPasswordRecoveryRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending(
            "auth.requestPasswordRecovery",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthRequestpasswordrecovery as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthRecoverPasswordHandler;

impl AuthRecoverPasswordHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthRecoverPasswordHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthRecoverPasswordRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending(
            "auth.recoverPassword",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthRecoverpassword as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthRequestFirebaseSmsHandler;

impl AuthRequestFirebaseSmsHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthRequestFirebaseSmsHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthRequestFirebaseSmsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let result = get_pending_phone_code_timeout(&phone_number, &phone_code_hash).is_ok();
        Ok(AuthRequestFirebaseSmsResponse { result }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthRequestfirebasesms as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthResetLoginEmailHandler;

impl AuthResetLoginEmailHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthResetLoginEmailHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthResetLoginEmailRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let timeout_secs = get_pending_phone_code_timeout(&phone_number, &phone_code_hash)?;
        Ok(AuthResetLoginEmailResponse {
            result: Some(build_auth_sent_code(phone_code_hash, timeout_secs)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthResetloginemail as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthReportMissingCodeHandler;

impl AuthReportMissingCodeHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthReportMissingCodeHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthReportMissingCodeRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let result = get_pending_phone_code_timeout(&phone_number, &phone_code_hash).is_ok();
        Ok(AuthReportMissingCodeResponse { result }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthReportmissingcode as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthCheckPaidAuthHandler;

impl AuthCheckPaidAuthHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthCheckPaidAuthHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = AuthCheckPaidAuthRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let phone_number = normalize_phone_number(&req.phone_number)?;
        let phone_code_hash = normalize_required("phone_code_hash", &req.phone_code_hash)?;
        let timeout_secs = get_pending_phone_code_timeout(&phone_number, &phone_code_hash)?;
        Ok(AuthCheckPaidAuthResponse {
            result: Some(build_auth_sent_code(phone_code_hash, timeout_secs)),
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthCheckpaidauth as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthResetAuthorizationsHandler;

impl AuthResetAuthorizationsHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthResetAuthorizationsHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthResetAuthorizationsRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Err(account_security_dependencies_pending(
            "auth.resetAuthorizations",
        ))
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthResetauthorizations as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthDropTempAuthKeysHandler;

impl AuthDropTempAuthKeysHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthDropTempAuthKeysHandler {
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let _ = AuthDropTempAuthKeysRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        Ok(AuthDropTempAuthKeysResponse { result: true }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthDroptempauthkeys as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct AuthVerifyDeviceHandler;

impl AuthVerifyDeviceHandler {
    fn new() -> Self {
        Self
    }
}

impl RpcHandler for AuthVerifyDeviceHandler {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let req = VerifyDeviceRequest::decode(params)
            .map_err(|e| ProtocolError::DecodingError(e.to_string()))?;
        let request_device_id = normalize_required("device_id", &req.device_id)?;
        let context_device_id = context.device_id().to_string();
        let verified = request_device_id == context_device_id;
        let session_key = if verified {
            format!(
                "session-{}-{}",
                context.session_id(),
                Uuid::new_v4().simple()
            )
        } else {
            String::new()
        };

        Ok(VerifyDeviceResponse {
            verified,
            device_id: request_device_id,
            session_key,
        }
        .encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiAuthVerifyDevice as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

pub fn register_auth_handlers(
    registry: &mut MethodRegistry,
    user_repo: Arc<dyn UserRepository>,
    auth_service: Arc<AuthService>,
    connection_manager: Arc<ConnectionManager>,
    message_server: Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>>,
    protocol_id_allocator: Arc<ProtocolIdAllocator>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthRegister as i32,
            name: "auth.register".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthRegisterHandler::new(
            user_repo.clone(),
            auth_service.clone(),
            connection_manager.clone(),
            protocol_id_allocator.clone(),
        )),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthLogin as i32,
            name: "auth.login".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthLoginHandler::new(
            auth_service.clone(),
            connection_manager.clone(),
            protocol_id_allocator.clone(),
        )),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthExportauthorization as i32,
            name: "auth.exportAuthorization".to_string(),
            mutating: false,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AuthExportAuthorizationHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthImportauthorization as i32,
            name: "auth.importAuthorization".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthImportAuthorizationHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthBindtempauthkey as i32,
            name: "auth.bindTempAuthKey".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthBindTempAuthKeyHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthImportbotauthorization as i32,
            name: "auth.importBotAuthorization".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthImportBotAuthorizationHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthExportlogintoken as i32,
            name: "auth.exportLoginToken".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthExportLoginTokenHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthImportlogintoken as i32,
            name: "auth.importLoginToken".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthImportLoginTokenHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthAcceptlogintoken as i32,
            name: "auth.acceptLoginToken".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthAcceptLoginTokenHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthCheckrecoverypassword as i32,
            name: "auth.checkRecoveryPassword".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthCheckRecoveryPasswordHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthImportwebtokenauthorization as i32,
            name: "auth.importWebTokenAuthorization".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthImportWebTokenAuthorizationHandler::new(Arc::clone(
            &message_server,
        ))),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthInitpasskeylogin as i32,
            name: "auth.initPasskeyLogin".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthInitPasskeyLoginHandler::new(Arc::clone(
            &message_server,
        ))),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthFinishpasskeylogin as i32,
            name: "auth.finishPasskeyLogin".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthFinishPasskeyLoginHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthSendcode as i32,
            name: "auth.sendCode".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthSendCodeHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthResendcode as i32,
            name: "auth.resendCode".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthResendCodeHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthCancelcode as i32,
            name: "auth.cancelCode".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthCancelCodeHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthSignin as i32,
            name: "auth.signIn".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthSignInHandler::new(
            user_repo.clone(),
            connection_manager.clone(),
            protocol_id_allocator.clone(),
        )),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthSignup as i32,
            name: "auth.signUp".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthSignUpHandler::new(
            user_repo.clone(),
            auth_service.clone(),
            connection_manager.clone(),
            protocol_id_allocator.clone(),
        )),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthLogout as i32,
            name: "auth.logout".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AuthLogoutHandler::new(auth_service.clone())),
    );

    registry.register_catalogued(
        "auth_handlers",
        MethodMeta {
            method_id: ApiMethodId::ApiUkAuthLogout as i32,
            name: "auth.logOut".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(UkAuthLogoutHandler::new(auth_service.clone())),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthRefreshToken as i32,
            name: "auth.refreshToken".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthRefreshTokenHandler::new(auth_service.clone())),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthCheckpassword as i32,
            name: "auth.checkPassword".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthCheckPasswordHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthRequestpasswordrecovery as i32,
            name: "auth.requestPasswordRecovery".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthRequestPasswordRecoveryHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthRecoverpassword as i32,
            name: "auth.recoverPassword".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthRecoverPasswordHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthRequestfirebasesms as i32,
            name: "auth.requestFirebaseSms".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthRequestFirebaseSmsHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthResetloginemail as i32,
            name: "auth.resetLoginEmail".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthResetLoginEmailHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthReportmissingcode as i32,
            name: "auth.reportMissingCode".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthReportMissingCodeHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthCheckpaidauth as i32,
            name: "auth.checkPaidAuth".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthCheckPaidAuthHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthResetauthorizations as i32,
            name: "auth.resetAuthorizations".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(AuthResetAuthorizationsHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthDroptempauthkeys as i32,
            name: "auth.dropTempAuthKeys".to_string(),
            mutating: true,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthDropTempAuthKeysHandler::new()),
    );

    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiAuthVerifyDevice as i32,
            name: "auth.verifyDevice".to_string(),
            mutating: false,
            requires_auth: false,
            revoke_time_limit: None,
        },
        Box::new(AuthVerifyDeviceHandler::new()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use im_protocol::protocol::{input_check_password_srp, InputCheckPasswordSrpCtor};
    use im_protocol::server::{InMemoryServerStorage, ServerConfig};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    use crate::messaging::gateway::{
        audit::GatewayAuditLogger,
        rate_limiter::{RateLimitConfig, RateLimiter},
    };
    use crate::messaging::tenant_app_scope::test_support::mappings;
    use crate::repository::{
        AuthorizationPolicyEntity, AuthorizationPolicyRepository, AuthorizationPolicyUpdateOutcome,
    };

    #[derive(Default)]
    struct RecordingAuthorizationPolicyRepository {
        calls: AtomicUsize,
        failure_message: Option<String>,
    }

    #[async_trait]
    impl AuthorizationPolicyRepository for RecordingAuthorizationPolicyRepository {
        async fn get(
            &self,
            _scope: &AuthorizationPolicyScope,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            if let Some(message) = &self.failure_message {
                return Err(RepositoryError::Connection(message.clone()));
            }
            Ok(None)
        }

        async fn compare_and_set(
            &self,
            _scope: &AuthorizationPolicyScope,
            _expected_version: Option<i64>,
            _authorization_ttl_days: i32,
            _actor_session_id: Uuid,
        ) -> Result<Option<AuthorizationPolicyEntity>, RepositoryError> {
            unreachable!("account security handler must use the aggregate operation")
        }

        async fn set_policy_and_revoke_expired_sessions(
            &self,
            scope: &AuthorizationPolicyScope,
            expected_version: Option<i64>,
            authorization_ttl_days: i32,
            actor_session_id: Uuid,
            _now: chrono::DateTime<chrono::Utc>,
        ) -> Result<Option<AuthorizationPolicyUpdateOutcome>, RepositoryError> {
            if let Some(message) = &self.failure_message {
                return Err(RepositoryError::Connection(message.clone()));
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(AuthorizationPolicyUpdateOutcome {
                policy: AuthorizationPolicyEntity::new(
                    scope.clone(),
                    authorization_ttl_days,
                    expected_version.unwrap_or(0) + 1,
                    actor_session_id,
                ),
                revoked_sessions: Vec::new(),
            }))
        }
    }

    fn pending_phone_code_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn passkey_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn login_token_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn clear_pending_phone_codes_for_test() {
        let mut store = pending_phone_codes()
            .lock()
            .expect("phone code store lock poisoned");
        store.clear();
    }

    fn clear_pending_passkey_challenges_for_test() {
        let mut store = pending_passkey_challenges()
            .lock()
            .expect("passkey challenge store lock poisoned");
        store.clear();
    }

    fn clear_pending_login_tokens_for_test() {
        let mut store = pending_login_tokens()
            .lock()
            .expect("login token store lock poisoned");
        store.clear();
    }

    fn build_test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("auth-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(None)
            .app_id(Some(1))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    fn build_test_context_with_user(method_id: i32, user_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("auth-test-conn-authenticated".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .app_id(Some(1))
            .auth_session_id(Some(Uuid::new_v4().to_string()))
            .tenant_id(Some(default_tenant_id().to_string()))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    fn build_account_security_context(tenant_id: Uuid, auth_session_id: Uuid) -> RpcContext {
        RpcContext::builder()
            .connection_id("account-security-test-connection".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .auth_session_id(Some(auth_session_id.to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountSetauthorizationttl as i32)
            .build()
    }

    fn build_test_message_server() -> Arc<tokio::sync::RwLock<MessageServer<SharedServerStorage>>> {
        let storage = SharedServerStorage::new(Arc::new(InMemoryServerStorage::new()));
        let server = MessageServer::new(Arc::new(storage), ServerConfig::default());
        Arc::new(tokio::sync::RwLock::new(server))
    }

    fn seed_pending_code_hash(phone_number: &str) -> String {
        let send_handler = AuthSendCodeHandler::new();
        let send_context = build_test_context(ApiMethodId::ApiAuthSendcode as i32);
        let send_payload = AuthSendCodeRequest {
            phone_number: phone_number.to_string(),
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
            settings: None,
        }
        .encode_to_vec();
        let send_response = send_handler
            .handle(&send_context, &send_payload)
            .expect("send code should succeed");
        let send_decoded =
            AuthSendCodeResponse::decode(send_response.as_slice()).expect("decode send response");
        send_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_sent_code::Kind::AuthSentCode(sent) => Some(sent.phone_code_hash),
                _ => None,
            })
            .expect("phone code hash should exist")
    }

    #[test]
    fn auth_resend_code_returns_sent_code_for_existing_hash() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15551234567";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let resend_handler = AuthResendCodeHandler::new();
        let resend_context = build_test_context(ApiMethodId::ApiAuthResendcode as i32);
        let resend_payload = AuthResendCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.clone(),
            reason: Some("timeout".to_string()),
        }
        .encode_to_vec();
        let resend_response = resend_handler
            .handle(&resend_context, &resend_payload)
            .expect("resend code should succeed");
        let resend_decoded = AuthResendCodeResponse::decode(resend_response.as_slice())
            .expect("decode resend response");
        let resend_hash = resend_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_sent_code::Kind::AuthSentCode(sent) => Some(sent.phone_code_hash),
                _ => None,
            })
            .expect("resend hash should exist");

        assert_eq!(resend_hash, phone_code_hash);
    }

    #[test]
    fn auth_cancel_code_removes_hash_and_blocks_resend() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15557654321";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let cancel_handler = AuthCancelCodeHandler::new();
        let cancel_context = build_test_context(ApiMethodId::ApiAuthCancelcode as i32);
        let cancel_payload = AuthCancelCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.clone(),
        }
        .encode_to_vec();
        let cancel_response = cancel_handler
            .handle(&cancel_context, &cancel_payload)
            .expect("cancel code should succeed");
        let cancel_decoded = AuthCancelCodeResponse::decode(cancel_response.as_slice())
            .expect("decode cancel response");
        assert!(cancel_decoded.result);

        let resend_handler = AuthResendCodeHandler::new();
        let resend_context = build_test_context(ApiMethodId::ApiAuthResendcode as i32);
        let resend_payload = AuthResendCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash,
            reason: None,
        }
        .encode_to_vec();
        let resend_result = resend_handler.handle(&resend_context, &resend_payload);
        assert!(matches!(
            resend_result,
            Err(ProtocolError::RpcError { code: 400, .. })
        ));
    }

    #[test]
    fn should_return_501_when_account_security_dependencies_are_not_durable() {
        let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
            (
                ApiMethodId::ApiAuthExportauthorization as i32,
                Box::new(AuthExportAuthorizationHandler::new()),
                AuthExportAuthorizationRequest { dc_id: 1 }.encode_to_vec(),
            ),
            (
                ApiMethodId::ApiAuthImportauthorization as i32,
                Box::new(AuthImportAuthorizationHandler::new()),
                AuthImportAuthorizationRequest {
                    id: 1,
                    bytes: vec![1],
                }
                .encode_to_vec(),
            ),
            (
                ApiMethodId::ApiAuthCheckpassword as i32,
                Box::new(AuthCheckPasswordHandler::new()),
                AuthCheckPasswordRequest {
                    password: Some(im_protocol::protocol::InputCheckPasswordSrp {
                        kind: Some(input_check_password_srp::Kind::InputCheckPasswordSrp(
                            InputCheckPasswordSrpCtor {
                                srp_id: 1,
                                a: vec![1],
                                m1: vec![1],
                            },
                        )),
                    }),
                }
                .encode_to_vec(),
            ),
            (
                ApiMethodId::ApiAuthRequestpasswordrecovery as i32,
                Box::new(AuthRequestPasswordRecoveryHandler::new()),
                AuthRequestPasswordRecoveryRequest {}.encode_to_vec(),
            ),
            (
                ApiMethodId::ApiAuthRecoverpassword as i32,
                Box::new(AuthRecoverPasswordHandler::new()),
                AuthRecoverPasswordRequest {
                    code: "123456".to_string(),
                    new_settings: None,
                }
                .encode_to_vec(),
            ),
            (
                ApiMethodId::ApiAuthResetauthorizations as i32,
                Box::new(AuthResetAuthorizationsHandler::new()),
                AuthResetAuthorizationsRequest {}.encode_to_vec(),
            ),
        ];

        for (method_id, handler, payload) in cases {
            assert!(matches!(
                handler.handle(&build_test_context(method_id), &payload),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }

    #[test]
    fn auth_drop_temp_auth_keys_returns_true() {
        let handler = AuthDropTempAuthKeysHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthDroptempauthkeys as i32);
        let payload = AuthDropTempAuthKeysRequest {
            except_auth_keys: vec![1, 2, 3],
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("drop temp auth keys should succeed");
        let decoded = AuthDropTempAuthKeysResponse::decode(response.as_slice())
            .expect("decode drop temp auth keys response");
        assert!(decoded.result);
    }

    #[test]
    fn auth_logout_returns_service_unavailable_when_durable_logout_dependencies_are_absent() {
        let handler = AuthLogoutHandler::new(Arc::new(AuthService::new()));
        let context = build_test_context_with_user(ApiMethodId::ApiAuthLogout as i32, 778899);
        let response = handler.handle(&context, &[]);
        assert!(matches!(
            response,
            Err(ProtocolError::RpcError { code: 503, .. })
        ));
    }

    #[test]
    fn tl_auth_logout_returns_service_unavailable_when_durable_logout_dependencies_are_absent() {
        let handler = UkAuthLogoutHandler::new(Arc::new(AuthService::new()));
        let context = build_test_context_with_user(ApiMethodId::ApiUkAuthLogout as i32, 778899);
        assert!(matches!(
            handler.handle(&context, &[]),
            Err(ProtocolError::RpcError { code: 503, .. })
        ));
    }

    #[test]
    fn auth_logout_rejects_missing_bound_auth_session_before_unsupported_response() {
        let handler = AuthLogoutHandler::new(Arc::new(AuthService::new()));
        let context = RpcContext::builder()
            .connection_id("auth-logout-missing-scope".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .tenant_id(Some(Uuid::new_v4().to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAuthLogout as i32)
            .build();

        assert!(matches!(
            handler.handle(&context, &[]),
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
    }

    #[test]
    fn tl_auth_logout_rejects_missing_bound_auth_session() {
        let handler = UkAuthLogoutHandler::new(Arc::new(AuthService::new()));
        let context = RpcContext::builder()
            .connection_id("tl-auth-logout-missing-scope".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .tenant_id(Some(Uuid::new_v4().to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiUkAuthLogout as i32)
            .build();

        assert!(matches!(
            handler.handle(&context, &[]),
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
    }

    #[test]
    fn auth_logout_context_maps_complete_server_scope() {
        let tenant_id = Uuid::new_v4();
        let auth_session_id = Uuid::new_v4();
        let context = RpcContext::builder()
            .connection_id("auth-logout-scope-test".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .auth_session_id(Some(auth_session_id.to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(ApiMethodId::ApiAuthLogout as i32)
            .build();

        let scope = auth_session_scope_from_context(&context)
            .expect("complete server context should map to auth session scope");
        assert_eq!(scope.tenant_id, tenant_id);
        assert_eq!(scope.app_id, 6001);
        assert_eq!(scope.user_id, 7001);
        assert_eq!(scope.device_id, 8001);
        assert_eq!(scope.protocol_session_id, 9001);
        assert_eq!(scope.auth_session_id, auth_session_id);
    }

    #[test]
    fn auth_logout_context_rejects_missing_server_scope_fields() {
        let context = RpcContext::builder()
            .connection_id("auth-logout-scope-missing".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .request_id(1)
            .method_id(ApiMethodId::ApiAuthLogout as i32)
            .build();

        assert!(matches!(
            auth_session_scope_from_context(&context),
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
    }

    #[test]
    fn should_return_true_after_durable_policy_aggregate_when_context_is_server_verified() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository::default());
        let handler = AccountSetAuthorizationTtlHandler::new(
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(true),
        );
        let tenant_id = Uuid::new_v4();
        let auth_session_id = Uuid::new_v4();
        let payload = AccountSetAuthorizationTtlRequest {
            authorization_ttl_days: 30,
        }
        .encode_to_vec();

        let response = handler
            .handle(
                &build_account_security_context(tenant_id, auth_session_id),
                &payload,
            )
            .expect("complete server scope must persist the aggregate before success");
        let decoded = AccountSetAuthorizationTtlResponse::decode(response.as_slice())
            .expect("handler must encode the protocol response");

        assert!(decoded.result);
        assert_eq!(repository.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn should_return_401_without_policy_side_effect_when_server_scope_is_missing() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository::default());
        let handler = AccountSetAuthorizationTtlHandler::new(
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(true),
        );
        let context = RpcContext::builder()
            .connection_id("account-security-missing-scope".to_string())
            .session_id(9001)
            .device_id(8001)
            .user_id(Some(7001))
            .app_id(Some(6001))
            .request_id(1)
            .method_id(ApiMethodId::ApiAccountSetauthorizationttl as i32)
            .build();
        let payload = AccountSetAuthorizationTtlRequest {
            authorization_ttl_days: 30,
        }
        .encode_to_vec();

        assert!(matches!(
            handler.handle(&context, &payload),
            Err(ProtocolError::RpcError { code: 401, .. })
        ));
        assert_eq!(repository.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn should_return_400_without_policy_side_effect_when_ttl_is_invalid() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository::default());
        let handler = AccountSetAuthorizationTtlHandler::new(
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(true),
        );
        let payload = AccountSetAuthorizationTtlRequest {
            authorization_ttl_days: 0,
        }
        .encode_to_vec();

        assert!(matches!(
            handler.handle(
                &build_account_security_context(Uuid::new_v4(), Uuid::new_v4()),
                &payload,
            ),
            Err(ProtocolError::RpcError { code: 400, .. })
        ));
        assert_eq!(repository.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn should_return_503_without_policy_side_effect_when_repository_is_unavailable() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository {
            failure_message: Some("policy store unavailable".to_string()),
            ..Default::default()
        });
        let handler = AccountSetAuthorizationTtlHandler::new(
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(true),
        );
        let payload = AccountSetAuthorizationTtlRequest {
            authorization_ttl_days: 30,
        }
        .encode_to_vec();

        assert!(matches!(
            handler.handle(
                &build_account_security_context(Uuid::new_v4(), Uuid::new_v4()),
                &payload,
            ),
            Err(ProtocolError::RpcError { code: 503, .. })
        ));
        assert_eq!(repository.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn should_register_authenticated_mutating_fixed_metadata_for_production_owner() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository::default());
        let rate_limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let mut registry = MethodRegistry::new(rate_limiter, Arc::new(GatewayAuditLogger::new()));
        register_account_security_handlers(
            &mut registry,
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(true),
        );

        let metadata = registry
            .get_meta(ApiMethodId::ApiAccountSetauthorizationttl as i32)
            .expect("handler metadata must be registered in the isolated fixture");
        assert_eq!(metadata.name, "account.setAuthorizationTTL");
        assert!(metadata.requires_auth);
        assert!(metadata.mutating);

        let response = registry
            .handle_request(
                &build_account_security_context(Uuid::new_v4(), Uuid::new_v4()),
                ApiMethodId::ApiAccountSetauthorizationttl as i32,
                &AccountSetAuthorizationTtlRequest {
                    authorization_ttl_days: 30,
                }
                .encode_to_vec(),
            )
            .expect("production registrar must route to the durable handler");
        assert!(
            AccountSetAuthorizationTtlResponse::decode(response.as_slice())
                .expect("production route response")
                .result
        );
        assert_eq!(repository.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn should_return_403_without_decoding_or_writing_when_tenant_app_mapping_is_missing() {
        let repository = Arc::new(RecordingAuthorizationPolicyRepository::default());
        let handler = AccountSetAuthorizationTtlHandler::new(
            Arc::new(AccountSecurityService::new(repository.clone())),
            mappings(false),
        );
        let malformed_payload = [0xff, 0x00];

        assert!(matches!(
            handler.handle(
                &build_account_security_context(Uuid::new_v4(), Uuid::new_v4()),
                &malformed_payload,
            ),
            Err(ProtocolError::RpcError { code: 403, .. })
        ));
        assert_eq!(repository.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn auth_bind_temp_auth_key_returns_true_for_valid_payload() {
        let handler = AuthBindTempAuthKeyHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthBindtempauthkey as i32);
        let payload = AuthBindTempAuthKeyRequest {
            perm_auth_key_id: 11,
            nonce: 22,
            expires_at: 123456,
            encrypted_message: vec![1, 2, 3],
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("bind temp auth key should succeed");
        let decoded = AuthBindTempAuthKeyResponse::decode(response.as_slice())
            .expect("decode bind temp auth key response");
        assert!(decoded.result);
    }

    #[test]
    fn auth_import_bot_authorization_returns_authorization_for_bot_token() {
        let handler = AuthImportBotAuthorizationHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthImportbotauthorization as i32);
        let payload = AuthImportBotAuthorizationRequest {
            flags: 0,
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
            bot_auth_token: "bot:667788".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("import bot authorization should succeed");
        let decoded = AuthImportBotAuthorizationResponse::decode(response.as_slice())
            .expect("decode import bot authorization response");
        let user_id = decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_authorization::Kind::AuthAuthorization(authorization) => {
                    authorization.user.and_then(|user| {
                        user.kind.and_then(|kind| match kind {
                            user::Kind::User(user_ctor) => Some(user_ctor.id),
                            _ => None,
                        })
                    })
                }
                _ => None,
            })
            .expect("bot user id should exist");
        assert_eq!(user_id, 667788);
    }

    #[test]
    fn auth_export_import_and_accept_login_token_round_trip() {
        let _guard = login_token_test_lock()
            .lock()
            .expect("login token test lock poisoned");
        clear_pending_login_tokens_for_test();
        let protocol_user_id = 909001i64;
        let export_handler = AuthExportLoginTokenHandler::new();
        let export_context = build_test_context_with_user(
            ApiMethodId::ApiAuthExportlogintoken as i32,
            protocol_user_id,
        );
        let export_payload = AuthExportLoginTokenRequest {
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
            except_ids: vec![],
        }
        .encode_to_vec();
        let export_response = export_handler
            .handle(&export_context, &export_payload)
            .expect("export login token should succeed");
        let export_decoded = AuthExportLoginTokenResponse::decode(export_response.as_slice())
            .expect("decode export login token response");
        let token = export_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_login_token::Kind::AuthLoginToken(token) => Some(token.token),
                _ => None,
            })
            .expect("exported token should exist");
        assert!(!token.is_empty());

        let import_handler = AuthImportLoginTokenHandler::new();
        let import_context = build_test_context(ApiMethodId::ApiAuthImportlogintoken as i32);
        let import_payload = AuthImportLoginTokenRequest {
            token: token.clone(),
        }
        .encode_to_vec();
        let import_response = import_handler
            .handle(&import_context, &import_payload)
            .expect("import login token should succeed");
        let import_decoded = AuthImportLoginTokenResponse::decode(import_response.as_slice())
            .expect("decode import login token response");
        let imported_user_id = import_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_login_token::Kind::AuthLoginTokenSuccess(success) => success
                    .authorization
                    .and_then(|auth| auth.kind)
                    .and_then(|kind| match kind {
                        auth_authorization::Kind::AuthAuthorization(authorization) => {
                            authorization.user.and_then(|user| {
                                user.kind.and_then(|kind| match kind {
                                    user::Kind::User(user_ctor) => Some(user_ctor.id),
                                    _ => None,
                                })
                            })
                        }
                        _ => None,
                    }),
                _ => None,
            })
            .expect("imported user id should exist");
        assert_eq!(imported_user_id, protocol_user_id);

        let accept_handler = AuthAcceptLoginTokenHandler::new();
        let accept_context = build_test_context(ApiMethodId::ApiAuthAcceptlogintoken as i32);
        let accept_payload = AuthAcceptLoginTokenRequest { token }.encode_to_vec();
        let accept_response = accept_handler
            .handle(&accept_context, &accept_payload)
            .expect("accept login token should succeed");
        let accept_decoded = AuthAcceptLoginTokenResponse::decode(accept_response.as_slice())
            .expect("decode accept login token response");
        let hash = accept_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                authorization::Kind::Authorization(value) => Some(value.hash),
            })
            .expect("authorization hash should exist");
        assert_eq!(hash, protocol_user_id);
    }

    #[test]
    fn auth_request_firebase_sms_returns_true_for_pending_code() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15550001111";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let handler = AuthRequestFirebaseSmsHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthRequestfirebasesms as i32);
        let payload = AuthRequestFirebaseSmsRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash,
            safety_net_token: Some("sn-token".to_string()),
            play_integrity_token: None,
            ios_push_secret: None,
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("request firebase sms should succeed");
        let decoded = AuthRequestFirebaseSmsResponse::decode(response.as_slice())
            .expect("decode request firebase sms response");
        assert!(decoded.result);
    }

    #[test]
    fn auth_reset_login_email_returns_sent_code_for_pending_hash() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15550002222";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let handler = AuthResetLoginEmailHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthResetloginemail as i32);
        let payload = AuthResetLoginEmailRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.clone(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("reset login email should succeed");
        let decoded = AuthResetLoginEmailResponse::decode(response.as_slice())
            .expect("decode reset login email response");
        let result_hash = decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_sent_code::Kind::AuthSentCode(sent) => Some(sent.phone_code_hash),
                _ => None,
            })
            .expect("sent code hash should exist");
        assert_eq!(result_hash, phone_code_hash);
    }

    #[test]
    fn auth_report_missing_code_returns_true_for_pending_hash() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15550003333";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let handler = AuthReportMissingCodeHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthReportmissingcode as i32);
        let payload = AuthReportMissingCodeRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash,
            mnc: "460".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("report missing code should succeed");
        let decoded = AuthReportMissingCodeResponse::decode(response.as_slice())
            .expect("decode report missing code response");
        assert!(decoded.result);
    }

    #[test]
    fn auth_check_paid_auth_returns_sent_code_for_pending_hash() {
        let _guard = pending_phone_code_test_lock()
            .lock()
            .expect("pending phone code test lock poisoned");
        clear_pending_phone_codes_for_test();
        let phone_number = "+15550004444";
        let phone_code_hash = seed_pending_code_hash(phone_number);

        let handler = AuthCheckPaidAuthHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthCheckpaidauth as i32);
        let payload = AuthCheckPaidAuthRequest {
            phone_number: phone_number.to_string(),
            phone_code_hash: phone_code_hash.clone(),
            form_id: 42,
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("check paid auth should succeed");
        let decoded = AuthCheckPaidAuthResponse::decode(response.as_slice())
            .expect("decode check paid auth response");
        let result_hash = decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_sent_code::Kind::AuthSentCode(sent) => Some(sent.phone_code_hash),
                _ => None,
            })
            .expect("sent code hash should exist");
        assert_eq!(result_hash, phone_code_hash);
    }

    #[test]
    fn auth_import_web_token_authorization_returns_authorization_for_uid_token() {
        let handler = AuthImportWebTokenAuthorizationHandler::new(build_test_message_server());
        let context = build_test_context(ApiMethodId::ApiAuthImportwebtokenauthorization as i32);
        let payload = AuthImportWebTokenAuthorizationRequest {
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
            web_auth_token: "uid:556677".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("import web token authorization should succeed");
        let decoded = AuthImportWebTokenAuthorizationResponse::decode(response.as_slice())
            .expect("decode import web token authorization response");
        let user_id = decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_authorization::Kind::AuthAuthorization(authorization) => {
                    authorization.user.and_then(|user| {
                        user.kind.and_then(|kind| match kind {
                            user::Kind::User(user_ctor) => Some(user_ctor.id),
                            _ => None,
                        })
                    })
                }
                _ => None,
            })
            .expect("authorized user should exist");
        assert_eq!(user_id, 556677);
    }

    #[test]
    fn auth_import_web_token_authorization_succeeds_inside_tokio_runtime() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        runtime.block_on(async {
            let handler = AuthImportWebTokenAuthorizationHandler::new(build_test_message_server());
            let context =
                build_test_context(ApiMethodId::ApiAuthImportwebtokenauthorization as i32);
            let payload = AuthImportWebTokenAuthorizationRequest {
                api_id: 1,
                api_hash: "test-api-hash".to_string(),
                web_auth_token: "uid:445566".to_string(),
            }
            .encode_to_vec();
            let response = handler
                .handle(&context, &payload)
                .expect("import web token authorization should succeed inside runtime");
            let decoded = AuthImportWebTokenAuthorizationResponse::decode(response.as_slice())
                .expect("decode import web token authorization response");
            let user_id = decoded
                .result
                .and_then(|result| result.kind)
                .and_then(|kind| match kind {
                    auth_authorization::Kind::AuthAuthorization(authorization) => {
                        authorization.user.and_then(|user| {
                            user.kind.and_then(|kind| match kind {
                                user::Kind::User(user_ctor) => Some(user_ctor.id),
                                _ => None,
                            })
                        })
                    }
                    _ => None,
                })
                .expect("authorized user should exist");
            assert_eq!(user_id, 445566);
        });
    }

    #[test]
    fn auth_init_passkey_login_returns_options_with_challenge() {
        let _guard = passkey_test_lock()
            .lock()
            .expect("passkey test lock poisoned");
        clear_pending_passkey_challenges_for_test();
        let handler = AuthInitPasskeyLoginHandler::new(build_test_message_server());
        let context = build_test_context(ApiMethodId::ApiAuthInitpasskeylogin as i32);
        let payload = AuthInitPasskeyLoginRequest {
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("init passkey login should succeed");
        let decoded = AuthInitPasskeyLoginResponse::decode(response.as_slice())
            .expect("decode init passkey login response");
        let options_raw = decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_passkey_login_options::Kind::AuthPasskeyLoginOptions(options) => {
                    options.options
                }
            })
            .and_then(|json| json.kind)
            .and_then(|kind| match kind {
                data_json::Kind::DataJson(value) => Some(value.data),
            })
            .expect("options data json should exist");
        let challenge =
            extract_passkey_challenge(&options_raw).expect("options should contain challenge");
        assert!(!challenge.is_empty());
    }

    #[test]
    fn auth_finish_passkey_login_returns_authorization_for_login_response() {
        let _guard = passkey_test_lock()
            .lock()
            .expect("passkey test lock poisoned");
        clear_pending_passkey_challenges_for_test();
        let init_handler = AuthInitPasskeyLoginHandler::new(build_test_message_server());
        let init_context = build_test_context(ApiMethodId::ApiAuthInitpasskeylogin as i32);
        let init_payload = AuthInitPasskeyLoginRequest {
            api_id: 1,
            api_hash: "test-api-hash".to_string(),
        }
        .encode_to_vec();
        let init_response = init_handler
            .handle(&init_context, &init_payload)
            .expect("init passkey login should succeed");
        let init_decoded = AuthInitPasskeyLoginResponse::decode(init_response.as_slice())
            .expect("decode init passkey login response");
        let options_raw = init_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_passkey_login_options::Kind::AuthPasskeyLoginOptions(options) => {
                    options.options
                }
            })
            .and_then(|json| json.kind)
            .and_then(|kind| match kind {
                data_json::Kind::DataJson(value) => Some(value.data),
            })
            .expect("options data json should exist");
        let challenge =
            extract_passkey_challenge(&options_raw).expect("options should contain challenge");

        let finish_handler = AuthFinishPasskeyLoginHandler::new();
        let finish_context = build_test_context(ApiMethodId::ApiAuthFinishpasskeylogin as i32);
        let finish_payload = AuthFinishPasskeyLoginRequest {
            credential: Some(im_protocol::protocol::InputPasskeyCredential {
                kind: Some(
                    input_passkey_credential::Kind::InputPasskeyCredentialPublicKey(
                        InputPasskeyCredentialPublicKeyCtor {
                            id: "credential-id".to_string(),
                            raw_id: "credential-raw-id".to_string(),
                            response: Some(im_protocol::protocol::InputPasskeyResponse {
                                kind: Some(
                                    input_passkey_response::Kind::InputPasskeyResponseLogin(
                                        InputPasskeyResponseLoginCtor {
                                            client_data: Some(data_json_text(
                                                &serde_json::json!({
                                                    "challenge": challenge
                                                })
                                                .to_string(),
                                            )),
                                            authenticator_data: vec![1, 2, 3],
                                            signature: vec![4, 5, 6],
                                            user_handle: "778899".to_string(),
                                        },
                                    ),
                                ),
                            }),
                        },
                    ),
                ),
            }),
            from_dc_id: None,
            from_auth_key_id: None,
        }
        .encode_to_vec();
        let finish_response = finish_handler
            .handle(&finish_context, &finish_payload)
            .expect("finish passkey login should succeed");
        let finish_decoded = AuthFinishPasskeyLoginResponse::decode(finish_response.as_slice())
            .expect("decode finish passkey login response");
        let user_id = finish_decoded
            .result
            .and_then(|result| result.kind)
            .and_then(|kind| match kind {
                auth_authorization::Kind::AuthAuthorization(authorization) => {
                    authorization.user.and_then(|user| {
                        user.kind.and_then(|kind| match kind {
                            user::Kind::User(user_ctor) => Some(user_ctor.id),
                            _ => None,
                        })
                    })
                }
                _ => None,
            })
            .expect("authorized user should exist");
        assert_eq!(user_id, 778899);
    }

    #[test]
    fn auth_check_recovery_password_returns_true_for_numeric_code() {
        let handler = AuthCheckRecoveryPasswordHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthCheckrecoverypassword as i32);
        let payload = AuthCheckRecoveryPasswordRequest {
            code: "123456".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("check recovery password should succeed");
        let decoded = AuthCheckRecoveryPasswordResponse::decode(response.as_slice())
            .expect("decode check recovery password response");
        assert!(decoded.result);
    }

    #[test]
    fn auth_check_recovery_password_returns_false_for_nonnumeric_code() {
        let handler = AuthCheckRecoveryPasswordHandler::new();
        let context = build_test_context(ApiMethodId::ApiAuthCheckrecoverypassword as i32);
        let payload = AuthCheckRecoveryPasswordRequest {
            code: "ab12".to_string(),
        }
        .encode_to_vec();
        let response = handler
            .handle(&context, &payload)
            .expect("check recovery password should succeed");
        let decoded = AuthCheckRecoveryPasswordResponse::decode(response.as_slice())
            .expect("decode check recovery password response");
        assert!(!decoded.result);
    }
}
