//! Application-scoped OAuth grants and refresh singleflight.

use std::{
    fmt,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_contract::{
    MethodSpec, OauthAuthorize, OauthAuthorizeRequest, OauthAuthorizeResponse, OauthSessionLogout,
    OauthTokenDevice, OauthTokenDeviceRequest, OauthTokenDeviceResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use rand::{rngs::OsRng, RngCore};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
use zeroize::Zeroizing;

use crate::{
    app_session::AppSession,
    device_session::DeviceSession,
    platform_error::{read_envelope, EnvelopeError},
    MpSdk, SdkError, SdkResult,
};

const ACCESS_TTL_MAX: u64 = 900;
pub(crate) const CODE_TTL_MAX: i64 = 60;

/// OAuth access receipt for trusted native Rust or browser host code.
pub struct AppAccessToken {
    bearer: Zeroizing<String>,
    device: Arc<DeviceSession>,
    expires: Instant,
    slot: Weak<TokenSlot>,
}

impl AppAccessToken {
    /// Borrows the bearer for a trusted request. Keep it inside the host SDK.
    pub fn access_token(&self) -> &str {
        &self.bearer
    }

    /// Borrows the verified account's device session used to obtain this receipt.
    pub fn device_session(&self) -> &DeviceSession {
        &self.device
    }
}

impl fmt::Debug for AppAccessToken {
    /// Omits both credentials when tracing or formatting a receipt.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppAccessToken")
            .finish_non_exhaustive()
    }
}

/// Obtains credentials for one app generation and exact scope set.
#[derive(Clone)]
pub struct AppTokenProvider {
    app: AppSession,
    scopes: Vec<String>,
    slot: Weak<TokenSlot>,
}

impl AppSession {
    /// Selects a grant within this container's approved scopes. Request offline_access for refresh.
    pub fn token_provider(&self, scopes: &[&str]) -> SdkResult<AppTokenProvider> {
        let scopes = normalize_scopes(scopes)?;
        let (sdk, _) = self.oauth_context(&scopes)?;
        let slot = sdk.bindings.token_slot(self, scopes.clone())?;
        Ok(AppTokenProvider {
            app: self.clone(),
            scopes,
            slot,
        })
    }
}

impl AppTokenProvider {
    /// Acquires the SDK sub-client's access receipt, reusing a current grant if available.
    pub async fn current(&self) -> SdkResult<Arc<AppAccessToken>> {
        self.get(None, Duration::ZERO).await
    }

    /// Renews before the access receipt would shorten an IM credential's renewal window.
    #[cfg(feature = "im")]
    pub(crate) async fn current_for(&self, minimum: Duration) -> SdkResult<Arc<AppAccessToken>> {
        let receipt = self.get(None, minimum).await?;
        if receipt.expires.saturating_duration_since(Instant::now()) <= minimum {
            return Err(auth_rejected(1101));
        }
        Ok(receipt)
    }

    /// Runs a trusted request with an access receipt, retrying once after code 1101.
    pub async fn with_access<T>(
        &self,
        mut request: impl AsyncFnMut(&AppAccessToken) -> SdkResult<T>,
    ) -> SdkResult<T> {
        let first = self.current().await?;
        match request(&first).await {
            Err(error) if error.error_code() == 1101 => {
                let receipt = self.refresh_expired(&first).await?;
                request(&receipt).await
            }
            outcome => outcome,
        }
    }

    /// Refreshes after code 1101. Other callers with that receipt share the result.
    pub async fn refresh_expired(
        &self,
        rejected: &AppAccessToken,
    ) -> SdkResult<Arc<AppAccessToken>> {
        if !Weak::ptr_eq(&self.slot, &rejected.slot) {
            return Err(inactive());
        }
        self.get(Some(rejected), Duration::ZERO).await
    }

    /// Checks app authority before using the cache or performing a grant request.
    async fn get(
        &self,
        rejected: Option<&AppAccessToken>,
        minimum: Duration,
    ) -> SdkResult<Arc<AppAccessToken>> {
        let (sdk, _) = self.app.oauth_context(&self.scopes)?;
        let gate = sdk.bindings.oauth_gate(&self.app)?;
        let mut turn = gate.read().await;
        if *turn {
            drop(turn);
            let mut pending = gate.write().await;
            self.app.finish_oauth_cleanup(&sdk, &mut pending).await?;
            turn = tokio::sync::RwLockWriteGuard::downgrade(pending);
        }
        let (_, user) = self.app.oauth_context(&self.scopes)?;
        let slot = self.slot.upgrade().ok_or_else(inactive)?;
        let receipt = match slot.acquire(rejected, minimum)? {
            Acquisition::Cached(receipt) => receipt,
            Acquisition::Wait(mut changes) => changes
                .wait_for(Option::is_some)
                .await
                .map_err(|_| inactive())?
                .clone()
                .ok_or_else(inactive)??,
            Acquisition::Start(operation, refresh) => {
                sdk.bindings.notify_auth_changes();
                let outcome = operation.complete(self.issue(&sdk, &user, refresh).await);
                if outcome
                    .as_ref()
                    .is_err_and(|error| error.error_code() == 3414)
                {
                    self.app.publish_auth_revocation(&sdk);
                }
                sdk.bindings.notify_auth_changes();
                outcome?
            }
        };
        self.app.oauth_context(&self.scopes)?;
        drop(turn);
        Ok(receipt)
    }

    /// Exchanges a fresh PKCE code or atomically spends the last refresh token.
    async fn issue(
        &self,
        sdk: &MpSdk,
        user: &str,
        refresh: Option<Zeroizing<String>>,
    ) -> SdkResult<Grant> {
        let device = sdk.device_sessions()?.current_bound(user).await?;
        self.app.oauth_context(&self.scopes)?;
        let expects_refresh = self.scopes.iter().any(|scope| scope == "offline_access");
        let vault = sdk.credential_vault.as_ref().filter(|_| expects_refresh);
        let refresh = match vault {
            Some(vault) => vault.take(&self.app, &self.scopes).await?,
            None => refresh,
        };
        let client_id = format!("{}.sdk", self.app.namespace().app_id());
        let scope = self.scopes.join(" ");
        let (form, previous_refresh) = match refresh {
            Some(refresh) => {
                let form = OauthTokenDeviceRequest {
                    client_id,
                    grant_type: "refresh_token".into(),
                    code: None,
                    code_verifier: None,
                    redirect_uri: None,
                    refresh_token: Some(refresh.as_str().to_owned()),
                    scope: None,
                };
                (SecretForm(form), Some(refresh))
            }
            None => (self.authorize(sdk, &device, client_id, scope).await?, None),
        };
        self.app.oauth_context(&self.scopes)?;
        let started = Instant::now();
        let body = encode_form(&form.0);
        drop(form);
        let (status, bytes) = post(
            sdk,
            &device,
            OauthTokenDevice::PATH,
            "application/x-www-form-urlencoded",
            body,
        )
        .await?;
        let response: OauthTokenDeviceResponse = decode(status, &bytes)?;
        let bearer = Zeroizing::new(response.access_token);
        let refresh = response.refresh_token.map(Zeroizing::new);
        let lifetime = u64::try_from(response.expires_in).unwrap_or(0);
        let mut received: Vec<_> = response.scope.split(' ').collect();
        received.sort_unstable();
        if response.token_type != "Bearer"
            || !(1..=ACCESS_TTL_MAX).contains(&lifetime)
            || received != self.scopes
            || OpaqueToken::presented_hash(TokenPrefix::AccessToken, &bearer).is_none()
            || expects_refresh != refresh.is_some()
            || refresh.as_ref().is_some_and(|token| {
                OpaqueToken::presented_hash(TokenPrefix::RefreshToken, token).is_none()
                    || previous_refresh
                        .as_ref()
                        .is_some_and(|previous| previous == token)
            })
        {
            return Err(invalid_receipt());
        }
        let expires = started + Duration::from_secs(lifetime);
        if expires <= Instant::now() {
            return Err(invalid_receipt());
        }
        self.app.oauth_context(&self.scopes)?;
        let refresh = match (vault, refresh) {
            (Some(vault), Some(token)) => {
                vault.save_refresh(&self.app, &self.scopes, &token).await?;
                None
            }
            (_, refresh) => refresh,
        };
        tracing::debug!(
            has_refresh = expects_refresh,
            "SDK application token receipt accepted"
        );
        Ok(Grant {
            receipt: Arc::new(AppAccessToken {
                bearer,
                device,
                expires,
                slot: self.slot.clone(),
            }),
            refresh,
        })
    }

    /// Starts one independent SDK authorization and builds its one-time code exchange.
    async fn authorize(
        &self,
        sdk: &MpSdk,
        device: &DeviceSession,
        client_id: String,
        scope: String,
    ) -> SdkResult<SecretForm> {
        let (verifier, challenge) = pkce_proof()?;
        let request = OauthAuthorizeRequest {
            client_id: client_id.clone(),
            scope,
            code_challenge: challenge,
            code_challenge_method: Some("S256".into()),
            prompt: Some("none".into()),
            nonce: None,
            redirect_uri: None,
            state: None,
        };
        let body = Zeroizing::new(serde_json::to_vec(&request).map_err(|_| invalid_receipt())?);
        let (status, bytes) =
            post(sdk, device, OauthAuthorize::PATH, "application/json", body).await?;
        let data: OauthAuthorizeResponse = decode_envelope(status, &bytes)?;
        let code = data.code.map(Zeroizing::new);
        match data.status.as_str() {
            "login_required" => return Err(auth_rejected(9011)),
            "consent_required" => return Err(auth_rejected(3413)),
            "code"
                if data
                    .expires_in
                    .is_some_and(|ttl| (1..=CODE_TTL_MAX).contains(&ttl)) => {}
            _ => return Err(invalid_receipt()),
        }
        let mut code = code
            .filter(|code| {
                OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code).is_some()
            })
            .ok_or_else(invalid_receipt)?;
        Ok(SecretForm(OauthTokenDeviceRequest {
            client_id,
            grant_type: "authorization_code".into(),
            code: Some(std::mem::take(&mut *code)),
            code_verifier: Some(verifier.as_str().to_owned()),
            redirect_uri: None,
            refresh_token: None,
            scope: None,
        }))
    }
}

