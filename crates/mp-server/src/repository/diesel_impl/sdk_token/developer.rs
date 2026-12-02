//! Confidential client authentication and authorization-code exchange in the issuer tenant.

use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
use diesel::{
    sql_types::{Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use mp_miniapp::sdk_oauth::token::{redeem_developer_code, DeveloperCodeGrant};

use super::{
    write_token_event, Clock, DeveloperCodeOutcome, PgConnection, RepositoryError, TenantTx, Uuid,
};
use crate::{
    middleware::rate_limit::{check_oauth_token_client, OAuthTokenQuotaError},
    repository::diesel_impl::oauth_jwks::resolve_issuer,
};

/// Parsed code proof or a rejection that is reported only after client authentication.
pub(crate) struct ClientCodeProof<'a> {
    pub digest: [u8; 32],
    pub challenge: Option<String>,
    pub redirect: Option<&'a str>,
}

/// Presented client credential, issuer and fresh token digests for this exchange.
pub(crate) struct DeveloperExchangeRequest<'a> {
    pub host: &'a str,
    pub base_domain: Option<&'a str>,
    pub client: &'a str,
    pub secret: &'a str,
    pub method: &'static str,
    pub proof: Result<ClientCodeProof<'a>, &'static str>,
    pub access: &'a [u8; 32],
    pub refresh: &'a [u8; 32],
}

/// Separates client authentication and quota errors from authorization-code outcomes.
pub(crate) enum DeveloperExchange {
    InvalidClient,
    Quota(OAuthTokenQuotaError),
    Code(DeveloperCodeOutcome),
}

#[derive(QueryableByName)]
struct ClientRow {
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
    #[diesel(sql_type = Text)]
    secret_hash: String,
}

/// Resolves the request issuer before verifying credentials, then spends a code only as that client.
pub(crate) fn exchange_developer_code(
    conn: &mut PgConnection,
    input: DeveloperExchangeRequest<'_>,
    clock: &dyn Clock,
) -> Result<DeveloperExchange, RepositoryError> {
    let Some(issuer) = resolve_issuer(conn, input.host, input.base_domain)?
        .filter(|issuer| issuer.tenant_state == "active")
    else {
        return Ok(DeveloperExchange::InvalidClient);
    };
    let tenant = issuer.tenant_id;
    TenantTx::run(conn, tenant, |conn| {
        let client = diesel::sql_query(
            "SELECT c.miniapp_id, c.secret_hash FROM mp_auth.oauth_client c
             JOIN mp_miniapp.miniapp m ON m.tenant_id = c.tenant_id AND m.id = c.miniapp_id
             WHERE c.tenant_id = $1 AND c.client_id = $2 AND c.token_endpoint_auth_method = $3
               AND c.secret_hash IS NOT NULL AND (
                   (c.environment = 'production' AND c.client_id = m.app_id)
                   OR (c.environment = 'sandbox' AND c.client_id = m.app_id || '.sandbox')
               )
             FOR SHARE OF c",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<Text, _>(input.client)
        .bind::<Text, _>(input.method)
        .get_result::<ClientRow>(conn)
        .optional()?;
        let Some(client) =
            client.filter(|client| matches_secret(input.secret, &client.secret_hash))
        else {
            return Ok(DeveloperExchange::InvalidClient);
        };
        if let Err(quota) = check_oauth_token_client(tenant, input.client) {
            return Ok(DeveloperExchange::Quota(quota));
        }
        let proof = match input.proof {
            Ok(proof) => proof,
            Err(reason) => {
                return Ok(DeveloperExchange::Code(DeveloperCodeOutcome::InvalidGrant(
                    reason,
                )))
            }
        };
        let result = redeem_developer_code(
            conn,
            DeveloperCodeGrant {
                tenant,
                miniapp: client.miniapp_id,
                client: input.client,
                digest: &proof.digest,
                challenge: proof.challenge.as_deref(),
                redirect: proof.redirect,
                new_access: input.access,
                new_refresh: input.refresh,
            },
            clock,
            write_token_event,
        )?;
        Ok(DeveloperExchange::Code(result))
    })
}

/// Checks the registered Argon2 verifier without exposing either credential value.
fn matches_secret(secret: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(secret.as_bytes(), &hash)
            .is_ok()
    })
}
