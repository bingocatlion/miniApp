//! Persistent control-plane sessions and opaque refresh credentials.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use hmac::{Hmac, Mac};
use mp_kernel::{
    clock::Clock,
    ids::{OpaqueToken, TokenPrefix},
};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    audit::console::{Action as AuditAction, ConsoleAudit},
    db::DbPool,
    errors::ErrorCode,
    outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn},
    repository::RepositoryError,
    security::password::{hash_argon2id, verify_argon2id},
    services::auth::console::{Audience, ConsoleIdentity, ConsoleSessionAccess},
};

use super::{
    console_accounts::{check_sign_in, VerifiedConsolePassword},
    console_throttle::{ConsoleThrottleSubject, ThrottleState},
    host_app::RedactedBind,
    TenantTx,
};

#[cfg(feature = "redis-cache")]
use crate::services::auth::console::PendingConsoleEnrollment;
#[cfg(feature = "redis-cache")]
use crate::services::auth::console_revocations::ConsoleRevocations;

/// A usable session identity and its new refresh credential.
#[derive(Debug)]
pub struct ConsoleRefreshGrant {
    pub identity: ConsoleIdentity,
    pub refresh: OpaqueToken,
}

/// Records whether a second-factor attempt issued a session or left a pending challenge.
pub(crate) enum ConsoleMfaSignIn {
    Approved {
        grant: ConsoleRefreshGrant,
        totp_verified_at: Option<i64>,
    },
    Required(Uuid),
}

/// A usable challenge plus the protected factors needed for off-transaction verification.
pub(crate) struct PendingConsoleLogin {
    key: LoginChallengeKey,
    host: Option<String>,
    account: LoginChallengeAccount,
    pub envelope: Option<Vec<u8>>,
    pub recovery_hashes: Vec<String>,
    pub unix_seconds: i64,
}

/// Identifies the sign-in factor that was tested and its optional verified value.
pub(crate) enum ConsoleLoginFactor {
    Totp(Option<i64>),
    Recovery(Option<String>),
}

#[derive(Clone, Copy)]
struct LoginChallengeKey {
    id: Uuid,
    audience: Audience,
}

#[derive(PartialEq, Eq, QueryableByName)]
struct LoginChallengeAccount {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Text)]
    throttle_subject: String,
}

/// The credential snapshot that must remain current until MFA is disabled.
#[cfg(feature = "redis-cache")]
pub(crate) struct ConsoleMfaDisableProof {
    pub password_hash: Zeroizing<String>,
    pub envelope: Vec<u8>,
}

/// PostgreSQL session authority shared by issue, refresh and access validation.
#[derive(Clone)]
pub struct PgConsoleSessions {
    pool: DbPool,
    clock: Arc<dyn Clock>,
    login_analytics_key: Option<Arc<Zeroizing<[u8; 32]>>>,
    #[cfg(feature = "redis-cache")]
    revocations: Option<ConsoleRevocations>,
}

