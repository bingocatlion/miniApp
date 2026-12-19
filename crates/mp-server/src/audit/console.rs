//! Transactional console authentication events limited to outcome and trusted actor metadata.

use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
};

use actix_web::{http::header::USER_AGENT, web, HttpRequest};
use chrono::{DateTime, Utc};
use diesel::PgConnection;
use uuid::Uuid;

use super::{AuditDetails, AuditEntry, AuditLogManager};
use crate::{
    outbox::TenantTxConn,
    repository::{diesel_impl::TenantTx, RepositoryError},
    services::auth::console::Audience,
};

tokio::task_local! {
    static AUTH_AUDIT: Arc<ConsoleRequest>;
}

struct ConsoleRequest {
    manager: Arc<AuditLogManager>,
    ip: IpAddr,
    user_agent: String,
}

/// Supplies audit metadata exclusively for console credential handlers and their database work.
pub(crate) async fn scope<F: Future>(request: &HttpRequest, operation: F) -> F::Output {
    let Some(manager) = request
        .app_data::<web::Data<Arc<AuditLogManager>>>()
        .map(web::Data::get_ref)
        .filter(|manager| manager.is_enabled())
    else {
        return operation.await;
    };
    let ip = request
        .peer_addr()
        .map(|address| address.ip().to_canonical())
        .unwrap_or(Ipv4Addr::UNSPECIFIED.into());
    let user_agent = request
        .headers()
        .get(USER_AGENT)
        .and_then(|header| header.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .chars()
        .take(256)
        .collect();
    AUTH_AUDIT
        .scope(
            Arc::new(ConsoleRequest {
                manager: manager.clone(),
                ip,
                user_agent,
            }),
            operation,
        )
        .await
}

/// Captured before crossing into a PostgreSQL blocking worker.
pub(crate) struct ConsoleAudit(Option<Arc<ConsoleRequest>>);

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Login,
    LoginLocked,
    Refresh,
    Logout,
    MfaVerify,
    #[cfg(feature = "redis-cache")]
    MfaEnroll,
    #[cfg(feature = "redis-cache")]
    MfaDisable,
}

impl Action {
    /// Uses stable audit IDs for console authentication and throttle transitions.
    fn name(self) -> &'static str {
        match self {
            Self::Login => "auth.login",
            Self::LoginLocked => "auth.login.locked",
            Self::Refresh => "auth.refresh",
            Self::Logout => "auth.logout",
            Self::MfaVerify => "auth.mfa.verify",
            #[cfg(feature = "redis-cache")]
            Self::MfaEnroll => "auth.mfa.enroll",
            #[cfg(feature = "redis-cache")]
            Self::MfaDisable => "auth.mfa.disable",
        }
    }
}

impl ConsoleAudit {
    /// Obtains the audit sink and bounded request metadata of the calling HTTP operation.
    pub(crate) fn capture() -> Self {
        Self(AUTH_AUDIT.try_with(Arc::clone).ok())
    }

    /// Reports whether an audit backend was configured for the request.
    pub(crate) fn enabled(&self) -> bool {
        self.0.is_some()
    }

    /// Appends an AUTH event in the caller's existing, actor-scoped database transaction.
    pub(crate) fn record(
        &self,
        connection: &mut PgConnection,
        audience: Audience,
        actor: (Uuid, i64),
        action: Action,
        outcome: u32,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let Some(request) = &self.0 else {
            return Ok(());
        };
        request.write(
            &mut TenantTxConn::new(connection, actor.0),
            audience,
            Some(actor.1),
            action,
            outcome,
            now,
        )
    }

    /// Records unauthenticated attempts in the system tenant without retaining the submitted login.
    pub(crate) fn anonymous(
        &self,
        connection: &mut PgConnection,
        audience: Audience,
        action: Action,
        outcome: u32,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let Some(request) = &self.0 else {
            return Ok(());
        };
        TenantTx::run_outbox(connection, Uuid::nil(), |tx| {
            request.write(tx, audience, None, action, outcome, now)
        })
    }
}

impl ConsoleRequest {
    /// Uses the platform's typed AUTH columns and configured durable mirror.
    fn write(
        &self,
        tx: &mut TenantTxConn<'_>,
        audience: Audience,
        actor: Option<i64>,
        action: Action,
        outcome: u32,
        now: DateTime<Utc>,
    ) -> Result<(), RepositoryError> {
        let surface = match audience {
            Audience::Dev => "dev",
            Audience::Tenant => "tenant",
            Audience::Ops => "admin",
        };
        let (actor_kind, actor_id) = actor.map_or_else(
            || ("anonymous", "anonymous".into()),
            |id| ("user", id.to_string()),
        );
        self.manager.write_in(
            tx,
            AuditEntry {
                surface: surface.into(),
                actor_kind: actor_kind.into(),
                actor_id,
                action: action.name().into(),
                resource_ref: "console_session".into(),
                created_at: now,
                details: AuditDetails::Auth {
                    ip: self.ip,
                    user_agent: self.user_agent.clone(),
                    outcome,
                },
            },
        )
    }
}
