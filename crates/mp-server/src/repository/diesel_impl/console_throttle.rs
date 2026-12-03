//! Serialized console password attempts within their shared PostgreSQL throttle subject.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Bool, Integer, Nullable, Text, Timestamptz},
    Connection, OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::clock::Clock;
use zeroize::Zeroizing;

use crate::{
    audit::console::{Action as AuditAction, ConsoleAudit},
    errors::ErrorCode,
    repository::RepositoryError,
    services::auth::console::Audience,
};

use super::console_accounts::{verify_primary, VerifiedConsolePassword};

/// A keyed, audience-bound throttle subject shared across identity service instances.
#[derive(Clone)]
pub(crate) struct ConsoleThrottleSubject(pub(crate) String);

#[derive(PartialEq, Eq)]
pub(super) enum ThrottleState {
    Ready,
    CaptchaRequired,
    Locked,
}

impl ConsoleThrottleSubject {
    /// Serializes account attempts across the full primary verification transaction.
    pub(super) fn lock(&self, conn: &mut PgConnection) -> Result<(), RepositoryError> {
        diesel::sql_query(
            "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 69))",
        )
        .bind::<Text, _>(&self.0)
        .execute(conn)?;
        Ok(())
    }

    /// Returns the state using the injected clock, including the exact lock boundary.
    pub(super) fn state(
        &self,
        conn: &mut PgConnection,
        now: DateTime<Utc>,
    ) -> Result<ThrottleState, RepositoryError> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(sql_type = Integer)]
            failures: i32,
            #[diesel(sql_type = Nullable<Timestamptz>)]
            locked_until: Option<DateTime<Utc>>,
        }

        let row = diesel::sql_query("SELECT * FROM mp_identity.read_console_sign_in_throttle($1)")
            .bind::<Text, _>(&self.0)
            .get_result::<Row>(conn)
            .optional()?;
        Ok(match row {
            Some(Row {
                locked_until: Some(until),
                ..
            }) if now < until => ThrottleState::Locked,
            Some(Row {
                failures,
                locked_until: None,
            }) if failures >= 5 => ThrottleState::CaptchaRequired,
            _ => ThrottleState::Ready,
        })
    }

    /// Records a failed password or clears the subject inside a successful issuance transaction.
    pub(super) fn record(
        &self,
        conn: &mut PgConnection,
        now: DateTime<Utc>,
        success: bool,
    ) -> Result<(), RepositoryError> {
        diesel::sql_query("SELECT mp_identity.write_console_sign_in_throttle($1,$2,$3)")
            .bind::<Text, _>(&self.0)
            .bind::<Timestamptz, _>(now)
            .bind::<Bool, _>(success)
            .execute(conn)?;
        Ok(())
    }
}

/// A normalized login and its zeroizing credential, scoped to one throttle subject.
pub(crate) struct ConsoleAttempt {
    pub(crate) audience: Audience,
    pub(crate) subject: ConsoleThrottleSubject,
    pub(crate) login: String,
    pub(crate) host: Option<String>,
    pub(crate) password: Zeroizing<String>,
}

/// Results requiring no network activity while the transaction is open.
pub(crate) enum PasswordCheck {
    Verified(VerifiedConsolePassword),
    Rejected(ErrorCode),
    CaptchaRequired,
}

/// Checks the threshold and records password failures under the same subject lock.
pub(crate) fn verify_attempt(
    conn: &mut PgConnection,
    attempt: &ConsoleAttempt,
    clock: &dyn Clock,
    captcha_verified: bool,
    audit: &ConsoleAudit,
) -> Result<PasswordCheck, RepositoryError> {
    conn.transaction(|conn| {
        attempt.subject.lock(conn)?;
        let now = clock.now();
        match attempt.subject.state(conn, now)? {
            ThrottleState::Locked => {
                audit.anonymous(
                    conn,
                    attempt.audience,
                    AuditAction::Login,
                    ErrorCode::AuthFailed.code() as u32,
                    now,
                )?;
                return Ok(PasswordCheck::Rejected(ErrorCode::AuthFailed));
            }
            ThrottleState::CaptchaRequired if !captcha_verified => {
                return Ok(PasswordCheck::CaptchaRequired)
            }
            _ => {}
        }
        Ok(match verify_primary(conn, attempt)? {
            Ok(proof) => PasswordCheck::Verified(proof),
            Err(code) => {
                if code == ErrorCode::AuthFailed {
                    attempt.subject.record(conn, now, false)?;
                    if audit.enabled() && attempt.subject.state(conn, now)? == ThrottleState::Locked
                    {
                        audit.anonymous(
                            conn,
                            attempt.audience,
                            AuditAction::LoginLocked,
                            code.code() as u32,
                            now,
                        )?;
                    }
                }
                audit.anonymous(
                    conn,
                    attempt.audience,
                    AuditAction::Login,
                    code.code() as u32,
                    now,
                )?;
                PasswordCheck::Rejected(code)
            }
        })
    })
}
