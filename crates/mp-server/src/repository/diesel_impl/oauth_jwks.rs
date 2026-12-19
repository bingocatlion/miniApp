//! Issuer lookup and public signing-key projection for OAuth discovery.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{device_certificate_keys::DeviceCertificateKeyRepository, host_app::RedactedBind};
use crate::repository::RepositoryError;

#[derive(QueryableByName)]
pub(super) struct IssuerRow {
    #[diesel(sql_type = SqlUuid)]
    pub(super) tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub(super) tenant_state: String,
}

#[derive(QueryableByName)]
struct RsaKeyRow {
    #[diesel(sql_type = Text)]
    kid: String,
    #[diesel(sql_type = Text)]
    modulus: String,
    #[diesel(sql_type = Text)]
    exponent: String,
}

/// The availability of the requested issuer and its public key set.
pub(crate) enum IssuerKeys {
    Unknown,
    Suspended,
    Inactive,
    Active(Vec<Value>),
}

/// Reads a consistent issuer and signing-key snapshot for one request authority.
pub(crate) fn load(
    connection: &mut PgConnection,
    host: &str,
    platform_base_domain: Option<&str>,
    now: DateTime<Utc>,
) -> Result<IssuerKeys, RepositoryError> {
    connection
        .build_transaction()
        .read_only()
        .repeatable_read()
        .run(|connection| {
            let issuer = resolve_issuer(connection, host, platform_base_domain)?;
            let Some(issuer) = issuer else {
                return Ok(IssuerKeys::Unknown);
            };
            match issuer.tenant_state.as_str() {
                "active" => {}
                "suspended" => return Ok(IssuerKeys::Suspended),
                "pending" => return Ok(IssuerKeys::Inactive),
                _ => return Ok(IssuerKeys::Unknown),
            }
            let mut keys = oauth_rsa_keys(connection, issuer.tenant_id, now)?;
            keys.extend(
                DeviceCertificateKeyRepository::verification_keys(connection, now)?
                    .iter()
                    .map(|key| key.public_jwk()),
            );
            tracing::debug!(keys = keys.len(), "issuer public verification keys loaded");
            Ok(IssuerKeys::Active(keys))
        })
}

/// Resolves the same request authority for anonymous JWK discovery and client authentication.
pub(super) fn resolve_issuer(
    connection: &mut PgConnection,
    host: &str,
    platform_base_domain: Option<&str>,
) -> Result<Option<IssuerRow>, RepositoryError> {
    Ok(diesel::sql_query(
        "SELECT tenant_id, tenant_state FROM mp_auth.resolve_oauth_issuer($1, $2)",
    )
    .bind::<Text, _>(RedactedBind(host))
    .bind::<Nullable<Text>, _>(platform_base_domain.map(RedactedBind))
    .load::<IssuerRow>(connection)?
    .pop())
}

/// Projects public RSA coordinates and selects shared keys when the issuer has no eligible RSA key.
const ELIGIBLE_RSA_KEYS: &str = "WITH eligible AS (
    SELECT kid, tenant_id, public_jwk, kms_ref, state
    FROM mp_auth.signing_key
    WHERE alg = 'RS256' AND (tenant_id = $1 OR tenant_id IS NULL)
      AND (state IN ('next', 'current') OR (state = 'retired' AND retired_at >= $2 - interval '7 days'))
), issuer_keys AS (
    SELECT * FROM eligible
    WHERE tenant_id = $1 OR NOT EXISTS (SELECT FROM eligible WHERE tenant_id = $1)
)";

fn oauth_rsa_keys(
    connection: &mut PgConnection,
    tenant_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Vec<Value>, RepositoryError> {
    let rows = diesel::sql_query(format!(
        "{ELIGIBLE_RSA_KEYS}
         SELECT kid, public_jwk ->> 'n' AS modulus, public_jwk ->> 'e' AS exponent
         FROM issuer_keys ORDER BY kid /* system */",
    ))
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Timestamptz, _>(now)
    .load::<RsaKeyRow>(connection)?;
    Ok(rows
        .into_iter()
        .map(|key| {
            json!({
                "kid": key.kid, "kty": "RSA", "alg": "RS256", "use": "sig",
                "n": key.modulus, "e": key.exponent
            })
        })
        .collect())
}

/// The active signer and its published public coordinates, selected with JWKS precedence.
#[cfg(feature = "miniapp-sdk-oauth")]
#[derive(QueryableByName, Eq, PartialEq)]
pub(crate) struct RsaSigningKey {
    #[diesel(sql_type = Text)]
    pub kid: String,
    #[diesel(sql_type = Text)]
    pub kms_ref: String,
    #[diesel(sql_type = Text)]
    pub modulus: String,
    #[diesel(sql_type = Text)]
    pub exponent: String,
}

/// Returns the sole current RSA key published by the OAuth issuer.
#[cfg(feature = "miniapp-sdk-oauth")]
pub(crate) fn current_rsa_key(
    connection: &mut PgConnection,
    tenant_id: Uuid,
    now: DateTime<Utc>,
) -> Result<RsaSigningKey, RepositoryError> {
    let mut rows = diesel::sql_query(format!(
        "{ELIGIBLE_RSA_KEYS}
         SELECT kid, kms_ref, public_jwk ->> 'n' AS modulus, public_jwk ->> 'e' AS exponent
         FROM issuer_keys WHERE state = 'current' LIMIT 2 /* system */",
    ))
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Timestamptz, _>(now)
    .load::<RsaSigningKey>(connection)?;
    if rows.len() != 1 {
        return Err(RepositoryError::NotFound("current OIDC signing key".into()));
    }
    Ok(rows.remove(0))
}
