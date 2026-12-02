//! PKCE grants for the developer client of an authorized mini-program launch.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
pub use mp_contract::OauthAuthorizeResponseConsent as ConsentPrompt;
use mp_contract::{
    MethodSpec, OauthAuthorize, OauthAuthorizeConsent, OauthAuthorizeConsentRequest,
    OauthAuthorizeConsentResponse, OauthAuthorizeRequest, OauthAuthorizeResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    app_session::AppSession,
    app_token::{
        auth_rejected, decode, invalid_receipt, normalize_scopes, pkce_proof, post, CODE_TTL_MAX,
    },
    device_session::DeviceSession,
    MpSdk, SdkResult,
};

/// The trusted host's decision, limited to scopes actually displayed for this request.
#[derive(Deserialize, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConsentDecision {
    Deny,
    Approve { granted_scopes: Vec<String> },
}

/// Prompts in trusted host UI. A dropped future means the application can no longer use the result.
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait ConsentUi: Send + Sync {
    /// Presents only the issuer's approved display data, without credentials or the consent reference.
    async fn decide(&self, prompt: ConsentPrompt) -> SdkResult<ConsentDecision>;
}

/// Controls whether a developer grant may show host UI.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Prompt {
    None,
    #[default]
    Consent,
}

/// A one-time developer grant to send to the developer's server.
pub struct AuthorizeResult {
    code: Zeroizing<String>,
    verifier: Zeroizing<String>,
    pub granted_scopes: Vec<String>,
    pub expires_in: i64,
}

impl AuthorizeResult {
    /// Borrows the short-lived developer authorization code.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// Borrows the independent PKCE proof needed to redeem this grant.
    pub fn code_verifier(&self) -> &str {
        &self.verifier
    }
}

impl AppSession {
    /// Gets a one-time grant for the developer client bound to this exact app launch.
    pub async fn authorize(&self, scopes: &[&str], prompt: Prompt) -> SdkResult<AuthorizeResult> {
        let scopes = normalize_scopes(scopes)?;
        let (sdk, user) = self.oauth_context(&scopes)?;
        sdk.ensure_open()?;
        let lifetime = self.lifetime(&sdk)?;
        let operation = async {
            let device = sdk.device_sessions()?.current_bound(&user).await?;
            self.oauth_context(&scopes)?;
            let (verifier, challenge) = pkce_proof()?;
            let response: OauthAuthorizeResponse = auth_json(
                &sdk,
                &device,
                OauthAuthorize::PATH,
                &OauthAuthorizeRequest {
                    client_id: self.namespace().app_id().to_owned(),
                    scope: scopes.join(" "),
                    code_challenge: challenge,
                    code_challenge_method: Some("S256".into()),
                    prompt: matches!(prompt, Prompt::None).then(|| "none".into()),
                    nonce: None,
                    state: None,
                    redirect_uri: None,
                },
            )
            .await?;
            self.oauth_context(&scopes)?;
            let result = match response.status.as_str() {
                "code" => {
                    authorize_result(response.code, response.expires_in, scopes.clone(), verifier)
                }
                "login_required" => Err(auth_rejected(9011)),
                "consent_required" if matches!(prompt, Prompt::Consent) => {
                    let consent = response.consent.ok_or_else(invalid_receipt)?;
                    let reference =
                        Zeroizing::new(response.consent_ref.ok_or_else(invalid_receipt)?);
                    let response =
                        submit_consent(self, &sdk, &device, &scopes, consent, reference).await?;
                    let granted = response.granted_scopes.ok_or_else(invalid_receipt)?;
                    if response.status != "code" || !is_subset(&granted, &scopes) {
                        return Err(invalid_receipt());
                    }
                    authorize_result(response.code, response.expires_in, granted, verifier)
                }
                "consent_required" => Err(auth_rejected(3413)),
                _ => Err(invalid_receipt()),
            }?;
            self.oauth_context(&scopes)?;
            lifetime.check()?;
            Ok(result)
        };
        tokio::select! {
            biased;
            () = lifetime.ended() => lifetime.check().and(Err(auth_rejected(9011))),
            result = operation => result,
        }
    }
}

