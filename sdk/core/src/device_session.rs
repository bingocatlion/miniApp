//! Host device enrollment and platform OAuth sessions.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, TimeDelta, Utc};
use mp_contract::{
    DistDeviceRegister, DistDeviceRegisterRequest, DistManifestTokenRotate,
    DistManifestTokenRotateRequest, OauthDeviceChallenge, OauthDeviceChallengeRequest,
    OauthDeviceSession, OauthDeviceSessionRequest, OauthDeviceSessionResponse,
};
use mp_kernel::{
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
    manifest_rotation,
};
use tokio::sync::Mutex;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
use zeroize::{Zeroize, Zeroizing};

use crate::{MpSdk, SdkError, SdkResult};

const SESSION_TTL: u64 = 24 * 3600;
const SESSION_RENEWAL_LEAD: u64 = 3600;
const CHALLENGE_TTL: u64 = 60;
const MANIFEST_RENEWAL_LEAD: TimeDelta = TimeDelta::days(7);

/// Tells a device-authenticated caller to retire an expired or revoked receipt.
#[cfg(feature = "updates")]
pub(crate) fn rejected_device(code: i32) -> bool {
    matches!(code, 1101 | 1102 | 3414)
}

/// An enrolled device's Ed25519 operations, implemented by the host.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait DeviceSigner: Send + Sync {
    /// The enrollment public key.
    fn public_key(&self) -> [u8; 32];

    /// Sign a device challenge without exporting the private key.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]>;
}

/// A credential issued for a host device, optionally bound to a platform account.
pub struct DeviceSession {
    token: Zeroizing<String>,
    user_ref: Option<String>,
    renew_at: Instant,
}

impl DeviceSession {
    /// Validates the opaque receipt before any account state is published.
    fn parse(
        response: OauthDeviceSessionResponse,
        requested_at: Instant,
        binding_required: bool,
    ) -> SdkResult<Arc<Self>> {
        let token = Zeroizing::new(response.device_session);
        let seconds = u64::try_from(response.expires_in)
            .ok()
            .filter(|ttl| (1..=SESSION_TTL).contains(ttl))
            .ok_or_else(|| invalid_receipt("device session"))?;
        if OpaqueToken::presented_hash(TokenPrefix::DeviceSession, &token).is_none()
            || response
                .user_ref
                .as_deref()
                .is_some_and(|user| PublicIdKind::EndUser.decode(user).is_none())
            || (binding_required && response.user_ref.is_none())
        {
            return Err(invalid_receipt("device session"));
        }
        let renew_at =
            requested_at + Duration::from_secs(seconds.saturating_sub(SESSION_RENEWAL_LEAD));
        Ok(Arc::new(Self {
            token,
            user_ref: response.user_ref,
            renew_at,
        }))
    }

    /// Borrow the opaque token for an authenticated platform request.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The bound platform user, when the issuer identified one.
    pub fn user_ref(&self) -> Option<&str> {
        self.user_ref.as_deref()
    }
}

/// The credential returned by device registration for downloading mini-app manifests.
pub struct ManifestCredential {
    token: Zeroizing<String>,
    expires_at: DateTime<Utc>,
}

impl ManifestCredential {
    /// Retain only a canonical token with a future issuer expiry.
    fn parse(token: String, expiry: &str) -> SdkResult<Arc<Self>> {
        let token = Zeroizing::new(token);
        let expires_at = DateTime::parse_from_rfc3339(expiry)
            .map_err(|_| invalid_receipt("manifest token"))?
            .with_timezone(&Utc);
        if OpaqueToken::presented_hash(TokenPrefix::Manifest, &token).is_none()
            || expires_at <= crate::time::utc_now()
        {
            return Err(invalid_receipt("manifest token"));
        }
        Ok(Arc::new(Self { token, expires_at }))
    }

    /// Borrow the token when constructing a manifest URL.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The issuer's expiration time for the manifest credential.
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }
}

struct Enrollment {
    device_key_ref: String,
    manifest: Arc<ManifestCredential>,
}

#[derive(Default)]
struct State {
    enrollment: Option<Enrollment>,
    session: Option<(Option<[u8; 32]>, Arc<DeviceSession>)>,
}

/// Obtains and reuses a platform session for a host device.
pub struct DeviceSessionProvider {
    sdk: Weak<MpSdk>,
    metadata: DistDeviceRegisterRequest,
    signer: Arc<dyn DeviceSigner>,
    state: Mutex<State>,
}

/// Obtains the manifest token associated with this device enrollment.
pub struct ManifestTokenProvider<'a> {
    device: &'a DeviceSessionProvider,
}

