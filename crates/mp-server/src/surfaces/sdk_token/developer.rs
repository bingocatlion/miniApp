//! Form and credential handling for registered OAuth clients.

use std::sync::Arc;

use actix_web::{http::header, middleware::DefaultHeaders, web, HttpRequest};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use mp_contract::{
    server::{mount_scoped_form, Handle},
    HttpMethod, MethodSpec, OauthToken, OauthTokenResponse, Surface,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{
    grant_error, identity::issue_identity_token, parse_scopes, pkce_challenge, unavailable,
    TokenEndpointError, TokenForm,
};
use crate::{
    errors::{ErrorCode, JsonApiError},
    monitoring::oauth_metrics::OAuthGrantKind,
    repository::{
        diesel_impl::sdk_token::{
            exchange_developer_grant, DeveloperExchange, DeveloperExchangeRequest,
            DeveloperGrantOutcome, DeveloperProof, IdentityReceipt,
        },
        RepositoryError,
    },
    surfaces::{issuer_host::request_host, oauth_jwks::JwksRuntime},
};

#[derive(Deserialize, Serialize)]
struct DeveloperForm {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    client_assertion: Option<String>,
    client_assertion_type: Option<String>,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    scope: Option<String>,
    refresh_token: Option<String>,
}

/// Reuses the catalog identity with a typed form to reject duplicate credential fields.
struct DeveloperFormMethod;

impl MethodSpec for DeveloperFormMethod {
    const ID: &'static str = OauthToken::ID;
    const METHOD: HttpMethod = OauthToken::METHOD;
    const PATH: &'static str = OauthToken::PATH;
    const SURFACE: Surface = OauthToken::SURFACE;
    const IDEMPOTENT: bool = OauthToken::IDEMPOTENT;
    const PATH_PARAMS: &'static [&'static str] = OauthToken::PATH_PARAMS;
    type Req = DeveloperForm;
    type Resp = OauthTokenResponse;
}

/// Mounts the confidential form after the Device-specific route at the same catalog path.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_scoped_form::<DeveloperFormMethod, _, _, _>(
        cfg,
        prefix,
        DeveloperGrant,
        TokenForm,
        8192,
        |resource| {
            resource.wrap(
                DefaultHeaders::new()
                    .add((header::CACHE_CONTROL, "no-store"))
                    .add((header::PRAGMA, "no-cache")),
            )
        },
    );
}

#[derive(Clone, Copy)]
struct DeveloperGrant;

impl Handle<DeveloperFormMethod> for DeveloperGrant {
    type Error = TokenEndpointError;

    /// Observes the final rejection after the selected confidential grant finishes.
    async fn handle(
        &self,
        request: HttpRequest,
        _path: Vec<String>,
        form: DeveloperForm,
    ) -> Result<OauthTokenResponse, Self::Error> {
        let grant = OAuthGrantKind::from_form(form.grant_type.as_deref());
        Self::exchange(&request, form)
            .await
            .inspect_err(|error| error.observe(&request, grant))
    }
}

