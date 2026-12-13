//! Fenced SMTP delivery of native account OTPs from the Notify mail queue.

use std::{env, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use diesel::{
    sql_types::{BigInt, Integer, Jsonb, Nullable, Text, Timestamptz},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use lettre::{
    message::{
        header::{ContentTransferEncoding, ContentType},
        Mailbox,
    },
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde_json::Value;
use tokio::runtime::Handle;
use url::{Host, Url};

use crate::{
    repository::RepositoryError,
    worker::{Worker, WorkerCtx, WorkerError},
};

pub const LEASE_NAME: &str = "mail_sender";
const SMTP_TIMEOUT: Duration = Duration::from_secs(8);
const RETRY_DELAY_SECONDS: [i64; 3] = [60, 600, 3600];

/// Sends one currently due email OTP at a time under the existing Notify worker lease.
#[derive(Clone)]
pub struct MailSender {
    transport: Arc<AsyncSmtpTransport<Tokio1Executor>>,
    from: Mailbox,
}

#[derive(QueryableByName)]
struct QueueItem {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    to_addr: String,
    #[diesel(sql_type = Text)]
    template: String,
    #[diesel(sql_type = Jsonb)]
    params: Value,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Text>)]
    subject: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    body: Option<String>,
}

enum Delivery {
    Sent,
    Failed,
    Expired,
    RetryAt(DateTime<Utc>),
}

impl MailSender {
    /// Loads the existing Notify SMTP settings for a worker process.
    pub fn from_environment(run_mode: &str) -> Result<Option<Self>, WorkerError> {
        match env::var("MAIL_TRANSPORT").as_deref() {
            Err(env::VarError::NotPresent) | Ok("disabled") => Ok(None),
            Ok("smtp") => {
                let url = env::var("SMTP_URL")
                    .map_err(|_| WorkerError::Other("SMTP_URL is required".into()))?;
                let domain = env::var("MAIL_FROM_DOMAIN")
                    .map_err(|_| WorkerError::Other("MAIL_FROM_DOMAIN is required".into()))?;
                Self::smtp(&url, &domain, run_mode).map(Some)
            }
            _ => Err(WorkerError::Other(
                "invalid or unsupported MAIL_TRANSPORT".into(),
            )),
        }
    }

    /// Builds a TLS-protected SMTP client or an unauthenticated local test client.
    pub fn smtp(url: &str, from_domain: &str, run_mode: &str) -> Result<Self, WorkerError> {
        let invalid_url = || WorkerError::Other("invalid SMTP URL or TLS mode".into());
        let parsed = Url::parse(url).map_err(|_| invalid_url())?;
        if !allowed_smtp_url(&parsed, run_mode) {
            return Err(invalid_url());
        }
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url)
            .map_err(|_| invalid_url())?
            .timeout(Some(SMTP_TIMEOUT))
            .build();
        let from = Address::new("no-reply", from_domain)
            .map_err(|_| WorkerError::Other("invalid MAIL_FROM_DOMAIN".into()))?;
        Ok(Self {
            transport: Arc::new(transport),
            from: Mailbox::new(None, from),
        })
    }

    /// Claims and completes one row while the lease fence and queue row lock remain held.
    fn deliver_due(
        &self,
        conn: &mut PgConnection,
        runtime: Handle,
    ) -> Result<usize, RepositoryError> {
        let now = Utc::now();
        let queued = diesel::sql_query(
            "SELECT q.id, q.to_addr, q.template, q.params, q.attempts, q.created_at, t.subject, t.body
             FROM mp_notify.mail_queue q
             LEFT JOIN LATERAL (
                 SELECT subject, body FROM mp_notify.mail_template m WHERE m.template = q.template
                   AND ((m.tenant_id = q.tenant_id AND m.locale = q.locale)
                        OR (m.tenant_id = '00000000-0000-0000-0000-000000000000'
                            AND m.locale IN (q.locale, 'zh-CN')))
                 ORDER BY CASE WHEN m.tenant_id = q.tenant_id AND m.locale = q.locale THEN 0
                               WHEN m.locale = q.locale THEN 1 ELSE 2 END LIMIT 1
             ) t ON true
             WHERE q.state = 'pending' AND q.template IN ('native_registration_otp', 'native_login_otp')
               AND q.next_attempt_at <= $1
             ORDER BY q.next_attempt_at, q.id LIMIT 1 FOR UPDATE OF q SKIP LOCKED",
        )
        .bind::<Timestamptz, _>(now)
        .get_result::<QueueItem>(conn)
        .optional()?;
        let Some(queued) = queued else {
            return Ok(0);
        };
        let expires = queued.params["expires_at"]
            .as_str()
            .and_then(|value| value.parse::<DateTime<Utc>>().ok());
        let (delivery, attempted) = match expires {
            None => (Delivery::Failed, false),
            Some(expires) if expires <= Utc::now() => (Delivery::Expired, false),
            Some(expires) => match self.render(&queued) {
                Some(message) => {
                    let budget = (expires - Utc::now())
                        .to_std()
                        .unwrap_or_default()
                        .min(SMTP_TIMEOUT);
                    if budget.is_zero() {
                        (Delivery::Expired, false)
                    } else {
                        let result = runtime.block_on(async {
                            tokio::time::timeout(budget, self.transport.send(message)).await
                        });
                        let outcome = match result {
                            Ok(Ok(_)) => Delivery::Sent,
                            Ok(Err(error)) if error.is_permanent() => Delivery::Failed,
                            _ => retry_delivery(queued.attempts, Utc::now(), expires),
                        };
                        (outcome, true)
                    }
                }
                None => (Delivery::Failed, false),
            },
        };
        finish_delivery(conn, queued.id, delivery, attempted)?;
        Ok(1)
    }

    /// Renders the email template with a bounded, digits-only code.
    fn render(&self, queued: &QueueItem) -> Option<Message> {
        let code = queued.params["code"].as_str()?;
        let subject = queued.subject.as_deref()?;
        let body = queued.body.as_deref()?;
        if code.len() != 6
            || !code.bytes().all(|byte| byte.is_ascii_digit())
            || subject.is_empty()
            || subject.len() > 256
            || subject.contains(['\r', '\n'])
            || body.len() > 4096
            || !body.contains("{{code}}")
        {
            return None;
        }
        let to: Address = queued.to_addr.parse().ok()?;
        let purpose = if queued.template == "native_login_otp" {
            "login-otp"
        } else {
            "registration"
        };
        let message_id = format!(
            "<{purpose}.{}.{}@{}>",
            queued.id,
            queued.created_at.timestamp_micros(),
            self.from.email.domain()
        );
        Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to))
            .message_id(Some(message_id))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::QuotedPrintable)
            .body(body.replace("{{code}}", code))
            .ok()
    }
}

