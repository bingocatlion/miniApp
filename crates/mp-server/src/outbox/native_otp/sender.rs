//! Fenced sender for native account notifications.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    sql_types::{BigInt, Binary, Integer, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use reqwest::{
    header::{HeaderValue, AUTHORIZATION},
    Client, StatusCode,
};
use serde::Serialize;
use url::{Host, Url};
use uuid::Uuid;

use crate::{
    services::tenant_key::TenantKeyService,
    worker::{Clock, Worker, WorkerCtx, WorkerError},
};

use super::{open_delivery, NativeOtpChannel};

const RETRY_SECONDS: [i64; 3] = [15, 60, 120];
const BATCH_LIMIT: usize = 8;
const DISPATCH_TIMEOUT: Duration = Duration::from_secs(8);

/// Configured HTTP adapter for the email and SMS notification services.
pub struct NativeOtpTransport {
    client: Client,
    email: Url,
    sms: Url,
    authorization: HeaderValue,
}

#[derive(Serialize)]
struct Notification<'a> {
    destination: &'a str,
    code: &'a str,
    expires_at: DateTime<Utc>,
}

impl NativeOtpTransport {
    /// Validates endpoints and binds an opaque notification-service credential.
    pub fn new(
        email: &str,
        sms: &str,
        bearer: &str,
        development: bool,
    ) -> Result<Self, &'static str> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {bearer}"))
            .ok()
            .filter(|_| {
                !bearer.is_empty() && !bearer.bytes().any(|byte| byte.is_ascii_whitespace())
            })
            .ok_or("invalid native OTP delivery credential")?;
        authorization.set_sensitive(true);
        Ok(Self {
            email: delivery_url(email, development)?,
            sms: delivery_url(sms, development)?,
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(DISPATCH_TIMEOUT)
                .build()
                .map_err(|_| "native OTP delivery client unavailable")?,
            authorization,
        })
    }

    /// Sends one notification with a durable request identity and interprets only its status.
    async fn send(
        &self,
        channel: NativeOtpChannel,
        challenge: Uuid,
        payload: Notification<'_>,
    ) -> Disposition {
        let url = match channel {
            NativeOtpChannel::Email => &self.email,
            NativeOtpChannel::Sms => &self.sms,
        };
        match self
            .client
            .post(url.clone())
            .header(AUTHORIZATION, self.authorization.clone())
            .header("Idempotency-Key", challenge.to_string())
            .json(&payload)
            .send()
            .await
            .map(|response| response.status())
        {
            Ok(status) if status.is_success() => Disposition::Delivered,
            Ok(status)
                if status.is_server_error()
                    || matches!(
                        status,
                        StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
                    ) =>
            {
                Disposition::Retry
            }
            Ok(_) => Disposition::Discard,
            Err(_) => Disposition::Retry,
        }
    }
}

/// Accepts HTTPS or, in development, an explicit loopback address.
fn delivery_url(value: &str, development: bool) -> Result<Url, &'static str> {
    let invalid = "invalid native OTP delivery endpoint";
    let url = Url::parse(value).map_err(|_| invalid)?;
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https" || development && loopback && url.scheme() == "http")
    {
        return Err(invalid);
    }
    Ok(url)
}

/// Drains the encrypted notification queue under the Notify lease.
pub struct NativeOtpSender {
    keys: Arc<TenantKeyService>,
    clock: Arc<dyn Clock>,
    transport: NativeOtpTransport,
}

#[derive(QueryableByName)]
struct Job {
    #[diesel(sql_type = SqlUuid)]
    challenge_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    channel: String,
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Integer)]
    attempts: i32,
}

#[derive(Clone, Copy, Debug)]
enum Disposition {
    Delivered,
    Retry,
    Discard,
}

impl NativeOtpSender {
    /// Creates a sender using the shared tenant key configuration.
    pub fn new(
        keys: Arc<TenantKeyService>,
        clock: Arc<dyn Clock>,
        transport: NativeOtpTransport,
    ) -> Self {
        Self {
            keys,
            clock,
            transport,
        }
    }

