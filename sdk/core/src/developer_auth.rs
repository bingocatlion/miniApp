//! Authorization and identity operations for an authorized mini-program launch.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
pub use mp_contract::OauthAuthorizeResponseConsent as ConsentPrompt;
use mp_contract::{
    MethodSpec, OauthAuthorize, OauthAuthorizeConsent, OauthAuthorizeConsentRequest,
    OauthAuthorizeConsentResponse, OauthAuthorizeRequest, OauthAuthorizeResponse, OauthUserinfo,
    OpenAuthorizationsList, OpenAuthorizationsRevoke, OpenAuthorizationsRevokeResponse,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    app_session::AppSession,
    app_token::{
        auth_body, auth_json, auth_rejected, decode, decode_envelope, invalid_receipt,
        normalize_scopes, pkce_proof, CODE_TTL_MAX,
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

/// Fields released by UserInfo for one authorized application.
#[derive(Deserialize)]
pub struct UserInfo {
    #[serde(rename = "sub")]
    pub openid: String,
    pub unionid: Option<String>,
    #[serde(rename = "name")]
    pub nickname: Option<String>,
    #[serde(rename = "picture")]
    pub avatar_url: Option<String>,
    pub locale: Option<String>,
    pub phone_number: Option<String>,
    pub email: Option<String>,
}

/// A persisted authorization for the current bound application.
#[derive(Deserialize)]
pub struct Authorization {
    pub id: uuid::Uuid,
    pub scopes: Vec<String>,
    pub granted_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Deserialize)]
struct AuthorizationPage {
    items: Vec<AppAuthorization>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct AppAuthorization {
    app_id: String,
    #[serde(flatten)]
    authorization: Authorization,
}

impl AuthorizationPage {
    /// Validates the app view before passing the receipt to the caller.
    fn into_app(self, app_id: &str) -> SdkResult<Vec<Authorization>> {
        if self.next_cursor.is_some()
            || self.items.len() > 1
            || self.items.iter().any(|item| item.app_id != app_id)
        {
            return Err(invalid_receipt());
        }
        Ok(self
            .items
            .into_iter()
            .map(|item| item.authorization)
            .collect())
    }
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
    /// Revokes a receipt for this application and retires its local OAuth grants.
    pub async fn revoke_authorization(&self, id: uuid::Uuid) -> SdkResult<()> {
        let path = format!(
            "/v1/open{}",
            OpenAuthorizationsRevoke::PATH.replace("{id}", &id.to_string())
        );
        self.with_app_access(
            &["openid"],
            &path,
            Some("view=app"),
            |sdk, url, bearer| async move {
                let gate = sdk.bindings.oauth_gate(self)?;
                let mut pending = gate.write().await;
                self.oauth_context(&[])?;
                let origin = sdk.auth();
                let headers = [("authorization", bearer.as_str())];
                #[cfg(not(target_arch = "wasm32"))]
                let reply = origin.delete(url, &headers, sdk.runtime()).await?;
                #[cfg(target_arch = "wasm32")]
                let reply = origin.delete(url, &headers).await?;
                let result =
                    decode_envelope::<OpenAuthorizationsRevokeResponse>(reply.status, &reply.body)
                        .map(|_| ());
                if result.is_ok()
                    || result
                        .as_ref()
                        .is_err_and(|error| error.error_code() == 3414)
                {
                    *pending = true;
                    sdk.bindings.clear_oauth_tokens(self)?;
                    self.publish_auth_revocation(&sdk);
                    self.finish_oauth_cleanup(&sdk, &mut pending).await?;
                }
                result
            },
        )
        .await
    }

    /// Lists the active authorization receipts for this bound application.
    pub async fn get_authorizations(&self) -> SdkResult<Vec<Authorization>> {
        // Use the open prefix directly to keep console routes out of native SDK artifacts.
        let path = format!("/v1/open{}", OpenAuthorizationsList::PATH);
        let page: AuthorizationPage = self
            .get_with_app_access(&["openid"], &path, Some("view=app"), decode_envelope)
            .await?;
        page.into_app(self.namespace().app_id())
    }

    /// Reads application-scoped user information via the issuer's UserInfo route.
    pub async fn get_user_info(&self, with_scopes: &[&str]) -> SdkResult<UserInfo> {
        if with_scopes
            .iter()
            .any(|scope| !matches!(*scope, "openid" | "profile" | "unionid" | "phone" | "email"))
        {
            return Err(auth_rejected(3412));
        }
        let mut scopes = vec!["openid"];
        scopes.extend(
            with_scopes
                .iter()
                .copied()
                .filter(|scope| *scope != "openid"),
        );
        let mut claims: UserInfo = self
            .get_with_app_access(&scopes, OauthUserinfo::PATH, None, decode)
            .await?;
        claims.retain_requested(with_scopes)?;
        Ok(claims)
    }

    /// Reads from the trusted issuer using only the SDK application bearer.
    async fn get_with_app_access<T>(
        &self,
        scopes: &[&str],
        path: &str,
        query: Option<&str>,
        decode_reply: impl Fn(u16, &[u8]) -> SdkResult<T>,
    ) -> SdkResult<T> {
        let decode_reply = &decode_reply;
        self.with_app_access(scopes, path, query, |sdk, url, bearer| async move {
            let origin = sdk.auth();
            let headers = [("authorization", bearer.as_str())];
            #[cfg(not(target_arch = "wasm32"))]
            let reply = origin.get(url, &headers, sdk.runtime()).await?;
            #[cfg(target_arch = "wasm32")]
            let reply = origin.get(url, &headers).await?;
            decode_reply(reply.status, &reply.body)
        })
        .await
    }

    /// Runs a request against the configured issuer within the bound launch lifetime.
    pub(crate) async fn with_app_access<T, F>(
        &self,
        scopes: &[&str],
        path: &str,
        query: Option<&str>,
        mut send: impl FnMut(std::sync::Arc<MpSdk>, url::Url, Zeroizing<String>) -> F,
    ) -> SdkResult<T>
    where
        F: std::future::Future<Output = SdkResult<T>>,
    {
        let approved = normalize_scopes(scopes)?;
        let (sdk, _) = self.oauth_context(&approved)?;
        let lifetime = self.lifetime(&sdk)?;
        let provider = self.token_provider(scopes)?;
        let operation = async {
            let mut url = sdk.auth().url().clone();
            url.set_path(path);
            url.set_query(query);
            let mut receipt = provider.current().await?;
            let mut retried = false;
            let data = loop {
                self.oauth_context(&approved)?;
                let bearer = Zeroizing::new(format!("Bearer {}", receipt.access_token()));
                match send(sdk.clone(), url.clone(), bearer).await {
                    Err(error) if error.error_code() == 1101 && !retried => {
                        receipt = provider.refresh_expired(&receipt).await?;
                        retried = true;
                    }
                    outcome => break outcome?,
                }
            };
            self.oauth_context(&approved)?;
            lifetime.check()?;
            Ok(data)
        };
        tokio::select! {
            biased;
            () = lifetime.ended() => lifetime.check().and(Err(auth_rejected(9010))),
            result = operation => result,
        }
    }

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

impl UserInfo {
    /// Enforces caller-side projection even if an issuer response includes extra fields.
    fn retain_requested(&mut self, scopes: &[&str]) -> SdkResult<()> {
        if self.openid.is_empty() {
            return Err(invalid_receipt());
        }
        if !scopes.contains(&"profile") {
            self.nickname = None;
            self.avatar_url = None;
            self.locale = None;
        }
        if !scopes.contains(&"unionid") {
            self.unionid = None;
        }
        if !scopes.contains(&"phone") {
            self.phone_number = None;
        }
        if !scopes.contains(&"email") {
            self.email = None;
        }
        Ok(())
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