/// Keeps form credentials cleared once their zeroizing transport body has been constructed.
struct SecretForm(OauthTokenDeviceRequest);

impl Drop for SecretForm {
    /// Erases the transient raw code, verifier and refresh token fields.
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.0.code.zeroize();
        self.0.code_verifier.zeroize();
        self.0.refresh_token.zeroize();
    }
}

/// Encodes only the fields used by the public SDK grants.
fn encode_form(form: &OauthTokenDeviceRequest) -> Zeroizing<Vec<u8>> {
    let mut body = url::form_urlencoded::Serializer::new(String::new());
    body.append_pair("client_id", &form.client_id);
    body.append_pair("grant_type", &form.grant_type);
    for (name, value) in [
        ("code", form.code.as_deref()),
        ("code_verifier", form.code_verifier.as_deref()),
        ("refresh_token", form.refresh_token.as_deref()),
    ] {
        if let Some(value) = value {
            body.append_pair(name, value);
        }
    }
    Zeroizing::new(body.finish().into_bytes())
}

/// Retires the native account's server-side device family using its captured session.
pub(crate) async fn logout_native(sdk: &MpSdk, device: &DeviceSession) -> SdkResult<()> {
    let (status, body) = post(
        sdk,
        device,
        OauthSessionLogout::PATH,
        "application/json",
        Zeroizing::new(b"{}".to_vec()),
    )
    .await?;
    read_auth_envelope(status, &body)?;
    Ok(())
}