impl DeveloperGrant {
    /// Authenticates the client before processing either confidential grant.
    async fn exchange(
        request: &HttpRequest,
        mut form: DeveloperForm,
    ) -> Result<OauthTokenResponse, TokenEndpointError> {
        let credential = Arc::new(credentials(request, &mut form)?);
        let host = request_host(request).ok_or_else(invalid_client)?;
        let runtime = request
            .app_data::<web::Data<JwksRuntime>>()
            .cloned()
            .ok_or_else(unavailable)?;
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).map_err(|_| unavailable())?;
        let refresh =
            OpaqueToken::generate(TokenPrefix::RefreshToken).map_err(|_| unavailable())?;
        let access_hash = access.hash();
        let refresh_hash = refresh.hash();
        let proof = form.proof();
        let exchange = |identity: Option<Arc<IdentityReceipt>>| {
            let runtime = runtime.clone();
            let credential = credential.clone();
            let host = host.clone();
            let proof = proof.clone();
            async move {
                web::block(move || {
                    let (pool, clock, base_domain) = runtime.authority();
                    let mut conn = pool.get().map_err(RepositoryError::from)?;
                    exchange_developer_grant(
                        &mut conn,
                        DeveloperExchangeRequest {
                            host: &host,
                            base_domain,
                            client: &credential.id,
                            secret: &credential.secret,
                            method: credential.method,
                            proof,
                            access: &access_hash,
                            refresh: &refresh_hash,
                            identity: identity.as_deref(),
                        },
                        clock,
                    )
                })
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| {
                    tracing::warn!("developer token grant database failed");
                    unavailable()
                })
            }
        };
        let (result, id_token) = match exchange(None).await? {
            DeveloperExchange::Grant(DeveloperGrantOutcome::IdentityTokenRequired(context)) => {
                let signed =
                    issue_identity_token(request, runtime.clone(), &host, &credential.id, context)
                        .await?;
                (exchange(Some(signed.receipt)).await?, Some(signed.token))
            }
            result => (result, None),
        };
        match result {
            DeveloperExchange::InvalidClient => Err(invalid_client().into()),
            DeveloperExchange::Quota(quota) => Err(quota.into()),
            DeveloperExchange::Grant(outcome) => match outcome {
                DeveloperGrantOutcome::InvalidGrant(reason) => Err(grant_error(reason).into()),
                DeveloperGrantOutcome::CodeReused(_revoked) => {
                    #[cfg(feature = "redis-cache")]
                    super::evict_replayed_access(request, &_revoked).await;
                    Err(grant_error("code_reused").into())
                }
                DeveloperGrantOutcome::RedirectMismatch => {
                    Err(JsonApiError::new(ErrorCode::OAuthRedirectMismatch).into())
                }
                DeveloperGrantOutcome::InvalidScope => {
                    Err(JsonApiError::new(ErrorCode::OAuthInvalidScope).into())
                }
                DeveloperGrantOutcome::Revoked => {
                    Err(JsonApiError::new(ErrorCode::OAuthTokenRevoked).into())
                }
                DeveloperGrantOutcome::RefreshReuse(_revoked) => {
                    #[cfg(feature = "redis-cache")]
                    super::evict_replayed_access(request, &_revoked).await;
                    tracing::info!("developer refresh reuse revoked a token family");
                    Err(JsonApiError::new(ErrorCode::OAuthRefreshReuse).into())
                }
                DeveloperGrantOutcome::IdentityTokenRequired(_)
                | DeveloperGrantOutcome::IdentityUnavailable => Err(unavailable().into()),
                DeveloperGrantOutcome::Issued {
                    scopes,
                    offline,
                    expires_in,
                } => {
                    tracing::debug!(
                        scopes_count = scopes.len(),
                        offline,
                        "developer OAuth token issued"
                    );
                    Ok(OauthTokenResponse {
                        access_token: access.expose().to_owned(),
                        expires_in,
                        id_token: id_token.filter(|_| scopes.iter().any(|scope| scope == "openid")),
                        refresh_token: offline.then(|| refresh.expose().to_owned()),
                        scope: scopes.join(" "),
                        token_type: "Bearer".into(),
                    })
                }
            },
        }
    }
}