/// Confirms a partial approval or consumes a denied prompt through the same bound device session.
async fn submit_consent(
    app: &AppSession,
    sdk: &MpSdk,
    device: &DeviceSession,
    requested: &[String],
    prompt: ConsentPrompt,
    mut reference: Zeroizing<String>,
) -> SdkResult<OauthAuthorizeConsentResponse> {
    let mut id = [0u8; 16];
    if reference.len() != 22
        || URL_SAFE_NO_PAD
            .decode_slice(reference.as_str(), &mut id)
            .ok()
            != Some(16)
    {
        return Err(invalid_receipt());
    }
    let displayed: Vec<String> = prompt
        .scopes
        .iter()
        .map(|scope| scope.scope.clone())
        .collect();
    if displayed.is_empty() || !is_subset(&displayed, requested) {
        return Err(invalid_receipt());
    }
    let ui = sdk.consent_ui.as_ref().ok_or_else(|| auth_rejected(3413))?;
    let decision = ui.decide(prompt).await?;
    app.oauth_context(requested)?;
    let (decision, granted_scopes) = match decision {
        ConsentDecision::Deny => ("deny", Vec::new()),
        ConsentDecision::Approve { granted_scopes } if is_subset(&granted_scopes, &displayed) => {
            ("approve", granted_scopes)
        }
        ConsentDecision::Approve { .. } => return Err(auth_rejected(3412)),
    };
    let mut request = OauthAuthorizeConsentRequest {
        consent_ref: std::mem::take(&mut *reference),
        decision: decision.into(),
        granted_scopes,
    };
    let encoded = serde_json::to_vec(&request)
        .map(Zeroizing::new)
        .map_err(|_| invalid_receipt());
    request.consent_ref.zeroize();
    let response: OauthAuthorizeConsentResponse =
        auth_body(sdk, device, OauthAuthorizeConsent::PATH, encoded?).await?;
    if decision == "deny" {
        if response.status != "denied"
            || response.code.is_some()
            || response.granted_scopes.is_some()
        {
            return Err(invalid_receipt());
        }
        return Err(auth_rejected(9003));
    }
    Ok(response)
}

/// Validates a unique, exact subset of names already accepted by the SDK.
fn is_subset(scopes: &[String], known: &[String]) -> bool {
    scopes.len() <= known.len()
        && scopes
            .iter()
            .enumerate()
            .all(|(index, scope)| known.contains(scope) && !scopes[..index].contains(scope))
}

/// Ensures a result is a bounded one-time grant before returning its code and verifier.
fn authorize_result(
    code: Option<String>,
    ttl: Option<i64>,
    granted_scopes: Vec<String>,
    verifier: Zeroizing<String>,
) -> SdkResult<AuthorizeResult> {
    let code = code
        .map(Zeroizing::new)
        .filter(|code| OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code).is_some())
        .ok_or_else(invalid_receipt)?;
    let expires_in = ttl
        .filter(|ttl| (1..=CODE_TTL_MAX).contains(ttl))
        .ok_or_else(invalid_receipt)?;
    Ok(AuthorizeResult {
        code,
        verifier,
        expires_in,
        granted_scopes,
    })
}

#[derive(Deserialize)]
struct Envelope<T> {
    code: i32,
    data: Option<T>,
}

/// Posts a typed OAuth request without exposing the device credential to the mini-program.
async fn auth_json<T: DeserializeOwned>(
    sdk: &MpSdk,
    device: &DeviceSession,
    path: &str,
    body: &impl Serialize,
) -> SdkResult<T> {
    let body = Zeroizing::new(serde_json::to_vec(body).map_err(|_| invalid_receipt())?);
    auth_body(sdk, device, path, body).await
}

/// Reads a typed success envelope and retains only the platform code on rejection.
async fn auth_body<T: DeserializeOwned>(
    sdk: &MpSdk,
    device: &DeviceSession,
    path: &str,
    body: Zeroizing<Vec<u8>>,
) -> SdkResult<T> {
    let (status, body) = post(sdk, device, path, "application/json", body).await?;
    let response: Envelope<T> = decode(status, &body)?;
    if response.code != 0 {
        return Err(auth_rejected(response.code));
    }
    response.data.ok_or_else(invalid_receipt)
}