/// Makes a device-authenticated request only to the configured Auth origin.
pub(crate) async fn post(
    sdk: &MpSdk,
    device: &DeviceSession,
    path: &str,
    content_type: &str,
    body: Zeroizing<Vec<u8>>,
) -> SdkResult<(u16, Zeroizing<Vec<u8>>)> {
    let origin = sdk.auth();
    let mut url = origin.url().clone();
    url.set_path(path);
    let auth = Zeroizing::new(format!("Device {}", device.token()));
    let headers = [
        ("authorization", auth.as_str()),
        ("content-type", content_type),
    ];
    #[cfg(not(target_arch = "wasm32"))]
    let reply = origin.post(url, &headers, body, sdk.runtime()).await?;
    #[cfg(target_arch = "wasm32")]
    let reply = origin.post(url, &headers, body).await?;
    Ok((reply.status, reply.body))
}

/// Posts a typed OAuth request without exposing the device credential to the mini-program.
pub(crate) async fn auth_json<T: DeserializeOwned>(
    sdk: &MpSdk,
    device: &DeviceSession,
    path: &str,
    body: &impl Serialize,
) -> SdkResult<T> {
    let body = Zeroizing::new(serde_json::to_vec(body).map_err(|_| invalid_receipt())?);
    auth_body(sdk, device, path, body).await
}