impl ManifestTokenProvider<'_> {
    /// Return the current manifest token, rotating it when it nears expiry.
    pub async fn current(&self) -> SdkResult<Arc<ManifestCredential>> {
        let sdk = self
            .device
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        let mut state = self.device.state.lock().await;
        let enrollment = self.device.enrollment(&sdk, &mut state).await?;
        let now = crate::time::utc_now();
        if enrollment.manifest.expires_at() - now > MANIFEST_RENEWAL_LEAD {
            return Ok(Arc::clone(&enrollment.manifest));
        }
        let timestamp = now.timestamp();
        let proof = manifest_rotation::signing_input(&enrollment.device_key_ref, timestamp);
        let signature = Zeroizing::new(
            URL_SAFE_NO_PAD.encode(self.device.signer.sign(proof.as_bytes()).await?),
        );
        let timestamp = timestamp.to_string();
        let rotation = sdk
            .post_host_with::<DistManifestTokenRotate>(
                &DistManifestTokenRotateRequest {
                    device_key_ref: enrollment.device_key_ref.clone(),
                },
                &[
                    ("x-device-ts", timestamp.as_str()),
                    ("x-device-sign", signature.as_str()),
                ],
            )
            .await;
        let response = match rotation {
            Ok(response) => response,
            Err(error)
                if enrollment.manifest.expires_at() > crate::time::utc_now()
                    && (matches!(
                        error,
                        crate::SdkError {
                            diagnostic: crate::SdkErrorKind::NetworkError(_),
                            ..
                        } | crate::SdkError {
                            diagnostic: crate::SdkErrorKind::Timeout,
                            ..
                        }
                    ) || matches!(error.api_code(), Some(1003 | 1005))) =>
            {
                tracing::debug!(
                    code = error.error_code(),
                    "using unexpired manifest credential after temporary rotation failure"
                );
                return Ok(Arc::clone(&enrollment.manifest));
            }
            Err(error) => return Err(error),
        };
        let updated = ManifestCredential::parse(response.manifest_token, &response.expires_at)?;
        enrollment.manifest = Arc::clone(&updated);
        Ok(updated)
    }
}

impl DeviceSessionProvider {
    /// Prepare device enrollment and session exchange for this SDK instance.
    pub fn new(
        sdk: &Arc<MpSdk>,
        device: &str,
        platform: &str,
        signer: Arc<dyn DeviceSigner>,
    ) -> SdkResult<Self> {
        let metadata = Self::registration(device, platform, signer.as_ref())?;
        Ok(Self::configured(Arc::downgrade(sdk), metadata, signer))
    }

    /// Validate and construct the non-secret device registration metadata.
    pub(crate) fn registration(
        device: &str,
        platform: &str,
        signer: &dyn DeviceSigner,
    ) -> SdkResult<DistDeviceRegisterRequest> {
        if device.trim().is_empty() || !matches!(platform, "android" | "ios" | "harmony" | "web") {
            return Err(SdkError::InvalidInput(
                "invalid host device metadata".into(),
            ));
        }
        Ok(DistDeviceRegisterRequest {
            device: device.to_owned(),
            platform: platform.to_owned(),
            public_key: URL_SAFE_NO_PAD.encode(signer.public_key()),
            sdk: env!("CARGO_PKG_VERSION").into(),
        })
    }

    /// Attach an already validated device to an SDK foundation.
    pub(crate) fn configured(
        sdk: Weak<MpSdk>,
        metadata: DistDeviceRegisterRequest,
        signer: Arc<dyn DeviceSigner>,
    ) -> Self {
        Self {
            sdk,
            metadata,
            signer,
            state: Mutex::default(),
        }
    }

    /// Return the identity used to determine whether a repeated build matches.
    pub(crate) fn metadata(&self) -> &DistDeviceRegisterRequest {
        &self.metadata
    }

    /// Return the enrolled device reference used by distribution launches.
    #[cfg(feature = "updates")]
    pub(crate) async fn enrolled_ref(&self) -> SdkResult<String> {
        let sdk = self
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        sdk.ensure_open()?;
        let mut state = self.state.lock().await;
        Ok(self
            .enrollment(&sdk, &mut state)
            .await?
            .device_key_ref
            .clone())
    }

    /// Retires the cached account session while retaining enrollment and the manifest credential.
    #[cfg(feature = "updates")]
    pub(crate) async fn take_session(&self) -> Option<Arc<DeviceSession>> {
        self.state
            .lock()
            .await
            .session
            .take()
            .map(|(_, receipt)| receipt)
    }

    /// Discards only the receipt used for a rejected Auth request.
    #[cfg(feature = "updates")]
    pub(crate) async fn retire(&self, rejected: &Arc<DeviceSession>) {
        let mut state = self.state.lock().await;
        if state
            .session
            .as_ref()
            .is_some_and(|(_, current)| Arc::ptr_eq(current, rejected))
        {
            state.session = None;
        }
    }