    /// Dispatches the notification within its remaining lifetime using a fresh tenant key lookup.
    async fn dispatch(&self, job: &Job) -> Disposition {
        let Ok(remaining) = (job.expires_at - self.clock.now()).to_std() else {
            return Disposition::Discard;
        };
        if remaining.is_zero() {
            return Disposition::Discard;
        }
        tokio::time::timeout(remaining.min(DISPATCH_TIMEOUT), async {
            let Ok(key) = self.keys.get_or_init(job.tenant_id).await else {
                return Disposition::Retry;
            };
            let channel = match job.channel.as_str() {
                "email" => NativeOtpChannel::Email,
                "sms" => NativeOtpChannel::Sms,
                _ => return Disposition::Discard,
            };
            let Some(secret) = open_delivery(
                job.tenant_id,
                job.challenge_id,
                channel,
                job.expires_at,
                &job.envelope,
                key.expose(),
            ) else {
                return Disposition::Discard;
            };
            let Some((code, destination)) =
                secret.split_at_checked(6).filter(|(code, destination)| {
                    code.bytes().all(|byte| byte.is_ascii_digit()) && !destination.is_empty()
                })
            else {
                return Disposition::Discard;
            };
            if self.clock.now() >= job.expires_at {
                return Disposition::Discard;
            }
            self.transport
                .send(
                    channel,
                    job.challenge_id,
                    Notification {
                        destination,
                        code,
                        expires_at: job.expires_at,
                    },
                )
                .await
        })
        .await
        .unwrap_or(Disposition::Retry)
    }

    /// Acknowledges receipt or sets a durable retry after rechecking the worker lease.
    async fn finish(
        &self,
        ctx: &WorkerCtx,
        job: Job,
        disposition: Disposition,
    ) -> Result<(), WorkerError> {
        let now = self.clock.now();
        let next = match disposition {
            Disposition::Retry => RETRY_SECONDS
                .get(job.attempts as usize)
                .and_then(|delay| now.checked_add_signed(TimeDelta::seconds(*delay)))
                .filter(|next| *next < job.expires_at),
            _ => None,
        };
        ctx.tx_blocking(move |conn| {
            let changed = if let Some(next) = next {
                diesel::sql_query(
                    "UPDATE mp_notify.native_otp_delivery SET attempts = attempts + 1, next_attempt_at = $4
                     WHERE tenant_id = $1 AND challenge_id = $2 AND attempts = $3",
                ).bind::<SqlUuid, _>(job.tenant_id).bind::<SqlUuid, _>(job.challenge_id)
                    .bind::<Integer, _>(job.attempts).bind::<Timestamptz, _>(next).execute(conn)?
            } else {
                diesel::sql_query(
                    "DELETE FROM mp_notify.native_otp_delivery WHERE tenant_id = $1 AND challenge_id = $2 AND attempts = $3",
                ).bind::<SqlUuid, _>(job.tenant_id).bind::<SqlUuid, _>(job.challenge_id)
                    .bind::<Integer, _>(job.attempts).execute(conn)?
            };
            tracing::debug!(tenant_id = %job.tenant_id, channel = %job.channel, changed, ?disposition,
                retry_scheduled = next.is_some(), "resolved native OTP output");
            Ok(())
        }).await
    }
}

#[async_trait]
impl Worker for NativeOtpSender {
    /// Returns the stable delivery lease name.
    fn name(&self) -> &'static str {
        "native_otp_sender"
    }

    /// Uses the notification role for cross-tenant outbox writes.
    fn domain(&self) -> &'static str {
        "notify"
    }

    /// Polls notifications once per second when the queue is idle.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Bounds jobs handled in each tick.
    fn batch_limit(&self) -> usize {
        BATCH_LIMIT
    }

    /// Drops expired jobs and dispatches a bounded batch without holding a database transaction over I/O.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let now = self.clock.now();
        let mut handled = ctx
            .tx_blocking(move |conn| {
                Ok(diesel::sql_query(
                    "WITH due AS (
                    SELECT challenge_id FROM mp_notify.native_otp_delivery WHERE expires_at <= $1
                    ORDER BY expires_at, challenge_id LIMIT $2 FOR UPDATE SKIP LOCKED
                )
                DELETE FROM mp_notify.native_otp_delivery pending USING due
                WHERE pending.challenge_id = due.challenge_id",
                )
                .bind::<Timestamptz, _>(now)
                .bind::<BigInt, _>(BATCH_LIMIT as i64)
                .execute(conn)?)
            })
            .await?;
        while handled < self.batch_limit() && !ctx.cancel.is_cancelled() {
            let now = self.clock.now();
            let job = ctx
                .tx_blocking(move |conn| {
                    Ok(diesel::sql_query(
                        "SELECT tenant_id, challenge_id, channel, envelope, expires_at, attempts
                     FROM mp_notify.native_otp_delivery
                     WHERE next_attempt_at <= $1 AND expires_at > $1
                     ORDER BY next_attempt_at, challenge_id LIMIT 1",
                    )
                    .bind::<Timestamptz, _>(now)
                    .get_result::<Job>(conn)
                    .optional()?)
                })
                .await?;
            let Some(job) = job else { break };
            let disposition = self.dispatch(&job).await;
            self.finish(ctx, job, disposition).await?;
            handled += 1;
        }
        Ok(handled)
    }
}