impl DeveloperForm {
    /// Converts grant credentials to hashes and separates the fields of each grant.
    fn proof(&mut self) -> Result<DeveloperProof, DeveloperGrantOutcome> {
        use DeveloperGrantOutcome as Outcome;
        let code = self.code.take().map(Zeroizing::new);
        let verifier = self.code_verifier.take().map(Zeroizing::new);
        let refresh = self.refresh_token.take().map(Zeroizing::new);
        match self.grant_type.as_deref() {
            Some("authorization_code") if refresh.is_none() && self.scope.is_none() => {
                let digest = code
                    .as_ref()
                    .and_then(|code| {
                        OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code)
                    })
                    .ok_or(Outcome::InvalidGrant("invalid_code"))?;
                Ok(DeveloperProof::Code {
                    digest,
                    challenge: verifier.as_ref().and_then(|value| pkce_challenge(value)),
                    redirect: self.redirect_uri.take(),
                })
            }
            Some("refresh_token")
                if code.is_none() && verifier.is_none() && self.redirect_uri.is_none() =>
            {
                let digest = refresh
                    .as_ref()
                    .and_then(|value| OpaqueToken::presented_hash(TokenPrefix::RefreshToken, value))
                    .ok_or(Outcome::InvalidGrant("invalid_refresh_token"))?;
                let scopes = self
                    .scope
                    .as_deref()
                    .map(parse_scopes)
                    .transpose()
                    .map_err(|_| Outcome::InvalidScope)?;
                Ok(DeveloperProof::Refresh { digest, scopes })
            }
            Some("authorization_code" | "refresh_token") => {
                Err(Outcome::InvalidGrant("unexpected_grant_fields"))
            }
            _ => Err(Outcome::InvalidGrant("unsupported_grant_type")),
        }
    }
}

struct ClientCredential {
    id: String,
    secret: Zeroizing<String>,
    method: &'static str,
}

/// Selects exactly one client authentication method and retains no duplicate raw secret.
fn credentials(
    request: &HttpRequest,
    form: &mut DeveloperForm,
) -> Result<ClientCredential, JsonApiError> {
    let id = form.client_id.take();
    let secret = form.client_secret.take().map(Zeroizing::new);
    let assertion = form.client_assertion.take().map(Zeroizing::new);
    let mut headers = request.headers().get_all(header::AUTHORIZATION);
    let presented = headers.next();
    if headers.next().is_some() || assertion.is_some() || form.client_assertion_type.is_some() {
        return Err(invalid_client());
    }
    let credential = if let Some(header) = presented {
        if secret.is_some() {
            return Err(invalid_client());
        }
        let header = header.to_str().map_err(|_| invalid_client())?;
        let (scheme, encoded) = header.split_once(' ').ok_or_else(invalid_client)?;
        if !scheme.eq_ignore_ascii_case("Basic") || encoded.len() > 4096 {
            return Err(invalid_client());
        }
        let raw = Zeroizing::new(STANDARD.decode(encoded).map_err(|_| invalid_client())?);
        let (client, supplied) = std::str::from_utf8(&raw)
            .ok()
            .and_then(|parts| parts.split_once(':'))
            .ok_or_else(invalid_client)?;
        let client = form_component(client)?;
        if id.as_ref().is_some_and(|id| id != &client) {
            return Err(invalid_client());
        }
        ClientCredential {
            id: client,
            secret: Zeroizing::new(form_component(supplied)?),
            method: "client_secret_basic",
        }
    } else if let (Some(id), Some(secret)) = (id.as_ref(), secret) {
        ClientCredential {
            id: id.clone(),
            secret,
            method: "client_secret_post",
        }
    } else {
        let code = if id.as_ref().is_some_and(|id| id.ends_with(".sdk")) {
            ErrorCode::TokenInvalid
        } else {
            ErrorCode::OAuthClientAuthRequired
        };
        return Err(JsonApiError::new(code));
    };
    if credential.id.is_empty()
        || credential.id.len() > 128
        || credential.secret.is_empty()
        || credential.secret.len() > 1024
    {
        return Err(invalid_client());
    }
    Ok(credential)
}

/// Decodes each Basic credential as an OAuth form component.
fn form_component(value: &str) -> Result<String, JsonApiError> {
    let decoded = Zeroizing::new(value.replace('+', " "));
    percent_decode_str(decoded.as_str())
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| invalid_client())
}

/// Gives bad methods, unknown clients, and invalid secrets a single authentication error.
fn invalid_client() -> JsonApiError {
    JsonApiError::new(ErrorCode::OAuthInvalidClient)
}