    /// Return a current session, enrolling the device if needed.
    pub async fn current(&self, host_user_token: Option<&str>) -> SdkResult<Arc<DeviceSession>> {
        self.session(host_user_token, None).await
    }

    /// Obtains a fresh device proof if necessary and rejects operations on bound devices.
    #[cfg(feature = "updates")]
    pub(crate) async fn anonymous(&self) -> SdkResult<Arc<DeviceSession>> {
        let receipt = self.current(None).await?;
        if receipt.user_ref().is_some() {
            return Err(crate::SdkError::api_failure(
                9011,
                "native authentication requires an anonymous device".into(),
            ));
        }
        Ok(receipt)
    }

    /// Serializes a native login exchange with other reads and writes of the device receipt.
    #[cfg(feature = "updates")]
    pub(crate) async fn bind_native<F>(
        &self,
        sdk: &MpSdk,
        anonymous: Arc<DeviceSession>,
        exchange: impl FnOnce(Arc<DeviceSession>) -> F,
    ) -> SdkResult<Arc<DeviceSession>>
    where
        F: std::future::Future<Output = SdkResult<OauthDeviceSessionResponse>>,
    {
        let mut state = self.state.lock().await;
        sdk.ensure_open()?;
        if !state
            .session
            .as_ref()
            .is_some_and(|(binding, current)| binding.is_none() && Arc::ptr_eq(&anonymous, current))
        {
            return Err(missing_binding());
        }
        // A cancellation or an unconfirmed response can leave the anonymous session revoked.
        state.session = None;
        let requested_at = Instant::now();
        let reply = match exchange(anonymous.clone()).await {
            Err(error)
                if error
                    .api_code()
                    .is_some_and(|code| !matches!(code, 1000 | 1003) && !rejected_device(code)) =>
            {
                state.session = Some((None, anonymous));
                return Err(error);
            }
            result => result?,
        };
        let receipt = DeviceSession::parse(reply, requested_at, true)?;
        if receipt.token() == anonymous.token() {
            return Err(invalid_receipt("device session"));
        }
        sdk.ensure_open()?;
        state.session = Some((None, receipt.clone()));
        Ok(receipt)
    }

    /// Shares the registered signing port with the platform IM proof exchange.
    #[cfg(all(feature = "updates", feature = "im"))]
    pub(crate) fn signer(&self) -> Arc<dyn DeviceSigner> {
        self.signer.clone()
    }

    /// Borrow or renew the currently bound account without taking a new host identity.
    #[cfg(feature = "updates")]
    pub(crate) async fn current_bound(&self, user_ref: &str) -> SdkResult<Arc<DeviceSession>> {
        let sdk = self
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        sdk.ensure_open()?;
        let mut state = self.state.lock().await;
        sdk.ensure_open()?;
        let (host_user, session) = state.session.as_ref().ok_or_else(missing_binding)?;
        if session.user_ref() != Some(user_ref) {
            return Err(missing_binding());
        }
        if Instant::now() < session.renew_at {
            return Ok(session.clone());
        }
        let host_user = *host_user;
        state.session = None;
        let enrollment = self.enrollment(&sdk, &mut state).await?;
        let issued = self.issue(&sdk, &enrollment.device_key_ref, None).await;
        let receipt = match issued {
            Err(error) if host_user.is_some() && error.error_code() == 3414 => {
                drop(state);
                sdk.request_host_token_refresh();
                return Err(error);
            }
            outcome => outcome?,
        };
        if receipt.user_ref() != Some(user_ref) {
            return Err(missing_binding());
        }
        state.session = Some((host_user, receipt.clone()));
        Ok(receipt)
    }

    /// Replace a device session rejected with OAuth error 3414.
    pub async fn refresh_revoked(
        &self,
        rejected: &DeviceSession,
        host_user_token: Option<&str>,
    ) -> SdkResult<Arc<DeviceSession>> {
        self.session(host_user_token, Some(rejected)).await
    }

    /// Serialize issuance and let stale rejection notices observe a fresh receipt.
    async fn session(
        &self,
        host_user_token: Option<&str>,
        rejected: Option<&DeviceSession>,
    ) -> SdkResult<Arc<DeviceSession>> {
        let sdk = self
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        sdk.ensure_open()?;
        let host_user = host_user_token
            .map(|token| {
                OpaqueToken::presented_hash(TokenPrefix::HostUser, token)
                    .ok_or_else(|| SdkError::AuthenticationError("invalid host user token".into()))
            })
            .transpose()?;
        let mut state = self.state.lock().await;
        sdk.ensure_open()?;
        if let Some((binding, session)) = &state.session {
            if rejected.is_some() && binding != &host_user {
                return Err(SdkError::AuthenticationError(
                    "device session belongs to an earlier host binding".into(),
                ));
            }
            let same_receipt = rejected.is_some_and(|old| std::ptr::eq(old, Arc::as_ref(session)));
            if binding == &host_user && !same_receipt && Instant::now() < session.renew_at {
                return Ok(Arc::clone(session));
            }
        }
        state.session = None;
        let enrollment = self.enrollment(&sdk, &mut state).await?;
        let session = self
            .issue(&sdk, &enrollment.device_key_ref, host_user_token)
            .await?;
        state.session = Some((host_user, Arc::clone(&session)));
        Ok(session)
    }