impl PgConsoleSessions {
    /// Creates the session authority with the serving database pool and clock.
    pub fn new(pool: DbPool, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            clock,
            login_analytics_key: None,
            #[cfg(feature = "redis-cache")]
            revocations: None,
        }
    }

    /// Configures the secret that pseudonymizes users in console login analytics.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn with_login_analytics_key(mut self, key: [u8; 32]) -> Self {
        self.login_analytics_key = Some(Arc::new(Zeroizing::new(key)));
        self
    }

    /// Enables the optional cache for sessions confirmed revoked by PostgreSQL.
    #[cfg(feature = "redis-cache")]
    pub fn with_revocation_cache(mut self, cache: mp_infra::cache::CacheClient) -> Self {
        self.revocations = Some(ConsoleRevocations::new(cache));
        self
    }

    /// Opens a session for an account authenticated by the caller.
    pub async fn issue(
        &self,
        audience: Audience,
        tenant: Uuid,
        user_id: i64,
        mfa: bool,
    ) -> Result<ConsoleRefreshGrant, ErrorCode> {
        self.issue_checked(audience, tenant, user_id, mfa, None)
            .await
    }

    /// Issues a console session for a password proof approved by the login policy.
    pub(crate) async fn issue_from_password(
        &self,
        proof: VerifiedConsolePassword,
        mfa: bool,
    ) -> Result<ConsoleRefreshGrant, ErrorCode> {
        self.issue_checked(
            proof.audience,
            proof.account.tenant_id,
            proof.account.user_id,
            mfa,
            Some(proof),
        )
        .await
        .map_err(password_error)
    }

    /// Starts an MFA challenge only while the primary proof is valid and the account is enrolled.
    pub(crate) async fn start_mfa_challenge(
        &self,
        proof: VerifiedConsolePassword,
    ) -> Result<Uuid, ErrorCode> {
        let tenant = proof.account.tenant_id;
        let audit = ConsoleAudit::capture();
        self.run(move |conn, clock| {
            let now = clock.now();
            TenantTx::run_with(conn, tenant, |conn| {
                Account::lock_for_password(conn, &proof, now)?;
                let challenge = start_challenge(conn, &proof, now)?;
                audit.record(
                    conn,
                    proof.audience,
                    (tenant, proof.account.user_id),
                    AuditAction::Login,
                    ErrorCode::MfaRequired.code() as u32,
                    now,
                )?;
                Ok(challenge)
            })
        })
        .await
        .map_err(password_error)
    }

    /// Retrieves the sealed TOTP secret without keeping a database lock during KMS I/O.
    pub(crate) async fn load_totp_envelope(
        &self,
        proof: &VerifiedConsolePassword,
    ) -> Result<(Vec<u8>, i64), ErrorCode> {
        let tenant = proof.account.tenant_id;
        let user_id = proof.account.user_id;
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, tenant, |conn| {
                let envelope = account_mfa_envelope(conn, tenant, user_id)?
                    .ok_or(ErrorCode::ServiceUnavailable)?;
                Ok((envelope, clock.now().timestamp()))
            })
        })
        .await
        .map_err(password_error)
    }

    /// Commits a failed attempt or atomically consumes a successful step with the new session.
    pub(crate) async fn finish_totp_sign_in(
        &self,
        proof: VerifiedConsolePassword,
        envelope: Vec<u8>,
        step: Option<i64>,
    ) -> Result<ConsoleMfaSignIn, ErrorCode> {
        let tenant = proof.account.tenant_id;
        let user_id = proof.account.user_id;
        let audience = proof.audience;
        let audit = ConsoleAudit::capture();
        let analytics_key = self.login_analytics_key.clone();
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, tenant, |conn| {
                let account = Account::lock_for_password(conn, &proof, clock.now())?;
                if account_mfa_envelope(conn, tenant, user_id)?.as_deref()
                    != Some(envelope.as_slice())
                {
                    return Err(ErrorCode::AuthFailed.into());
                }
                let now = clock.now();
                let challenge = start_challenge(conn, &proof, now)?;
                let key = LoginChallengeKey {
                    id: challenge,
                    audience,
                };
                if !verify_login_factor(
                    conn,
                    key,
                    tenant,
                    user_id,
                    now,
                    ConsoleLoginFactor::Totp(step),
                )? {
                    audit.record(
                        conn,
                        audience,
                        (tenant, user_id),
                        AuditAction::MfaVerify,
                        ErrorCode::MfaRequired.code() as u32,
                        now,
                    )?;
                    return Ok(ConsoleMfaSignIn::Required(challenge));
                }
                let identity = account.new_identity(audience, tenant, user_id, true);
                let grant = create_session(conn, audience, identity, now)?;
                proof.subject.record(conn, now, true)?;
                audit.record(
                    conn,
                    audience,
                    (tenant, user_id),
                    AuditAction::MfaVerify,
                    0,
                    now,
                )?;
                record_successful_login(
                    conn,
                    &audit,
                    analytics_key.as_deref(),
                    audience,
                    identity,
                    now,
                )?;
                Ok(ConsoleMfaSignIn::Approved {
                    grant,
                    totp_verified_at: Some(now.timestamp()),
                })
            })
        })
        .await
        .map_err(password_error)
    }

    /// Loads the designated account's factors only after resolving a usable primary challenge.
    pub(crate) async fn load_mfa_login_challenge(
        &self,
        audience: Audience,
        host: Option<String>,
        challenge: Uuid,
    ) -> Result<PendingConsoleLogin, ErrorCode> {
        #[derive(QueryableByName)]
        struct Factors {
            #[diesel(sql_type = Nullable<Binary>)]
            mfa_secret_enc: Option<Vec<u8>>,
            #[diesel(sql_type = diesel::sql_types::Array<Nullable<Text>>)]
            mfa_recovery_hashes: Vec<Option<String>>,
        }

        let key = LoginChallengeKey {
            id: challenge,
            audience,
        };
        self.run(move |conn, clock| {
            let account = key
                .locate(conn, host.as_deref(), clock.now())?
                .ok_or(ErrorCode::MfaRequired)?;
            TenantTx::run_with(conn, account.tenant_id, |conn| {
                let current =
                    Account::load(conn, account.tenant_id, account.user_id, audience, false)?;
                check_sign_in(current.is_active, &current.tenant_state, audience)?;
                let subject = ConsoleThrottleSubject(account.throttle_subject.clone());
                if subject.state(conn, clock.now())? == ThrottleState::Locked {
                    return Err(ErrorCode::AuthFailed.into());
                }
                let factors = diesel::sql_query(
                    "SELECT mfa_secret_enc, mfa_recovery_hashes FROM public.users
                     WHERE tenant_id=$1 AND id=$2 AND mfa_enabled",
                )
                .bind::<SqlUuid, _>(account.tenant_id)
                .bind::<BigInt, _>(account.user_id)
                .get_result::<Factors>(conn)?;
                Ok(PendingConsoleLogin {
                    key,
                    host,
                    account,
                    envelope: factors.mfa_secret_enc,
                    recovery_hashes: factors.mfa_recovery_hashes.into_iter().flatten().collect(),
                    unix_seconds: clock.now().timestamp(),
                })
            })
        })
        .await
    }

    /// Rechecks the primary challenge under locks and commits factor consumption with issuance.
    pub(crate) async fn finish_mfa_login_challenge(
        &self,
        pending: PendingConsoleLogin,
        factor: ConsoleLoginFactor,
    ) -> Result<ConsoleMfaSignIn, ErrorCode> {
        let PendingConsoleLogin {
            key,
            host,
            account,
            envelope,
            ..
        } = pending;
        let tenant = account.tenant_id;
        let user_id = account.user_id;
        let audit = ConsoleAudit::capture();
        let analytics_key = self.login_analytics_key.clone();
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, tenant, |conn| {
                let subject = ConsoleThrottleSubject(account.throttle_subject.clone());
                subject.lock(conn)?;
                let current = Account::load(conn, tenant, user_id, key.audience, true)?;
                let now = clock.now();
                if subject.state(conn, now)? == ThrottleState::Locked {
                    return Err(ErrorCode::AuthFailed.into());
                }
                let challenge = key.locate(conn, host.as_deref(), now)?;
                if challenge.as_ref() != Some(&account) {
                    return Ok(ConsoleMfaSignIn::Required(key.id));
                }
                check_sign_in(current.is_active, &current.tenant_state, key.audience)?;
                let totp = matches!(&factor, ConsoleLoginFactor::Totp(_));
                if totp && account_mfa_envelope(conn, tenant, user_id)? != envelope {
                    return Ok(ConsoleMfaSignIn::Required(key.id));
                }
                if !verify_login_factor(conn, key, tenant, user_id, now, factor)? {
                    audit.record(
                        conn,
                        key.audience,
                        (tenant, user_id),
                        AuditAction::MfaVerify,
                        ErrorCode::MfaRequired.code() as u32,
                        now,
                    )?;
                    return Ok(ConsoleMfaSignIn::Required(key.id));
                }
                let identity = current.new_identity(key.audience, tenant, user_id, true);
                let grant = create_session(conn, key.audience, identity, now)?;
                subject.record(conn, now, true)?;
                audit.record(
                    conn,
                    key.audience,
                    (tenant, user_id),
                    AuditAction::MfaVerify,
                    0,
                    now,
                )?;
                record_successful_login(
                    conn,
                    &audit,
                    analytics_key.as_deref(),
                    key.audience,
                    identity,
                    now,
                )?;
                Ok(ConsoleMfaSignIn::Approved {
                    grant,
                    totp_verified_at: totp.then(|| now.timestamp()),
                })
            })
        })
        .await
    }

    /// Holds the account lock across the credential recheck, any eviction, and new issuance.
    async fn issue_checked(
        &self,
        audience: Audience,
        tenant: Uuid,
        user_id: i64,
        mfa: bool,
        proof: Option<VerifiedConsolePassword>,
    ) -> Result<ConsoleRefreshGrant, ErrorCode> {
        let audit = ConsoleAudit::capture();
        let analytics_key = self.login_analytics_key.clone();
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, tenant, |conn| {
                let account = if let Some(proof) = &proof {
                    Account::lock_for_password(conn, proof, clock.now())?
                } else {
                    let account = Account::load(conn, tenant, user_id, audience, true)?;
                    check_sign_in(account.is_active, &account.tenant_state, audience)?;
                    account
                };
                let now = clock.now();
                let identity = account.new_identity(audience, tenant, user_id, mfa);
                let grant = create_session(conn, audience, identity, now)?;
                if let Some(proof) = proof {
                    proof.subject.record(conn, now, true)?;
                    record_successful_login(
                        conn,
                        &audit,
                        analytics_key.as_deref(),
                        audience,
                        identity,
                        now,
                    )?;
                }
                Ok(grant)
            })
        })
        .await
    }

    /// Exchanges a credential and commits session revocation if it has already been consumed.
    pub async fn rotate(
        &self,
        audience: Audience,
        presented: &str,
    ) -> Result<ConsoleRefreshGrant, ErrorCode> {
        let hash = OpaqueToken::presented_hash(TokenPrefix::ConsoleRefresh, presented)
            .ok_or(ErrorCode::TokenInvalid)?;
        let audit = ConsoleAudit::capture();
        self.run(move |conn, clock| {
            let key = SessionKey::locate(conn, &hash, audience)?;
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let session = key.load(conn, audience, true)?;
                let now = clock.now();
                let actor = (key.tenant_id, session.user_id);
                if session.revoked_at.is_some() {
                    audit.record(conn, audience, actor, AuditAction::Refresh, ErrorCode::TokenInvalid.code() as u32, now)?;
                    return Ok(Err(ErrorCode::TokenInvalid));
                }
                // Read the refresh record in a separate statement after taking the session lock.
                // In READ COMMITTED this observes the previous rotation, even after a lock wait.
                if key.token_consumed(conn, &hash)? {
                    diesel::sql_query(
                        "UPDATE mp_identity.console_session SET revoked_at = $3
                         WHERE tenant_id = $1 AND id = $2",
                    )
                    .bind::<SqlUuid, _>(key.tenant_id)
                    .bind::<SqlUuid, _>(key.session_id)
                    .bind::<Timestamptz, _>(now)
                    .execute(conn)?;
                    audit.record(conn, audience, actor, AuditAction::Refresh, ErrorCode::TokenInvalid.code() as u32, now)?;
                    tracing::debug!(audience = audience.as_str(), "console refresh reuse revoked session");
                    return Ok(Err(ErrorCode::TokenInvalid));
                }
                if session.expired(audience, now) {
                    audit.record(conn, audience, actor, AuditAction::Refresh, ErrorCode::TokenExpired.code() as u32, now)?;
                    return Ok(Err(ErrorCode::TokenExpired));
                }
                let account = Account::load(conn, key.tenant_id, session.user_id, audience, false)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                diesel::sql_query(
                    "UPDATE mp_identity.console_refresh_token SET consumed_at = $4
                     WHERE tenant_id = $1 AND session_id = $2 AND token_hash = $3 AND consumed_at IS NULL",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Binary, _>(hash.as_slice())
                .bind::<Timestamptz, _>(now)
                .execute(conn)?;
                diesel::sql_query(
                    "UPDATE mp_identity.console_session SET last_seen_at = greatest(last_seen_at, $3)
                     WHERE tenant_id = $1 AND id = $2",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Timestamptz, _>(now)
                .execute(conn)?;
                let grant = issue_token(conn, ConsoleIdentity {
                    tenant_id: key.tenant_id,
                    user_id: session.user_id,
                    public_id: account.public_id,
                    session_id: key.session_id,
                    kind: audience.account_kind(),
                    mfa: session.mfa,
                })?;
                audit.record(conn, audience, actor, AuditAction::Refresh, 0, now)?;
                Ok(Ok(grant))
            })
        })
        .await?
    }

    /// Confirms that the verified bearer still matches an active session and account.
    pub async fn active_locale(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> Result<Option<String>, ErrorCode> {
        Ok(self.active_access(audience, identity).await?.locale)
    }

    /// Confirms the signed session and checks the current rules for credentials without MFA.
    pub async fn active_access(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> Result<ConsoleSessionAccess, ErrorCode> {
        identity.validate(audience)?;
        let identity = *identity;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.revocations {
            if cache.contains(audience, identity).await {
                return Err(ErrorCode::TokenInvalid);
            }
        }
        let access = self
            .run(move |conn, clock| {
                let key = SessionKey {
                    tenant_id: identity.tenant_id,
                    session_id: identity.session_id,
                };
                TenantTx::run_with(conn, key.tenant_id, |conn| {
                    let account = match key.active_account(conn, audience, &identity, clock, false)
                    {
                        Err(SessionError::Revoked) => return Ok(None),
                        result => result?,
                    };
                    Ok(Some(ConsoleSessionAccess {
                        locale: account.locale,
                        mfa_restricted: !identity.mfa
                            && mfa_required(conn, key.tenant_id, identity.user_id)?,
                    }))
                })
            })
            .await?;
        if let Some(access) = access {
            return Ok(access);
        }
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.revocations {
            cache.remember(audience, identity).await;
        }
        Err(ErrorCode::TokenInvalid)
    }

    /// Commits revocation of the exact session represented by the verified bearer.
    pub(crate) async fn logout(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<(), ErrorCode> {
        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        let audit = ConsoleAudit::capture();
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                key.active_account(conn, audience, &identity, clock, true)?;
                let now = clock.now();
                let changed = diesel::sql_query(
                    "UPDATE mp_identity.console_session SET revoked_at=$4
                     WHERE tenant_id=$1 AND id=$2 AND user_id=$3 AND revoked_at IS NULL",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<Timestamptz, _>(now)
                .execute(conn)?;
                if changed != 1 {
                    return Err(SessionError::Unavailable);
                }
                audit.record(
                    conn,
                    audience,
                    (identity.tenant_id, identity.user_id),
                    AuditAction::Logout,
                    0,
                    now,
                )?;
                Ok(())
            })
        })
        .await?;
        #[cfg(feature = "redis-cache")]
        if let Some(cache) = &self.revocations {
            cache.remember(audience, identity).await;
        }
        Ok(())
    }

    /// Changes the signed actor's password and revokes its other sessions in the same commit.
    pub(crate) async fn change_password(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        old: Zeroizing<String>,
        new: Zeroizing<String>,
    ) -> Result<(), ErrorCode> {
        #[derive(QueryableByName)]
        struct PasswordHash {
            #[diesel(sql_type = Text)]
            password_hash: String,
        }

        identity.validate(audience)?;
        let tenant = identity.tenant_id;
        let user = identity.user_id;
        let sid = identity.session_id;
        let expected = self
            .run(move |conn, clock| {
                let key = SessionKey {
                    tenant_id: tenant,
                    session_id: sid,
                };
                TenantTx::run_with(conn, tenant, |conn| {
                    let account = key.active_account(conn, audience, &identity, clock, false)?;
                    check_sign_in(account.is_active, &account.tenant_state, audience)?;
                    let credential = diesel::sql_query(
                        "SELECT password_hash FROM public.users WHERE tenant_id=$1 AND id=$2",
                    )
                    .bind::<SqlUuid, _>(tenant)
                    .bind::<BigInt, _>(user)
                    .get_result::<PasswordHash>(conn)?;
                    Ok(Zeroizing::new(credential.password_hash))
                })
            })
            .await?;
        let (expected, replacement) = actix_web::web::block(move || {
            if !verify_argon2id(old.as_str(), Some(expected.as_str())) {
                return Err(ErrorCode::PasswordWrong);
            }
            Ok((expected, Zeroizing::new(hash_argon2id(new.as_str())?)))
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)??;

        self.run(move |conn, clock| {
            let key = SessionKey {
                tenant_id: tenant,
                session_id: sid,
            };
            TenantTx::run_with(conn, tenant, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, true)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                let changed = diesel::sql_query(
                    "UPDATE public.users SET password_hash=$3
                     WHERE tenant_id=$1 AND id=$2 AND password_hash=$4",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .bind::<Text, _>(RedactedBind(replacement.as_str()))
                .bind::<Text, _>(RedactedBind(expected.as_str()))
                .execute(conn)?;
                if changed != 1 {
                    return Err(ErrorCode::PasswordWrong.into());
                }
                diesel::sql_query(
                    "UPDATE mp_identity.console_session SET revoked_at=$4
                     WHERE tenant_id=$1 AND user_id=$2 AND id<>$3 AND revoked_at IS NULL",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .bind::<SqlUuid, _>(sid)
                .bind::<Timestamptz, _>(clock.now())
                .execute(conn)?;
                Ok(())
            })
        })
        .await?;
        tracing::debug!(tenant_id = %identity.tenant_id, user_id = identity.user_id, "console password changed");
        Ok(())
    }

    /// Returns the label of the account preparing its first authenticator on an active session.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn mfa_enrollment_subject(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<String, ErrorCode> {
        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, false)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                unenrolled_label(conn, identity.tenant_id, identity.user_id)
            })
        })
        .await
    }

    /// Time authority shared by pending setup, TOTP validation and the database recheck.
    #[cfg(feature = "redis-cache")]
    pub(crate) fn mfa_now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Revalidates the active session and returns a challenge only when recent TOTP is needed.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn check_step_up(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        verified_at: Option<i64>,
        window_secs: i64,
    ) -> Result<Option<Uuid>, ErrorCode> {
        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, false)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                if !identity.mfa {
                    return Err(ErrorCode::MfaRequired.into());
                }
                let now = clock.now();
                let recent = verified_at
                    .and_then(|verified| now.timestamp().checked_sub(verified))
                    .is_some_and(|age| (0..window_secs).contains(&age));
                if recent {
                    return Ok(None);
                }
                #[derive(QueryableByName)]
                struct Challenge {
                    #[diesel(sql_type = Nullable<SqlUuid>)]
                    challenge_id: Option<Uuid>,
                }
                let row = diesel::sql_query(
                    "SELECT mp_identity.start_console_step_up($1,$2,$3,$4,$5) AS challenge_id",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Text, _>(audience.as_str())
                .bind::<Timestamptz, _>(now)
                .get_result::<Challenge>(conn)?;
                row.challenge_id
                    .map(Some)
                    .ok_or_else(|| ErrorCode::TokenInvalid.into())
            })
        })
        .await
    }

    /// Loads a bound step-up challenge's sealed authenticator before asking KMS to open it.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn prepare_step_up(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        challenge: Uuid,
    ) -> Result<(Vec<u8>, i64), ErrorCode> {
        #[derive(QueryableByName)]
        struct SealedAuthenticator {
            #[diesel(sql_type = Nullable<Binary>)]
            envelope: Option<Vec<u8>>,
        }

        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, false)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                let now = clock.now();
                let row = diesel::sql_query(
                    "SELECT mp_identity.load_console_step_up($1,$2,$3,$4,$5,$6) AS envelope",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Text, _>(audience.as_str())
                .bind::<SqlUuid, _>(challenge)
                .bind::<Timestamptz, _>(now)
                .get_result::<SealedAuthenticator>(conn)?;
                Ok((row.envelope.ok_or(ErrorCode::MfaRequired)?, now.timestamp()))
            })
        })
        .await
    }

    /// Consumes the challenge and advances the account step before any Redis proof can be written.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn finish_step_up(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        challenge: Uuid,
        envelope: Vec<u8>,
        step: Option<i64>,
    ) -> Result<Option<i64>, ErrorCode> {
        #[derive(QueryableByName)]
        struct Verification {
            #[diesel(sql_type = Bool)]
            approved: bool,
        }

        let audit = ConsoleAudit::capture();
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, true)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                if account_mfa_envelope(conn, key.tenant_id, identity.user_id)?.as_deref()
                    != Some(envelope.as_slice())
                {
                    return Err(ErrorCode::MfaRequired.into());
                }
                let now = clock.now();
                let row = diesel::sql_query(
                    "SELECT mp_identity.verify_console_step_up($1,$2,$3,$4,$5,$6,$7) AS approved",
                )
                .bind::<SqlUuid, _>(key.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Text, _>(audience.as_str())
                .bind::<SqlUuid, _>(challenge)
                .bind::<Timestamptz, _>(now)
                .bind::<Nullable<BigInt>, _>(step)
                .get_result::<Verification>(conn)?;
                let outcome = if row.approved {
                    0
                } else {
                    ErrorCode::MfaRequired.code() as u32
                };
                audit.record(
                    conn,
                    audience,
                    (key.tenant_id, identity.user_id),
                    AuditAction::MfaVerify,
                    outcome,
                    now,
                )?;
                Ok(row.approved.then(|| now.timestamp()))
            })
        })
        .await
    }

    /// Records issuance of a Redis enrollment challenge before returning its credentials.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn audit_mfa_enrollment(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<(), ErrorCode> {
        let audit = ConsoleAudit::capture();
        if !audit.enabled() {
            return Ok(());
        }
        let actor = (identity.tenant_id, identity.user_id);
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, actor.0, |conn| {
                audit.record(
                    conn,
                    audience,
                    actor,
                    AuditAction::MfaEnroll,
                    0,
                    clock.now(),
                )?;
                Ok(())
            })
        })
        .await
    }

    /// Counts failed attempts or enables the authenticator and upgrades its originating session atomically.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn confirm_mfa_enrollment(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        pending: PendingConsoleEnrollment,
        step: Option<i64>,
    ) -> Result<Option<(ConsoleIdentity, i64)>, ErrorCode> {
        let audit = ConsoleAudit::capture();
        #[derive(QueryableByName)]
        struct Check {
            #[diesel(sql_type = Bool)]
            approved: bool,
        }

        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                let account = key.active_account(conn, audience, &identity, clock, true)?;
                check_sign_in(account.is_active, &account.tenant_state, audience)?;
                unenrolled_label(conn, identity.tenant_id, identity.user_id)?;
                let now = clock.now();
                let actor = (identity.tenant_id, identity.user_id);
                let verified = diesel::sql_query(
                    "SELECT mp_identity.verify_console_enrollment_step($1,$2,$3,$4,$5,$6,$7) AS approved",
                )
                .bind::<SqlUuid, _>(identity.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<Text, _>(audience.as_str())
                .bind::<SqlUuid, _>(pending.challenge_id)
                .bind::<Timestamptz, _>(pending.expires_at)
                .bind::<Timestamptz, _>(now)
                .bind::<Nullable<BigInt>, _>(step)
                .get_result::<Check>(conn)?;
                if !verified.approved {
                    audit.record(conn, audience, actor, AuditAction::MfaVerify, ErrorCode::MfaRequired.code() as u32, now)?;
                    return Ok(None);
                }
                let step = step.ok_or(SessionError::Unavailable)?;
                let activated = diesel::sql_query(
                    "UPDATE public.users SET mfa_enabled=true, mfa_secret_enc=$3,
                       mfa_recovery_hashes=$4, mfa_last_step=$5
                     WHERE tenant_id=$1 AND id=$2 AND NOT mfa_enabled",
                )
                .bind::<SqlUuid, _>(identity.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<Binary, _>(RedactedBind(pending.secret_enc.as_slice()))
                .bind::<diesel::sql_types::Array<Text>, _>(RedactedBind(&pending.recovery_hashes))
                .bind::<BigInt, _>(step)
                .execute(conn)?;
                let upgraded = diesel::sql_query(
                    "UPDATE mp_identity.console_session SET mfa=true
                     WHERE tenant_id=$1 AND id=$2 AND user_id=$3 AND audience=$4",
                )
                .bind::<SqlUuid, _>(identity.tenant_id)
                .bind::<SqlUuid, _>(identity.session_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<Text, _>(audience.as_str())
                .execute(conn)?;
                if activated != 1 || upgraded != 1 {
                    return Err(SessionError::Unavailable);
                }
                audit.record(conn, audience, actor, AuditAction::MfaVerify, 0, now)?;
                Ok(Some((ConsoleIdentity { mfa: true, ..identity }, now.timestamp())))
            })
        })
        .await
    }

    /// Loads the current authenticators only for an active session allowed to disable MFA.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn prepare_mfa_disable(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
    ) -> Result<ConsoleMfaDisableProof, ErrorCode> {
        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, key.tenant_id, |conn| {
                key.check_mfa_disable_actor(conn, audience, &identity, clock, false)?;
                mfa_disable_proof(conn, key.tenant_id, identity.user_id)
            })
        })
        .await
    }

    /// Counts failed proofs, or clears MFA and revokes elevated sessions in one transaction.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn finish_mfa_disable(
        &self,
        audience: Audience,
        identity: ConsoleIdentity,
        proof: ConsoleMfaDisableProof,
        step: Option<i64>,
        rejection: ErrorCode,
    ) -> Result<Option<ConsoleIdentity>, ErrorCode> {
        #[derive(QueryableByName)]
        struct Check {
            #[diesel(sql_type = Bool)]
            approved: bool,
        }

        identity.validate(audience)?;
        let key = SessionKey {
            tenant_id: identity.tenant_id,
            session_id: identity.session_id,
        };
        let tenant = identity.tenant_id;
        let user = identity.user_id;
        let audit = ConsoleAudit::capture();
        self.run(move |conn, clock| {
            TenantTx::run_with(conn, tenant, |conn| {
                key.check_mfa_disable_actor(conn, audience, &identity, clock, true)?;
                let live = mfa_disable_proof(conn, tenant, user)?;
                if live.password_hash.as_str() != proof.password_hash.as_str()
                    || live.envelope != proof.envelope
                {
                    return Err(ErrorCode::AuthFailed.into());
                }
                let now = clock.now();
                let verified = diesel::sql_query(
                    "SELECT mp_identity.verify_console_disable_step($1,$2,$3,$4,$5) AS approved",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .bind::<Text, _>(audience.as_str())
                .bind::<Timestamptz, _>(now)
                .bind::<Nullable<BigInt>, _>(step)
                .get_result::<Check>(conn)?;
                if !verified.approved {
                    audit.record(
                        conn,
                        audience,
                        (tenant, user),
                        AuditAction::MfaDisable,
                        rejection.code() as u32,
                        now,
                    )?;
                    return Ok(None);
                }
                let cleared = diesel::sql_query(
                    "UPDATE public.users SET mfa_enabled=false, mfa_secret_enc=NULL,
                         mfa_recovery_hashes='{}', mfa_last_step=NULL
                     WHERE tenant_id=$1 AND id=$2 AND mfa_enabled",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .execute(conn)?;
                let downgraded = diesel::sql_query(
                    "UPDATE mp_identity.console_session SET mfa=false
                     WHERE tenant_id=$1 AND user_id=$2 AND id=$3 AND revoked_at IS NULL AND mfa=$4",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Bool, _>(identity.mfa)
                .execute(conn)?;
                if cleared != 1 || downgraded != 1 {
                    return Err(SessionError::Unavailable);
                }
                diesel::sql_query(
                    "UPDATE mp_identity.console_session SET revoked_at=$4
                     WHERE tenant_id=$1 AND user_id=$2 AND id<>$3 AND revoked_at IS NULL AND mfa",
                )
                .bind::<SqlUuid, _>(tenant)
                .bind::<BigInt, _>(user)
                .bind::<SqlUuid, _>(key.session_id)
                .bind::<Timestamptz, _>(now)
                .execute(conn)?;
                audit.record(
                    conn,
                    audience,
                    (tenant, user),
                    AuditAction::MfaDisable,
                    0,
                    now,
                )?;
                Ok(Some(ConsoleIdentity {
                    mfa: false,
                    ..identity
                }))
            })
        })
        .await
    }

    /// Runs a complete database operation on a blocking worker without logging credentials.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut PgConnection, &dyn Clock) -> Result<T, SessionError> + Send + 'static,
    ) -> Result<T, ErrorCode> {
        let pool = self.pool.clone();
        let clock = self.clock.clone();
        actix_web::web::block(move || {
            let mut conn = pool.get().map_err(|_| SessionError::Unavailable)?;
            work(&mut conn, clock.as_ref())
        })
        .await
        .map_err(|_| ErrorCode::ServiceUnavailable)?
        .map_err(SessionError::code)
    }
}

/// Reads the current enrolled account's verifier and sealed authenticator.
#[cfg(feature = "redis-cache")]
fn mfa_disable_proof(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: i64,
) -> Result<ConsoleMfaDisableProof, SessionError> {
    #[derive(QueryableByName)]
    struct Authenticator {
        #[diesel(sql_type = Text)]
        password_hash: String,
        #[diesel(sql_type = Nullable<Binary>)]
        mfa_secret_enc: Option<Vec<u8>>,
    }

    let row = diesel::sql_query(
        "SELECT password_hash, mfa_secret_enc FROM public.users
         WHERE tenant_id=$1 AND id=$2 AND mfa_enabled",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(user)
    .get_result::<Authenticator>(conn)
    .optional()?
    .ok_or(ErrorCode::MfaRequired)?;
    Ok(ConsoleMfaDisableProof {
        password_hash: Zeroizing::new(row.password_hash),
        envelope: row.mfa_secret_enc.ok_or(SessionError::Unavailable)?,
    })
}

/// Reads the label and rejects attempts to replace an already enrolled authenticator.
#[cfg(feature = "redis-cache")]
fn unenrolled_label(
    conn: &mut PgConnection,
    tenant: Uuid,
    user_id: i64,
) -> Result<String, SessionError> {
    #[derive(QueryableByName)]
    struct Subject {
        #[diesel(sql_type = Text)]
        username: String,
        #[diesel(sql_type = Bool)]
        mfa_enabled: bool,
    }

    let subject = diesel::sql_query(
        "SELECT username, mfa_enabled FROM public.users WHERE tenant_id=$1 AND id=$2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(user_id)
    .get_result::<Subject>(conn)?;
    if subject.mfa_enabled {
        return Err(ErrorCode::PermissionDenied.into());
    }
    Ok(subject.username)
}

/// Uses the same response for a stale password proof as for a refused primary credential.
fn password_error(code: ErrorCode) -> ErrorCode {
    match code {
        ErrorCode::TokenInvalid => ErrorCode::AuthFailed,
        other => other,
    }
}

/// Resolves a stored sealed secret in the current tenant.
fn account_mfa_envelope(
    conn: &mut PgConnection,
    tenant: Uuid,
    user_id: i64,
) -> Result<Option<Vec<u8>>, diesel::result::Error> {
    #[derive(QueryableByName)]
    struct Enrolled {
        #[diesel(sql_type = Nullable<Binary>)]
        mfa_secret_enc: Option<Vec<u8>>,
    }
    let row = diesel::sql_query(
        "SELECT mfa_secret_enc FROM public.users WHERE tenant_id=$1 AND id=$2 AND mfa_enabled",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(user_id)
    .get_result::<Enrolled>(conn)?;
    Ok(row.mfa_secret_enc)
}

/// Starts an MFA challenge while the calling transaction holds the verified account lock.
fn start_challenge(
    conn: &mut PgConnection,
    proof: &VerifiedConsolePassword,
    now: DateTime<Utc>,
) -> Result<Uuid, SessionError> {
    #[derive(QueryableByName)]
    struct Challenge {
        #[diesel(sql_type = Nullable<SqlUuid>)]
        id: Option<Uuid>,
    }
    let challenge = diesel::sql_query(
        "SELECT mp_identity.start_bound_console_mfa_challenge($1,$2,$3,$4,$5) AS id",
    )
    .bind::<SqlUuid, _>(proof.account.tenant_id)
    .bind::<BigInt, _>(proof.account.user_id)
    .bind::<Text, _>(proof.audience.as_str())
    .bind::<Timestamptz, _>(now)
    .bind::<Text, _>(&proof.subject.0)
    .get_result::<Challenge>(conn)?;
    challenge.id.ok_or(ErrorCode::AuthFailed.into())
}

impl LoginChallengeKey {
    /// Resolves the single account whose primary credential still matches this challenge.
    fn locate(
        self,
        conn: &mut PgConnection,
        host: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Option<LoginChallengeAccount>, diesel::result::Error> {
        diesel::sql_query("SELECT * FROM mp_identity.locate_console_mfa_login($1,$2,$3,$4)")
            .bind::<SqlUuid, _>(self.id)
            .bind::<Text, _>(self.audience.as_str())
            .bind::<Nullable<Text>, _>(host)
            .bind::<Timestamptz, _>(now)
            .get_result(conn)
            .optional()
    }
}

/// Consumes a valid factor or records a failed attempt against one login challenge.
fn verify_login_factor(
    conn: &mut PgConnection,
    key: LoginChallengeKey,
    tenant_id: Uuid,
    user_id: i64,
    now: DateTime<Utc>,
    factor: ConsoleLoginFactor,
) -> Result<bool, diesel::result::Error> {
    #[derive(QueryableByName)]
    struct Verification {
        #[diesel(sql_type = Bool)]
        verified: bool,
    }

    let sql = match &factor {
        ConsoleLoginFactor::Totp(_) => {
            "SELECT mp_identity.verify_console_totp_step($1,$2,$3,$4,$5,$6) AS verified"
        }
        ConsoleLoginFactor::Recovery(_) => {
            "SELECT mp_identity.verify_console_recovery_code($1,$2,$3,$4,$5,$6) AS verified"
        }
    };
    let query = diesel::sql_query(sql)
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<BigInt, _>(user_id)
        .bind::<Text, _>(key.audience.as_str())
        .bind::<SqlUuid, _>(key.id)
        .bind::<Timestamptz, _>(now);
    let result = match factor {
        ConsoleLoginFactor::Totp(step) => query
            .bind::<Nullable<BigInt>, _>(step)
            .get_result::<Verification>(conn)?,
        ConsoleLoginFactor::Recovery(hash) => query
            .bind::<Nullable<Text>, _>(hash.as_deref().map(RedactedBind))
            .get_result::<Verification>(conn)?,
    };
    Ok(result.verified)
}

/// Adds audit and pseudonymized analytics to the transaction that issued a login session.
fn record_successful_login(
    conn: &mut PgConnection,
    audit: &ConsoleAudit,
    analytics_key: Option<&Zeroizing<[u8; 32]>>,
    audience: Audience,
    identity: ConsoleIdentity,
    now: DateTime<Utc>,
) -> Result<(), RepositoryError> {
    audit.record(
        conn,
        audience,
        (identity.tenant_id, identity.user_id),
        AuditAction::Login,
        0,
        now,
    )?;
    if let Some(key) = analytics_key {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(key.as_slice()).expect("valid console analytics key");
        mac.update(b"console-login-analytics:v1\0");
        mac.update(identity.tenant_id.as_bytes());
        mac.update(&identity.user_id.to_be_bytes());
        PostgresOutboxWriter.write_analytics(
            &mut TenantTxConn::new(conn, identity.tenant_id),
            NewAnalyticsOutbox {
                event: "ConsoleLogin".into(),
                ts: now,
                payload: serde_json::json!({
                    "aud": audience.as_str(),
                    "uid_hash": hex::encode(mac.finalize().into_bytes()),
                }),
                dedup_key: None,
            },
        )?;
    }
    Ok(())
}

/// Evicts excess sessions and writes the new session with its initial credential.
fn create_session(
    conn: &mut PgConnection,
    audience: Audience,
    identity: ConsoleIdentity,
    now: DateTime<Utc>,
) -> Result<ConsoleRefreshGrant, SessionError> {
    #[derive(QueryableByName)]
    struct TenantState {
        #[diesel(sql_type = Text)]
        state: String,
    }

    identity.validate(audience)?;
    diesel::sql_query(
        "SELECT pg_catalog.pg_advisory_xact_lock_shared(pg_catalog.hashtextextended($1::text, 91))",
    )
    .bind::<SqlUuid, _>(identity.tenant_id)
    .execute(conn)?;
    let tenant = diesel::sql_query("SELECT state FROM public.tenants WHERE id=$1")
        .bind::<SqlUuid, _>(identity.tenant_id)
        .get_result::<TenantState>(conn)?;
    check_sign_in(true, &tenant.state, audience)?;
    evict_excess_sessions(conn, identity.tenant_id, identity.user_id, audience, now)?;
    diesel::sql_query(
        "INSERT INTO mp_identity.console_session
             (tenant_id, id, user_id, audience, mfa, created_at, last_seen_at, expires_at)
         VALUES ($1,$2,$3,$4,$5,$6,$6,$7)",
    )
    .bind::<SqlUuid, _>(identity.tenant_id)
    .bind::<SqlUuid, _>(identity.session_id)
    .bind::<BigInt, _>(identity.user_id)
    .bind::<Text, _>(audience.as_str())
    .bind::<Bool, _>(identity.mfa)
    .bind::<Timestamptz, _>(now)
    .bind::<Timestamptz, _>(now + absolute_ttl(audience))
    .execute(conn)?;
    issue_token(conn, identity)
}

/// Invalidates every console session after concurrent issuers have committed or rolled back.
#[cfg(feature = "redis-cache")]
pub(super) fn revoke_tenant_sessions(
    conn: &mut PgConnection,
    tenant: Uuid,
    now: DateTime<Utc>,
) -> Result<(), diesel::result::Error> {
    diesel::sql_query(
        "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1::text, 91))",
    )
    .bind::<SqlUuid, _>(tenant)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_identity.console_session SET revoked_at=$2 WHERE tenant_id=$1 AND revoked_at IS NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    Ok(())
}

/// Reads the MFA requirement for one account under its tenant transaction.
pub(super) fn mfa_required(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    user_id: i64,
) -> Result<bool, diesel::result::Error> {
    #[derive(QueryableByName)]
    struct Requirement {
        #[diesel(sql_type = Nullable<Bool>)]
        required: Option<bool>,
    }

    diesel::sql_query("SELECT mp_identity.console_mfa_required($1,$2) AS required")
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<BigInt, _>(user_id)
        .get_result::<Requirement>(conn)?
        .required
        .ok_or(diesel::result::Error::NotFound)
}

/// Internal failure types keep database diagnostics out of public credential responses.
enum SessionError {
    Refused(ErrorCode),
    Revoked,
    Unavailable,
}

impl From<ErrorCode> for SessionError {
    fn from(code: ErrorCode) -> Self {
        Self::Refused(code)
    }
}

impl From<RepositoryError> for SessionError {
    fn from(_: RepositoryError) -> Self {
        tracing::warn!("console session verification unavailable");
        Self::Unavailable
    }
}

impl From<diesel::result::Error> for SessionError {
    fn from(error: diesel::result::Error) -> Self {
        if error == diesel::result::Error::NotFound {
            return ErrorCode::TokenInvalid.into();
        }
        tracing::warn!("console session database operation failed");
        Self::Unavailable
    }
}

impl SessionError {
    /// Selects the public error after the database has committed or rolled back.
    fn code(self) -> ErrorCode {
        match self {
            Self::Refused(code) => code,
            Self::Revoked => ErrorCode::TokenInvalid,
            Self::Unavailable => ErrorCode::ServiceUnavailable,
        }
    }
}

/// Stable session coordinates resolved from a credential or a verified JWT.
#[derive(QueryableByName)]
struct SessionKey {
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    session_id: Uuid,
}

impl SessionKey {
    /// Enforces signed-session validity and the current account's Owner/Operator protection.
    #[cfg(feature = "redis-cache")]
    fn check_mfa_disable_actor(
        &self,
        conn: &mut PgConnection,
        audience: Audience,
        identity: &ConsoleIdentity,
        clock: &dyn Clock,
        lock: bool,
    ) -> Result<(), SessionError> {
        #[derive(QueryableByName)]
        struct Permission {
            #[diesel(sql_type = Nullable<Bool>)]
            forbidden: Option<bool>,
        }

        let account = self.active_account(conn, audience, identity, clock, lock)?;
        check_sign_in(account.is_active, &account.tenant_state, audience)?;
        let permission = diesel::sql_query(
            "SELECT mp_identity.console_mfa_disable_forbidden($1,$2) AS forbidden",
        )
        .bind::<SqlUuid, _>(identity.tenant_id)
        .bind::<BigInt, _>(identity.user_id)
        .get_result::<Permission>(conn)?;
        if permission.forbidden != Some(false) {
            return Err(ErrorCode::PermissionDenied.into());
        }
        Ok(())
    }

    /// Resolves the current account only when the persisted session matches all signed claims.
    fn active_account(
        &self,
        conn: &mut PgConnection,
        audience: Audience,
        identity: &ConsoleIdentity,
        clock: &dyn Clock,
        lock: bool,
    ) -> Result<Account, SessionError> {
        let account = Account::load(conn, self.tenant_id, identity.user_id, audience, lock)?;
        let session = self.load(conn, audience, lock)?;
        if session.user_id != identity.user_id || account.public_id != identity.public_id {
            return Err(ErrorCode::TokenInvalid.into());
        }
        if session.revoked_at.is_some() {
            return Err(SessionError::Revoked);
        }
        if session.expired(audience, clock.now())
            || session.mfa != identity.mfa
            || !account.is_active
        {
            return Err(ErrorCode::TokenInvalid.into());
        }
        Ok(account)
    }

    /// Resolves only the exact digest and expected audience before the tenant is known.
    fn locate(
        conn: &mut PgConnection,
        hash: &[u8; 32],
        audience: Audience,
    ) -> Result<Self, SessionError> {
        Ok(
            diesel::sql_query("SELECT * FROM mp_identity.locate_console_refresh($1,$2)")
                .bind::<Binary, _>(hash.as_slice())
                .bind::<Text, _>(audience.as_str())
                .get_result(conn)?,
        )
    }

    /// Reads the session, locking it when serializing refresh callers across instances.
    fn load(
        &self,
        conn: &mut PgConnection,
        audience: Audience,
        lock: bool,
    ) -> Result<Session, SessionError> {
        let query = "SELECT user_id, mfa, last_seen_at, expires_at, revoked_at FROM mp_identity.console_session
                     WHERE tenant_id = $1 AND id = $2 AND audience = $3";
        let query = if lock {
            format!("{query} FOR UPDATE")
        } else {
            query.into()
        };
        Ok(diesel::sql_query(query)
            .bind::<SqlUuid, _>(self.tenant_id)
            .bind::<SqlUuid, _>(self.session_id)
            .bind::<Text, _>(audience.as_str())
            .get_result(conn)?)
    }

    /// Checks the state of the exact presented digest inside the tenant transaction.
    fn token_consumed(
        &self,
        conn: &mut PgConnection,
        hash: &[u8; 32],
    ) -> Result<bool, SessionError> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Bool)]
            consumed: bool,
        }

        let row = diesel::sql_query(
            "SELECT consumed_at IS NOT NULL AS consumed FROM mp_identity.console_refresh_token
             WHERE tenant_id = $1 AND session_id = $2 AND token_hash = $3",
        )
        .bind::<SqlUuid, _>(self.tenant_id)
        .bind::<SqlUuid, _>(self.session_id)
        .bind::<Binary, _>(hash.as_slice())
        .get_result::<Row>(conn)?;
        Ok(row.consumed)
    }
}

/// Persistent state shared by every generation of a refresh credential.
#[derive(QueryableByName)]
struct Session {
    #[diesel(sql_type = BigInt)]
    user_id: i64,
    #[diesel(sql_type = Bool)]
    mfa: bool,
    #[diesel(sql_type = Timestamptz)]
    last_seen_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    revoked_at: Option<DateTime<Utc>>,
}

impl Session {
    /// Tests absolute and idle deadlines, including the exact boundary.
    fn expired(&self, audience: Audience, now: DateTime<Utc>) -> bool {
        now >= self.expires_at
            || idle_ttl(audience).is_some_and(|limit| now - self.last_seen_at >= limit)
    }
}

/// Live platform account attributes relevant to console session use.
#[derive(QueryableByName)]
struct Account {
    #[diesel(sql_type = SqlUuid)]
    public_id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    locale: Option<String>,
    #[diesel(sql_type = Bool)]
    is_active: bool,
    #[diesel(sql_type = Text)]
    tenant_state: String,
}

impl Account {
    /// Creates a session identity from the account row already locked by the issuer.
    fn new_identity(
        &self,
        audience: Audience,
        tenant_id: Uuid,
        user_id: i64,
        mfa: bool,
    ) -> ConsoleIdentity {
        ConsoleIdentity {
            tenant_id,
            user_id,
            public_id: self.public_id,
            session_id: Uuid::now_v7(),
            kind: audience.account_kind(),
            mfa,
        }
    }

    /// Locks a verified account and rechecks its password, throttle and sign-in eligibility.
    fn lock_for_password(
        conn: &mut PgConnection,
        proof: &VerifiedConsolePassword,
        now: DateTime<Utc>,
    ) -> Result<Self, SessionError> {
        proof.subject.lock(conn)?;
        if proof.subject.state(conn, now)? == ThrottleState::Locked {
            return Err(ErrorCode::AuthFailed.into());
        }
        let account = Self::load(
            conn,
            proof.account.tenant_id,
            proof.account.user_id,
            proof.audience,
            true,
        )?;
        if !proof.revalidate(conn, account.public_id)? {
            return Err(ErrorCode::AuthFailed.into());
        }
        check_sign_in(account.is_active, &account.tenant_state, proof.audience)?;
        Ok(account)
    }

    /// Reads the account and optionally serializes new sessions across identity service instances.
    fn load(
        conn: &mut PgConnection,
        tenant: Uuid,
        user: i64,
        audience: Audience,
        lock_for_issue: bool,
    ) -> Result<Self, SessionError> {
        let query = "SELECT u.public_id,u.locale,u.is_active,t.state AS tenant_state
             FROM public.users u JOIN public.tenants t ON t.id = u.tenant_id
             WHERE u.tenant_id = $1 AND u.id = $2 AND u.account_kind = $3 AND u.deleted_at IS NULL";
        let query = if lock_for_issue {
            format!("{query} FOR NO KEY UPDATE OF u")
        } else {
            query.into()
        };
        Ok(diesel::sql_query(query)
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(user)
            .bind::<Text, _>(audience.account_kind().as_str())
            .get_result(conn)?)
    }
}

/// Makes room for one new session while holding the matching account row lock.
fn evict_excess_sessions(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: i64,
    audience: Audience,
    now: DateTime<Utc>,
) -> Result<(), SessionError> {
    let limit = match audience {
        Audience::Dev => 10,
        Audience::Tenant => 5,
        Audience::Ops => 2,
    };
    let idle_cutoff = idle_ttl(audience).map(|ttl| now - ttl);
    // Lock candidates before filtering by idle time so an in-flight refresh is visible.
    let evicted = diesel::sql_query(
        "WITH candidates AS MATERIALIZED (
             SELECT id, created_at, last_seen_at FROM mp_identity.console_session
             WHERE tenant_id = $1 AND user_id = $2 AND audience = $3
               AND revoked_at IS NULL AND expires_at > $4
             ORDER BY id
             FOR NO KEY UPDATE
         ), excess AS (
             SELECT id FROM candidates WHERE $5::timestamptz IS NULL OR last_seen_at > $5
             ORDER BY created_at DESC, id DESC
             OFFSET $6
         )
         UPDATE mp_identity.console_session AS session SET revoked_at = $4
         FROM excess
         WHERE session.tenant_id = $1 AND session.user_id = $2 AND session.audience = $3
           AND session.id = excess.id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(user)
    .bind::<Text, _>(audience.as_str())
    .bind::<Timestamptz, _>(now)
    .bind::<Nullable<Timestamptz>, _>(idle_cutoff)
    .bind::<BigInt, _>(limit - 1)
    .execute(conn)?;
    tracing::debug!(
        audience = audience.as_str(),
        evicted,
        "checked console session limit"
    );
    Ok(())
}

/// Returns the idle window; developer sessions have only an absolute deadline.
fn idle_ttl(audience: Audience) -> Option<Duration> {
    match audience {
        Audience::Dev => None,
        Audience::Tenant => Some(Duration::hours(2)),
        Audience::Ops => Some(Duration::minutes(30)),
    }
}

/// Returns the fixed absolute lifetime, measured from the initial sign-in.
fn absolute_ttl(audience: Audience) -> Duration {
    match audience {
        Audience::Dev => Duration::days(7),
        Audience::Tenant => Duration::hours(12),
        Audience::Ops => Duration::hours(8),
    }
}

/// Stores only the SHA-256 digest of the newly generated credential.
fn issue_token(
    conn: &mut PgConnection,
    identity: ConsoleIdentity,
) -> Result<ConsoleRefreshGrant, SessionError> {
    let refresh = OpaqueToken::generate(TokenPrefix::ConsoleRefresh)
        .map_err(|_| SessionError::Unavailable)?;
    diesel::sql_query(
        "INSERT INTO mp_identity.console_refresh_token (token_hash,tenant_id,session_id) VALUES ($1,$2,$3)",
    )
    .bind::<Binary, _>(refresh.hash().to_vec())
    .bind::<SqlUuid, _>(identity.tenant_id)
    .bind::<SqlUuid, _>(identity.session_id)
    .execute(conn)?;
    Ok(ConsoleRefreshGrant { identity, refresh })
}