#[async_trait]
impl Worker for MailSender {
    /// The existing role-selected Notify lease name.
    fn name(&self) -> &'static str {
        LEASE_NAME
    }

    /// Uses the cross-tenant Notify worker role on the outbox transaction.
    fn domain(&self) -> &'static str {
        "notify"
    }

    /// Polls immediately for additional work, with a short idle delay.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Bounds transaction and heartbeat contention to one SMTP delivery per tick.
    fn batch_limit(&self) -> usize {
        1
    }

    /// Sends while the fenced write is active and records only an acknowledged receipt as sent.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let worker = self.clone();
        let runtime = Handle::current();
        ctx.tx_blocking(move |conn| worker.deliver_due(conn, runtime))
            .await
    }
}
/// Permits only SMTPS, required STARTTLS, or an unauthenticated development loopback relay.
fn allowed_smtp_url(url: &Url, run_mode: &str) -> bool {
    let tls: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| key == "tls")
        .map(|(_, value)| value)
        .collect();
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => {
            name.eq_ignore_ascii_case("localhost")
                || name
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        None => return false,
    };
    match (url.scheme(), tls.as_slice()) {
        ("smtps", []) => true,
        ("smtp", [mode]) => mode == "required",
        ("smtp", []) => {
            loopback
                && matches!(run_mode, "development" | "test")
                && url.username().is_empty()
                && url.password().is_none()
        }
        _ => false,
    }
}

/// Computes the next permitted attempt without scheduling delivery beyond the OTP deadline.
fn retry_delivery(attempts: i32, now: DateTime<Utc>, expires: DateTime<Utc>) -> Delivery {
    let Some(seconds) = RETRY_DELAY_SECONDS.get(attempts.max(0) as usize) else {
        return Delivery::Failed;
    };
    let due = now + TimeDelta::seconds(*seconds);
    if due >= expires {
        Delivery::Expired
    } else {
        Delivery::RetryAt(due)
    }
}

/// Acknowledges, reschedules, or discards the row and scrubs the plaintext from terminal states.
fn finish_delivery(
    conn: &mut PgConnection,
    id: i64,
    delivery: Delivery,
    attempted: bool,
) -> Result<(), RepositoryError> {
    let (state, due) = match delivery {
        Delivery::Sent => ("sent", None),
        Delivery::Failed => ("failed", None),
        Delivery::Expired => ("expired", None),
        Delivery::RetryAt(time) => ("pending", Some(time)),
    };
    diesel::sql_query(
        "UPDATE mp_notify.mail_queue SET state = $2, attempts = attempts + $3,
        next_attempt_at = coalesce($4, next_attempt_at),
        params = CASE WHEN $2 = 'pending' THEN params ELSE params - 'code' END
        WHERE id = $1 AND state = 'pending'",
    )
    .bind::<BigInt, _>(id)
    .bind::<Text, _>(state)
    .bind::<Integer, _>(i32::from(attempted))
    .bind::<Nullable<Timestamptz>, _>(due)
    .execute(conn)?;
    tracing::debug!(
        mail_id = id,
        state,
        attempted,
        "native OTP mail outbox updated"
    );
    Ok(())
}
