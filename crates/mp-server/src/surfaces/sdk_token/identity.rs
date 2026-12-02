//! Configured signer for the OAuth issuer's identity tokens.

use std::sync::Arc;

use actix_web::{web, HttpRequest};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use jsonwebtoken::{crypto, Algorithm, DecodingKey, EncodingKey, Header};
use mp_kernel::kms::vault::VaultTransit;
use serde::Serialize;

use super::unavailable;
use crate::{
    errors::JsonApiError,
    repository::{
        diesel_impl::{
            oauth_jwks::{current_rsa_key, RsaSigningKey},
            sdk_token::{load_identity_subject, IdentityContext, IdentityReceipt},
        },
        RepositoryError,
    },
    services::tenant_key::TenantKeyService,
    surfaces::oauth_jwks::JwksRuntime,
};

/// An Auth-only identity signer using Vault or an explicitly configured development key.
pub struct IdTokenRuntime(Signer);

enum Signer {
    Local { key_ref: String, key: EncodingKey },
    Vault(VaultTransit),
}

impl IdTokenRuntime {
    /// Loads a local RSA key only when running in development mode.
    pub fn local(run_mode: &str, key_ref: &str, pem: &[u8]) -> Option<Self> {
        if run_mode != "development" || !key_ref.starts_with("local:") {
            return None;
        }
        Some(Self(Signer::Local {
            key_ref: key_ref.to_owned(),
            key: EncodingKey::from_rsa_pem(pem).ok()?,
        }))
    }

    /// Signs through Vault using the version named by the issuer's current key row.
    pub(crate) fn vault(transit: VaultTransit) -> Self {
        Self(Signer::Vault(transit))
    }

    /// Signs one JWT and verifies it against the same public coordinates that JWKS exposes.
    async fn sign(&self, key: &RsaSigningKey, claims: Claims<'_>) -> Result<String, JsonApiError> {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(key.kid.clone());
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).map_err(|_| unavailable())?),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).map_err(|_| unavailable())?),
        );
        let signature = match &self.0 {
            Signer::Local {
                key_ref,
                key: private,
            } if key_ref == &key.kms_ref => {
                crypto::sign(input.as_bytes(), private, Algorithm::RS256)
                    .map_err(|_| unavailable())?
            }
            Signer::Local { .. } => return Err(unavailable()),
            Signer::Vault(transit) => {
                let (name, version) = key
                    .kms_ref
                    .strip_prefix("vault:")
                    .and_then(|reference| reference.split_once('#'))
                    .and_then(|(name, version)| {
                        version.parse::<u32>().ok().map(|version| (name, version))
                    })
                    .filter(|(_, version)| *version > 0)
                    .ok_or_else(unavailable)?;
                let bytes = transit
                    .sign_rs256(name, version, input.as_bytes())
                    .await
                    .map_err(|_| unavailable())?;
                URL_SAFE_NO_PAD.encode(bytes)
            }
        };
        let published = DecodingKey::from_rsa_components(&key.modulus, &key.exponent)
            .map_err(|_| unavailable())?;
        if !crypto::verify(&signature, input.as_bytes(), &published, Algorithm::RS256)
            .map_err(|_| unavailable())?
        {
            return Err(unavailable());
        }
        Ok(format!("{input}.{signature}"))
    }
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: String,
    sub: String,
    aud: &'a str,
    azp: &'a str,
    iat: i64,
    exp: i64,
    auth_time: i64,
    at_hash: String,
    tenant: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unionid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
}

/// Keeps the signed token private until the matching grant transaction commits.
pub(super) struct SignedIdentity {
    pub receipt: Arc<IdentityReceipt>,
    pub token: String,
}

/// Resolves tenant claims and signs outside the authorization-code or refresh lock.
pub(super) async fn issue_identity_token(
    request: &HttpRequest,
    issuer: web::Data<JwksRuntime>,
    host: &str,
    client: &str,
    context: IdentityContext,
) -> Result<SignedIdentity, JsonApiError> {
    let signer = request
        .app_data::<web::Data<IdTokenRuntime>>()
        .ok_or_else(unavailable)?;
    let tenant_keys = request
        .app_data::<web::Data<TenantKeyService>>()
        .ok_or_else(unavailable)?;
    let tenant_key = tenant_keys
        .get_or_init(context.tenant)
        .await
        .map_err(|_| unavailable())?;
    let snapshot = context.clone();
    let (subject, key, issued_at) = web::block(move || {
        let (pool, clock, _) = issuer.authority();
        let mut conn = pool.get().map_err(RepositoryError::from)?;
        let now = clock.now();
        let key = current_rsa_key(&mut conn, snapshot.tenant, now)?;
        let subject = load_identity_subject(&mut conn, &snapshot, tenant_key.expose())?;
        Ok::<_, RepositoryError>((subject, key, now.timestamp()))
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    let token = signer
        .sign(
            &key,
            Claims {
                iss: format!("https://{host}"),
                sub: subject.openid,
                aud: client,
                azp: client,
                iat: issued_at,
                exp: issued_at + 900,
                auth_time: context.auth_time.timestamp(),
                at_hash: URL_SAFE_NO_PAD.encode(&context.access_hash[..16]),
                tenant: subject.tenant_ref,
                nonce: context.nonce.as_deref(),
                unionid: subject.unionid,
                name: subject.name,
                picture: subject.picture,
                locale: subject.locale,
            },
        )
        .await?;
    Ok(SignedIdentity {
        receipt: Arc::new(IdentityReceipt { context, key }),
        token,
    })
}
