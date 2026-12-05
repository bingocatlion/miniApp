//! Trusted native account operations and consent over the existing host callback port.

use std::sync::Arc;

use mp_sdk_core::{
    developer_auth::{ConsentDecision, ConsentPrompt, ConsentUi},
    native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose},
    MpSdk, SdkError, SdkResult,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use super::{sdk_error, RealKernel};
use crate::{
    callbacks::Completion, error::FfiError, ports::HostPorts,
    threading::mark_current_thread_as_blocking_pool,
};

const CONSENT_PORT: &str = "auth.consent";

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    RequestCode {
        login_id: String,
        purpose: NativeOtpPurpose,
    },
    Register {
        login_id: String,
        kind: NativeLoginIdKind,
        password: String,
        otp: String,
    },
    Login {
        login_id: String,
        proof: LoginProof,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum LoginProof {
    Password { password: String },
    Otp { otp: String },
}

/// Dispatches a host request without doing network or credential work on the foreign thread.
pub(super) fn invoke(kernel: &RealKernel, request_json: String, done: Completion) {
    let state = kernel.state.clone();
    let request_json = Zeroizing::new(request_json);
    kernel.runtime.handle().spawn(async move {
        let result = tokio::select! {
            biased;
            () = state.stopped.cancelled() => Err(FfiError::not_initialized()),
            result = execute(&state.sdk, &request_json) => result,
        };
        match result {
            Ok(result) => done.resolve(&result.to_string()),
            Err(error) => done.reject_err(&error),
        }
    });
}

/// Parses exactly one proof and returns only the public account reference or code lifetime.
async fn execute(sdk: &MpSdk, body: &str) -> Result<Value, FfiError> {
    let request: Request = serde_json::from_str(body)
        .map_err(|_| FfiError::invalid_with_reason("invalid_native_account_request"))?;
    let account = sdk.native_account().map_err(sdk_error)?;
    match request {
        Request::RequestCode { login_id, purpose } => {
            let ttl = account
                .request_code(&login_id, purpose)
                .await
                .map_err(sdk_error)?;
            Ok(json!({ "expires_in": ttl.as_secs() }))
        }
        Request::Register {
            login_id,
            kind,
            password,
            otp,
        } => {
            let password = Zeroizing::new(password);
            let otp = Zeroizing::new(otp);
            let user = account
                .register(&login_id, kind, &password, &otp)
                .await
                .map_err(sdk_error)?;
            Ok(json!({ "user_ref": user }))
        }
        Request::Login { login_id, proof } => {
            let user = match proof {
                LoginProof::Password { password } => {
                    let password = Zeroizing::new(password);
                    account
                        .login(&login_id, NativeLoginProof::Password(&password))
                        .await
                }
                LoginProof::Otp { otp } => {
                    let otp = Zeroizing::new(otp);
                    account.login(&login_id, NativeLoginProof::Otp(&otp)).await
                }
            }
            .map_err(sdk_error)?;
            Ok(json!({ "user_ref": user }))
        }
    }
}

pub(super) struct PortConsent {
    ports: Arc<dyn HostPorts>,
    stopped: CancellationToken,
}

impl PortConsent {
    /// Retains the host ports and the owning instance's cancellation signal.
    pub(super) fn new(ports: Arc<dyn HostPorts>, stopped: CancellationToken) -> Self {
        Self { ports, stopped }
    }
}

#[async_trait::async_trait]
impl ConsentUi for PortConsent {
    /// Sends only display data to the trusted host and waits on the blocking pool.
    async fn decide(&self, prompt: ConsentPrompt) -> SdkResult<ConsentDecision> {
        let body = serde_json::to_string(&prompt)
            .map_err(|_| SdkError::Internal("invalid consent display data".into()))?;
        let ports = self.ports.clone();
        let stopped = self.stopped.clone();
        tokio::task::spawn_blocking(move || {
            mark_current_thread_as_blocking_pool();
            if stopped.is_cancelled() {
                return Err(mp_sdk_core::SdkError::not_initialized());
            }
            let decision = match ports.call(CONSENT_PORT, &body) {
                Ok(None) => return Err(consent_error(3413)),
                Err(error) if error.code == 9012 => return Err(consent_error(3413)),
                Err(error) => return Err(consent_error(error.code)),
                Ok(Some(decision)) => decision,
            };
            serde_json::from_str(&decision).map_err(|_| consent_error(3412))
        })
        .await
        .map_err(|_| SdkError::Internal("consent host worker stopped".into()))?
    }
}

/// Preserves the host's rejection code without reflecting foreign response text.
fn consent_error(code: i32) -> SdkError {
    mp_sdk_core::SdkError::api_failure(
        code,
        "native consent port did not approve the request".into(),
    )
}
