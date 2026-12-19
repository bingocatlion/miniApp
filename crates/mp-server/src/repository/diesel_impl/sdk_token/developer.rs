//! Confidential client authentication and token grants in the issuer tenant.

use argon2::{password_hash::PasswordHash, Argon2, PasswordVerifier};
use diesel::{
    sql_types::{Text, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use mp_miniapp::sdk_oauth::token::{apply_developer_grant, DeveloperGrant};

use super::{
    write_token_event, Clock, DeveloperGrantOutcome, DeveloperProof, IdentityReceipt, PgConnection,
    RepositoryError, TenantTx, Uuid,
};
use crate::{
    middleware::rate_limit::{check_oauth_token_client, OAuthTokenQuotaError},
    repository::diesel_impl::oauth_jwks::{current_rsa_key, resolve_issuer},
};

/// Presented client credential, issuer and fresh token digests for this exchange.
pub(crate) struct DeveloperExchangeRequest<'a> {
    pub host: &'a str,
    pub base_domain: Option<&'a str>,
    pub client: &'a str,
    pub secret: &'a str,
    pub method: &'static str,
    pub proof: Result<DeveloperProof, DeveloperGrantOutcome>,
    pub access: &'a [u8; 32],
    pub refresh: &'a [u8; 32],
    pub identity: Option<&'a IdentityReceipt>,
}

/// Separates client authentication and quota errors from grant outcomes.
pub(crate) enum DeveloperExchange {
    InvalidClient,
    Quota(OAuthTokenQuotaError),
    Grant(DeveloperGrantOutcome),
}

#[derive(QueryableByName)]
struct ClientRow {
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
    #[diesel(sql_type = Text)]
    secret_hash: String,
}

/// Resolves the issuer and processes the grant only as the verified client.
pub(crate) fn exchange_developer_grant(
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
        if input.identity.is_none() {
            if let Err(quota) = check_oauth_token_client(tenant, input.client) {
                return Ok(DeveloperExchange::Quota(quota));
            }
        }
        let proof = match input.proof {
            Ok(proof) => proof,
            Err(outcome) => return Ok(DeveloperExchange::Grant(outcome)),
        };
        let result = apply_developer_grant(
            conn,
            DeveloperGrant {
                tenant,
                miniapp: client.miniapp_id,
                client: input.client,
                new_access: input.access,
                new_refresh: input.refresh,
                signed_identity: input.identity.map(|receipt| &receipt.context),
            },
            proof,
            clock,
            write_token_event,
        )?;
        if matches!(&result, DeveloperGrantOutcome::Issued { .. }) {
            if let Some(identity) = input.identity {
                if current_rsa_key(conn, tenant, clock.now())? != identity.key {
                    return Err(RepositoryError::Internal(
                        "OIDC signer changed during grant".into(),
                    ));
                }
            }
        }
        Ok(DeveloperExchange::Grant(result))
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