/// Reads a typed success envelope or returns the platform rejection record.
pub(crate) async fn auth_body<T: DeserializeOwned>(
    sdk: &MpSdk,
    device: &DeviceSession,
    path: &str,
    body: Zeroizing<Vec<u8>>,
) -> SdkResult<T> {
    let (status, body) = post(sdk, device, path, "application/json", body).await?;
    decode_envelope(status, &body)
}

/// Unwraps standard Auth success data and preserves the issuer's error code.
pub(crate) fn decode_envelope<T: DeserializeOwned>(status: u16, body: &[u8]) -> SdkResult<T> {
    let data = read_auth_envelope(status, body)?.ok_or_else(invalid_receipt)?;
    serde_json::from_str(data.get()).map_err(|_| invalid_receipt())
}

/// Reads Auth's envelope independently of the success DTO and verifies the HTTP status.
fn read_auth_envelope(status: u16, body: &[u8]) -> SdkResult<Option<&serde_json::value::RawValue>> {
    match read_envelope(body, (400..600).contains(&status)) {
        Err(EnvelopeError::Rejected(error)) => Err(error.into()),
        result if (200..300).contains(&status) => result.map_err(|_| invalid_receipt()),
        _ => Err(SdkError::NetworkError(format!("SDK OAuth HTTP {status}"))),
    }
}

/// Decodes endpoints with a bare OAuth success body and a platform or RFC error body.
pub(crate) fn decode<T: serde::de::DeserializeOwned>(status: u16, body: &[u8]) -> SdkResult<T> {
    if !(200..300).contains(&status) {
        read_auth_envelope(status, body)?;
    }
    serde_json::from_slice(body).map_err(|_| invalid_receipt())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The raw OAuth token response decoder resolves standard error-only grant responses.
    #[test]
    fn maps_standard_token_errors_to_the_platform_dictionary() {
        for (name, code) in [
            ("invalid_client", 3410),
            ("invalid_grant", 3411),
            ("invalid_scope", 3412),
            ("consent_required", 3413),
            ("invalid_request", 3417),
            ("slow_down", 1005),
        ] {
            let body =
                serde_json::json!({"error": name, "error_description": "issuer description"});
            let result = decode::<OauthTokenDeviceResponse>(400, body.to_string().as_bytes());
            let error = result.err().unwrap();
            let failure = error.as_platform_error().unwrap();
            assert_eq!(failure.code, code, "{name}");
            assert_eq!(failure.message, "issuer description");
        }
    }
}

struct Grant {
    receipt: Arc<AppAccessToken>,
    refresh: Option<Zeroizing<String>>,
}

/// Registry-owned slot, shared across handles and dropped when the app is unbound.
#[derive(Default)]
pub(crate) struct TokenSlot(Mutex<TokenState>);

#[derive(Default)]
struct TokenState {
    ready: Option<Grant>,
    flight: Option<Arc<TokenFlight>>,
    failure: Option<(Weak<AppAccessToken>, SdkError)>,
}

#[derive(Default)]
struct TokenFlight(watch::Sender<Option<SdkResult<Arc<AppAccessToken>>>>);

enum Acquisition {
    Cached(Arc<AppAccessToken>),
    Wait(watch::Receiver<Option<SdkResult<Arc<AppAccessToken>>>>),
    Start(TokenOperation, Option<Zeroizing<String>>),
}

impl TokenSlot {
    /// Returns the remaining lifetime of the locally cached, verified access receipt.
    pub(crate) fn active_for(&self) -> Option<Duration> {
        let state = self.0.lock().ok()?;
        let remaining = state
            .ready
            .as_ref()?
            .receipt
            .expires
            .saturating_duration_since(Instant::now());
        (!remaining.is_zero()).then_some(remaining)
    }

