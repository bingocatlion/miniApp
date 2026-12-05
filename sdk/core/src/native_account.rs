//! Account authentication for trusted platform hosts.

use std::{sync::Arc, time::Duration};

use mp_contract::{MethodSpec, OauthNativeLogin, OauthNativeOtp, OauthNativeRegister};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::{
    app_token,
    device_session::{rejected_device, DeviceSession},
    readiness::AccountState,
    HostIdentity, MpSdk, SdkError, SdkResult,
};

const CODE_TTL: u64 = 600;

/// Whether a verification code can be used for registration or sign-in.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeOtpPurpose {
    /// Use the code when creating an account.
    Register,
    /// Use the code when signing in to an existing account.
    Login,
}

/// The account identifier type required by the registration endpoint.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeLoginIdKind {
    /// Email address.
    Email,
    /// Phone number with a country code.
    Phone,
}

/// One proof for an existing platform account.
pub enum NativeLoginProof<'a> {
    /// Account password.
    Password(&'a str),
    /// Verification code issued for login.
    Otp(&'a str),
}

/// A trusted host's account operations on its current device.
pub struct NativeAccountProvider<'a>(&'a MpSdk);

impl MpSdk {
    /// Get the account provider for a platform-native host.
    pub fn native_account(&self) -> SdkResult<NativeAccountProvider<'_>> {
        self.ensure_open()?;
        if self.identity != HostIdentity::Native {
            return Err(SdkError::ConfigurationError(
                "host uses mapped accounts".into(),
            ));
        }
        Ok(NativeAccountProvider(self))
    }
}

impl NativeAccountProvider<'_> {
    /// Request a scoped verification code and return its time to live.
    pub async fn request_code(
        &self,
        login_id: &str,
        purpose: NativeOtpPurpose,
    ) -> SdkResult<Duration> {
        let sdk = self.0;
        let gate = sdk.bindings.device_gate();
        let _turn = gate.lock().await;
        let device = self.anonymous().await?;
        let receipt = self
            .post::<OauthNativeOtp, _>(&device, &CodeRequest { login_id, purpose })
            .await;
        let receipt: CodeReceipt = match receipt {
            Err(error) if rejected_device(error.error_code()) => {
                sdk.device_sessions()?.retire(&device).await;
                return Err(error);
            }
            result => result?,
        };
        let ttl = u64::try_from(receipt.expires_in)
            .ok()
            .filter(|ttl| (1..=CODE_TTL).contains(ttl))
            .ok_or_else(app_token::invalid_receipt)?;
        Ok(Duration::from_secs(ttl))
    }

    /// Register an account and return the platform user reference.
    pub async fn register(
        &self,
        login_id: &str,
        kind: NativeLoginIdKind,
        password: &str,
        otp: &str,
    ) -> SdkResult<String> {
        self.authenticate::<OauthNativeRegister>(&Registration {
            login_id,
            login_id_kind: kind,
            password,
            otp,
        })
        .await
    }

    /// Sign in and return the platform user reference.
    pub async fn login(&self, login_id: &str, proof: NativeLoginProof<'_>) -> SdkResult<String> {
        let request = match proof {
            NativeLoginProof::Password(password) => LoginRequest::Password { login_id, password },
            NativeLoginProof::Otp(otp) => LoginRequest::Otp { login_id, otp },
        };
        self.authenticate::<OauthNativeLogin>(&request).await
    }

    /// Applies the Auth receipt atomically relative to app binding and host logout.
    async fn authenticate<M: MethodSpec>(
        &self,
        request: &(impl Serialize + Sync),
    ) -> SdkResult<String> {
        let sdk = self.0;
        let gate = sdk.bindings.device_gate();
        let _turn = gate.lock().await;
        let anonymous = self.anonymous().await?;
        let receipt = sdk
            .device_sessions()?
            .bind_native(sdk, anonymous, |device| async move {
                self.post::<M, _>(&device, request).await
            })
            .await?;
        let user = receipt
            .user_ref()
            .ok_or_else(app_token::invalid_receipt)?
            .to_owned();
        sdk.set_account_state(AccountState::Authenticated);
        Ok(user)
    }

    /// Revokes prior account authority whenever fresh device proof reports no user.
    async fn anonymous(&self) -> SdkResult<Arc<DeviceSession>> {
        let sdk = self.0;
        let receipt = sdk.device_sessions()?.anonymous().await?;
        let _launches = sdk.launch_gate.lock().await;
        sdk.ensure_open()?;
        let was_bound = sdk.bindings.clear_account()?;
        if was_bound || sdk.readiness().account != AccountState::Unbound {
            sdk.tickets.revoke_all()?;
            sdk.set_account_state(AccountState::Unbound);
            sdk.clear_app_credentials(None).await?;
        }
        Ok(receipt)
    }

    /// Sends credentials only to the configured Auth origin without automatic replay.
    async fn post<M: MethodSpec, T: DeserializeOwned>(
        &self,
        device: &DeviceSession,
        request: &impl Serialize,
    ) -> SdkResult<T> {
        let sdk = self.0;
        sdk.ensure_open()?;
        tracing::debug!(method = M::ID, "sending native account request");
        tokio::select! {
            biased;
            _ = sdk.closing().cancelled() => Err(crate::SdkError::operation_cancelled()),
            response = app_token::auth_json(sdk, device, M::PATH, request) => response,
        }
    }
}

#[derive(Serialize)]
struct CodeRequest<'a> {
    login_id: &'a str,
    purpose: NativeOtpPurpose,
}

#[derive(Serialize)]
struct Registration<'a> {
    login_id: &'a str,
    login_id_kind: NativeLoginIdKind,
    password: &'a str,
    otp: &'a str,
}

#[derive(Serialize)]
#[serde(untagged)]
enum LoginRequest<'a> {
    Password {
        login_id: &'a str,
        password: &'a str,
    },
    Otp {
        login_id: &'a str,
        otp: &'a str,
    },
}

#[derive(Deserialize)]
struct CodeReceipt {
    expires_in: i64,
}
