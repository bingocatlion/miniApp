//! Initial credential lookup and tenant-scoped console account verification.

use diesel::{
    sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    errors::ErrorCode, repository::RepositoryError, security::password::verify_argon2id,
    services::auth::console::Audience,
};

use super::{
    console_throttle::{ConsoleAttempt, ConsoleThrottleSubject},
    host_app::RedactedBind,
    TenantTx,
};

/// Account attributes available to the authentication policy after primary validation.
#[derive(QueryableByName)]
pub struct ConsoleLoginAccount {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    pub user_id: i64,
    #[diesel(sql_type = SqlUuid)]
    pub public_id: Uuid,
    #[diesel(sql_type = Bool)]
    pub mfa_enabled: bool,
}

#[derive(QueryableByName)]
struct AccountKey {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
}

/// The exact account and credential state used to approve this login attempt.
pub(crate) struct VerifiedConsolePassword {
    pub(super) audience: Audience,
    pub(crate) account: ConsoleLoginAccount,
    pub(super) subject: ConsoleThrottleSubject,
    login: String,
    host: Option<String>,
    password_hash: Zeroizing<String>,
}

impl VerifiedConsolePassword {
    /// Rechecks selection and credential state while the issuer holds the account lock.
    pub(super) fn revalidate(
        &self,
        conn: &mut PgConnection,
        public_id: Uuid,
    ) -> Result<bool, RepositoryError> {
        #[derive(QueryableByName)]
        struct Check {
            #[diesel(sql_type = Bool)]
            unchanged: bool,
        }

        let key = locate(conn, self.audience, &self.login, self.host.as_deref())?;
        if !key.is_some_and(|key| {
            key.tenant_id == self.account.tenant_id && key.user_id == self.account.user_id
        }) || public_id != self.account.public_id
        {
            return Ok(false);
        }
        let check = diesel::sql_query(
            "SELECT EXISTS (
                 SELECT 1 FROM public.users WHERE tenant_id = $1 AND id = $2
                   AND password_hash = $3 AND mfa_enabled = $4
             ) AS unchanged",
        )
        .bind::<SqlUuid, _>(self.account.tenant_id)
        .bind::<BigInt, _>(self.account.user_id)
        .bind::<Text, _>(RedactedBind(self.password_hash.as_str()))
        .bind::<Bool, _>(self.account.mfa_enabled)
        .get_result::<Check>(conn)?;
        Ok(check.unchanged)
    }
}

#[derive(QueryableByName)]
struct AccountCredential {
    #[diesel(embed)]
    account: ConsoleLoginAccount,
    #[diesel(sql_type = Bool)]
    is_active: bool,
    #[diesel(sql_type = Text)]
    tenant_state: String,
    #[diesel(sql_type = Text)]
    password_hash: String,
}

/// Verifies one password while the throttle transaction holds the subject lock.
pub(super) fn verify_primary(
    conn: &mut PgConnection,
    attempt: &ConsoleAttempt,
) -> Result<Result<VerifiedConsolePassword, ErrorCode>, RepositoryError> {
    let row = read_credential(
        conn,
        attempt.audience,
        &attempt.login,
        attempt.host.as_deref(),
    )?;
    let credential = row.map(|row| {
        (
            row.account,
            row.is_active,
            row.tenant_state,
            Zeroizing::new(row.password_hash),
        )
    });
    let accepted = verify_argon2id(
        &attempt.password,
        credential.as_ref().map(|(_, _, _, hash)| hash.as_str()),
    );
    let Some((account, active, tenant_state, password_hash)) = credential.filter(|_| accepted)
    else {
        return Ok(Err(ErrorCode::AuthFailed));
    };
    Ok(
        check_sign_in(active, &tenant_state, attempt.audience).map(|()| VerifiedConsolePassword {
            audience: attempt.audience,
            account,
            login: attempt.login.clone(),
            host: attempt.host.clone(),
            subject: attempt.subject.clone(),
            password_hash,
        }),
    )
}

/// Applies account and tenant state rules after primary verification.
pub(super) fn check_sign_in(
    active: bool,
    tenant_state: &str,
    audience: Audience,
) -> Result<(), ErrorCode> {
    if !active {
        return Err(ErrorCode::UserDisabled);
    }
    match (tenant_state, audience) {
        ("active", _) | ("pending", Audience::Dev) => Ok(()),
        ("pending", _) => Err(ErrorCode::TenantInactive),
        ("suspended", _) => Err(ErrorCode::TenantSuspended),
        _ => Err(ErrorCode::TenantNotFound),
    }
}

/// Reads the verifier through normal RLS using only the selected tenant and account.
fn read_credential(
    conn: &mut PgConnection,
    audience: Audience,
    login: &str,
    host: Option<&str>,
) -> Result<Option<AccountCredential>, RepositoryError> {
    let Some(key) = locate(conn, audience, login, host)? else {
        return Ok(None);
    };
    TenantTx::run(conn, key.tenant_id, |conn| {
        Ok(diesel::sql_query(
            "SELECT u.tenant_id, u.id AS user_id, u.public_id, u.mfa_enabled,
                    u.is_active, t.state AS tenant_state, u.password_hash
             FROM public.users u JOIN public.tenants t ON t.id = u.tenant_id
             WHERE u.tenant_id = $1 AND u.id = $2 AND u.account_kind = $3 AND u.deleted_at IS NULL",
        )
        .bind::<SqlUuid, _>(key.tenant_id)
        .bind::<BigInt, _>(key.user_id)
        .bind::<Text, _>(audience.account_kind().as_str())
        .get_result(conn)
        .optional()?)
    })
}

/// Asks the pre-authentication directory for one selector-bound account.
fn locate(
    conn: &mut PgConnection,
    audience: Audience,
    login: &str,
    host: Option<&str>,
) -> Result<Option<AccountKey>, RepositoryError> {
    Ok(
        diesel::sql_query("SELECT * FROM mp_identity.locate_console_account($1,$2,$3)")
            .bind::<Text, _>(audience.as_str())
            .bind::<Text, _>(RedactedBind(login))
            .bind::<Nullable<Text>, _>(host)
            .get_result(conn)
            .optional()?,
    )
}