    /// Return the cached manifest credential, enrolling the device if needed.
    pub async fn initial_manifest(&self) -> SdkResult<Arc<ManifestCredential>> {
        let sdk = self
            .sdk
            .upgrade()
            .ok_or(crate::SdkError::not_initialized())?;
        sdk.ensure_open()?;
        let mut state = self.state.lock().await;
        let enrollment = self.enrollment(&sdk, &mut state).await?;
        Ok(Arc::clone(&enrollment.manifest))
    }

    /// Get the manifest token provider for the same Ed25519 device.
    pub fn manifest_tokens(&self) -> ManifestTokenProvider<'_> {
        ManifestTokenProvider { device: self }
    }

    /// Publish one registration receipt after validating the public reference and token.
    async fn enrollment<'a>(
        &self,
        sdk: &MpSdk,
        state: &'a mut State,
    ) -> SdkResult<&'a mut Enrollment> {
        sdk.ensure_open()?;
        if state.enrollment.is_none() {
            let receipt = sdk.post_host::<DistDeviceRegister>(&self.metadata).await?;
            let manifest = ManifestCredential::parse(
                receipt.manifest_token,
                &receipt.manifest_token_expires_at,
            )?;
            if PublicIdKind::DeviceKey
                .decode(&receipt.device_key_ref)
                .is_none()
            {
                return Err(invalid_receipt("device registration"));
            }
            state.enrollment = Some(Enrollment {
                device_key_ref: receipt.device_key_ref,
                manifest,
            });
        }
        Ok(state.enrollment.as_mut().expect("registration was cached"))
    }

    /// Sign the raw challenge with the HTTPS issuer authority used by the server.
    async fn issue(
        &self,
        sdk: &MpSdk,
        device_key_ref: &str,
        host_user_token: Option<&str>,
    ) -> SdkResult<Arc<DeviceSession>> {
        let requested_at = Instant::now();
        let challenge = sdk
            .post_host::<OauthDeviceChallenge>(&OauthDeviceChallengeRequest {
                device_key_ref: device_key_ref.to_owned(),
            })
            .await?;
        let mut raw = [0; 32];
        let size = URL_SAFE_NO_PAD
            .decode_slice(&challenge.challenge, &mut raw)
            .map_err(|_| invalid_receipt("device challenge"))?;
        let lifetime = u64::try_from(challenge.expires_in)
            .ok()
            .filter(|lifetime| (1..=CHALLENGE_TTL).contains(lifetime))
            .ok_or_else(|| invalid_receipt("device challenge"))?;
        if size != raw.len() {
            return Err(invalid_receipt("device challenge"));
        }
        let name = sdk
            .auth_issuer()
            .host_str()
            .expect("validated Auth origin has a host");
        let issuer = format!("https://{name}");
        let mut message = raw.to_vec();
        message.extend_from_slice(issuer.as_bytes());
        let expires = Duration::from_secs(lifetime);
        let remaining = expires.saturating_sub(requested_at.elapsed());
        let signature = crate::time::timeout(remaining, self.signer.sign(&message))
            .await
            .map_err(|_| crate::SdkError::timeout())??;
        if requested_at.elapsed() >= expires {
            return Err(crate::SdkError::timeout());
        }
        let body = ProofRequest(OauthDeviceSessionRequest {
            challenge: challenge.challenge,
            device_key_ref: device_key_ref.to_owned(),
            host_user_token: host_user_token.map(str::to_owned),
            signature: URL_SAFE_NO_PAD.encode(signature),
        });
        let requested_at = Instant::now();
        let response = sdk.post_host::<OauthDeviceSession>(&body.0).await?;
        DeviceSession::parse(response, requested_at, host_user_token.is_some())
    }
}

struct ProofRequest(OauthDeviceSessionRequest);

impl Drop for ProofRequest {
    /// Clear copies of the host token and proof on success, failure or cancellation.
    fn drop(&mut self) {
        self.0.host_user_token.zeroize();
        self.0.signature.zeroize();
    }
}

/// Report a protocol error without embedding the server's credential material.
fn invalid_receipt(stage: &'static str) -> SdkError {
    SdkError::SerializationError(format!("invalid platform {stage} receipt"))
}

/// Reject an operation whose app account no longer matches the device binding.
#[cfg(feature = "updates")]
fn missing_binding() -> SdkError {
    crate::SdkError::api_failure(
        9011,
        "application account is no longer bound to the device".into(),
    )
}