    /// Moves the refresh secret out of the cache before the network outcome is known.
    fn acquire(
        self: &Arc<Self>,
        rejected: Option<&AppAccessToken>,
        minimum: Duration,
    ) -> SdkResult<Acquisition> {
        let mut state = self.0.lock().map_err(|_| inactive())?;
        if let Some(flight) = &state.flight {
            return Ok(Acquisition::Wait(flight.0.subscribe()));
        }
        if let Some(grant) = &state.ready {
            if grant
                .receipt
                .expires
                .saturating_duration_since(Instant::now())
                > minimum
                && !rejected.is_some_and(|old| std::ptr::eq(old, grant.receipt.as_ref()))
            {
                return Ok(Acquisition::Cached(grant.receipt.clone()));
            }
        } else if let Some(rejected) = rejected {
            if let Some((source, failure)) = &state.failure {
                if std::ptr::eq(source.as_ptr(), rejected) {
                    return Err(failure.clone());
                }
            }
            return Err(auth_rejected(1101));
        }
        let previous = state.ready.take();
        let source = previous
            .as_ref()
            .map(|grant| Arc::downgrade(&grant.receipt));
        let refresh = previous.and_then(|grant| grant.refresh);
        let flight = Arc::new(TokenFlight::default());
        state.flight = Some(flight.clone());
        Ok(Acquisition::Start(
            TokenOperation {
                slot: self.clone(),
                flight,
                source,
                finished: false,
            },
            refresh,
        ))
    }
}

struct TokenOperation {
    slot: Arc<TokenSlot>,
    flight: Arc<TokenFlight>,
    source: Option<Weak<AppAccessToken>>,
    finished: bool,
}

impl TokenOperation {
    /// Publishes the new receipt or shares the failure for the spent refresh.
    fn complete(mut self, result: SdkResult<Grant>) -> SdkResult<Arc<AppAccessToken>> {
        self.publish(result)
    }

    /// Updates the cache before releasing callers waiting for this operation.
    fn publish(&mut self, result: SdkResult<Grant>) -> SdkResult<Arc<AppAccessToken>> {
        self.finished = true;
        let outcome = match self.slot.0.lock() {
            Ok(mut state) => {
                let outcome = match result {
                    Ok(grant) => {
                        let receipt = grant.receipt.clone();
                        state.ready = Some(grant);
                        state.failure = None;
                        Ok(receipt)
                    }
                    Err(error) => {
                        state.failure = self.source.take().map(|source| (source, error.clone()));
                        Err(error)
                    }
                };
                state.flight = None;
                outcome
            }
            Err(_) => Err(inactive()),
        };
        self.flight.0.send_replace(Some(outcome.clone()));
        outcome
    }
}

impl Drop for TokenOperation {
    /// Wakes waiters if the leader was cancelled, with the old refresh already retired locally.
    fn drop(&mut self) {
        if !self.finished {
            let _cancelled = self.publish(Err(SdkError::OperationCancelled));
        }
    }
}

/// Checks one RFC scope token without reflecting untrusted text in an error.
fn valid_scope(scope: &str) -> bool {
    (1..=128).contains(&scope.len())
        && scope
            .bytes()
            .all(|byte| matches!(byte, b'!' | b'#'..=b'[' | b']'..=b'~'))
}

/// Validates and canonicalizes the scope list before consulting ticket policy.
pub(crate) fn normalize_scopes(scopes: &[&str]) -> SdkResult<Vec<String>> {
    if scopes.is_empty() || scopes.len() > 64 || scopes.iter().any(|scope| !valid_scope(scope)) {
        return Err(invalid_scope());
    }
    let mut normalized: Vec<String> = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    normalized.sort_unstable();
    normalized.dedup();
    Ok(normalized)
}

/// Creates a new verifier for each independent developer or SDK client grant.
pub(crate) fn pkce_proof() -> SdkResult<(Zeroizing<String>, String)> {
    let mut nonce = Zeroizing::new([0u8; 32]);
    OsRng
        .try_fill_bytes(nonce.as_mut())
        .map_err(|_| SdkError::Internal("could not generate SDK PKCE verifier".into()))?;
    let verifier = Zeroizing::new(URL_SAFE_NO_PAD.encode(nonce.as_ref()));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge))
}

/// Returns the standard scope refusal.
fn invalid_scope() -> SdkError {
    auth_rejected(3412)
}

/// Reports platform Auth rejection without showing a bearer or verification proof.
pub(crate) fn auth_rejected(code: i32) -> SdkError {
    SdkError::Api {
        code,
        message: "SDK application OAuth grant rejected".into(),
    }
}

/// Rejects a response with mismatched scope, invalid fields or expired authority.
pub(crate) fn invalid_receipt() -> SdkError {
    SdkError::SerializationError("invalid SDK OAuth receipt".into())
}

/// Rejects a token provider for an application binding that is no longer current.
fn inactive() -> SdkError {
    SdkError::Api {
        code: 9010,
        message: "application token provider is no longer bound".into(),
    }
}
