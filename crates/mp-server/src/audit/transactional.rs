//! Audit writes bound to the transaction that performs the audited operation.

use super::mirror::{self, AuditMirrorTarget};
use crate::{outbox::TenantTxConn, repository::RepositoryError};
use chrono::{DateTime, Utc};
use diesel::{
    sql_query,
    sql_types::{BigInt, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    RunQueryDsl,
};
use mp_observability::scrub::{redact_audit_json, redact_audit_text, REDACTED};
use serde_json::{json, Value};
use std::net::IpAddr;
use uuid::Uuid;

/// Metadata shared by all transactional audit actions.
pub struct AuditEntry {
    pub surface: String,
    pub actor_kind: String,
    pub actor_id: String,
    pub action: String,
    pub resource_ref: String,
    pub created_at: DateTime<Utc>,
    pub details: AuditDetails,
}

/// Required metadata varies by audit action class.
pub enum AuditDetails {
    /// Authentication outcome with an IP address and user agent.
    Auth {
        ip: IpAddr,
        user_agent: String,
        outcome: u32,
    },
    /// Administrative change with snapshots and its request identifier.
    Admin {
        request_id: Uuid,
        before: Value,
        after: Value,
    },
    /// State transition with its source, destination and explanation.
    State { before: Value, after: Value },
    /// Key lifecycle operation. The writer supplies the mask.
    Secret { key_id: String },
    /// A disclosure with field names and an optional request identifier, without field values.
    Disclosure {
        request_id: Option<Uuid>,
        fields: Vec<&'static str>,
    },
}

/// Validated optional columns for the selected audit class.
#[derive(Default)]
struct AuditColumns {
    request_id: Option<Uuid>,
    before: Option<Value>,
    after: Option<Value>,
    ip: Option<String>,
    user_agent: Option<String>,
}

impl AuditDetails {
    /// Checks class-specific requirements and projects the data into audit log columns.
    fn into_columns(self) -> Result<AuditColumns, RepositoryError> {
        match self {
            Self::Auth {
                ip,
                user_agent,
                outcome,
            } => {
                require_text("ua", &user_agent)?;
                Ok(AuditColumns {
                    ip: Some(ip.to_string()),
                    user_agent: Some(user_agent),
                    after: Some(json!({"outcome": outcome})),
                    ..Default::default()
                })
            }
            Self::Admin {
                request_id,
                before,
                after,
            } => {
                if request_id.is_nil() || before.is_null() || after.is_null() {
                    return Err(RepositoryError::Validation(
                        "ADMIN audit requires request_id, before and after".into(),
                    ));
                }
                Ok(AuditColumns {
                    request_id: Some(request_id),
                    before: Some(before),
                    after: Some(after),
                    ..Default::default()
                })
            }
            Self::State { before, after } => {
                require_text("before.from", before["from"].as_str().unwrap_or(""))?;
                require_text("after.to", after["to"].as_str().unwrap_or(""))?;
                require_text("after.reason", after["reason"].as_str().unwrap_or(""))?;
                Ok(AuditColumns {
                    before: Some(before),
                    after: Some(after),
                    ..Default::default()
                })
            }
            Self::Secret { key_id } => {
                require_text("key_id", &key_id)?;
                Ok(AuditColumns {
                    after: Some(json!({"key_id": key_id, "mask": REDACTED})),
                    ..Default::default()
                })
            }
            Self::Disclosure { request_id, fields } => {
                if fields.is_empty() {
                    return Err(RepositoryError::Validation(
                        "disclosure audit requires field names".into(),
                    ));
                }
                Ok(AuditColumns {
                    request_id,
                    after: Some(json!({"fields": fields})),
                    ..Default::default()
                })
            }
        }
    }
}

/// Appends an authoritative audit row on the caller's tenant transaction.
pub struct AuditWriter;

impl AuditWriter {
    /// Writes an authoritative audit row and queues its selected mirror in the same transaction.
    pub fn write_in_with_mirror(
        &self,
        tx: &mut TenantTxConn<'_>,
        entry: AuditEntry,
        target: AuditMirrorTarget,
    ) -> Result<(), RepositoryError> {
        self.append(tx, entry, Some(target))
    }

    /// Writes the audit row using the tenant and connection bound to `tx`.
    /// Propagate any error to abort the enclosing business transaction.
    pub fn write_in(
        &self,
        tx: &mut TenantTxConn<'_>,
        entry: AuditEntry,
    ) -> Result<(), RepositoryError> {
        self.append(tx, entry, None)
    }

    /// Writes one audit row and optionally enqueues its source coordinates.
    fn append(
        &self,
        tx: &mut TenantTxConn<'_>,
        mut entry: AuditEntry,
        mirror: Option<AuditMirrorTarget>,
    ) -> Result<(), RepositoryError> {
        for (field, value) in [
            ("surface", &mut entry.surface),
            ("actor_kind", &mut entry.actor_kind),
            ("actor_id", &mut entry.actor_id),
            ("action", &mut entry.action),
            ("resource_ref", &mut entry.resource_ref),
        ] {
            require_text(field, value)?;
            redact_audit_text(value);
        }
        let mut columns = entry.details.into_columns()?;
        for payload in [&mut columns.before, &mut columns.after]
            .into_iter()
            .flatten()
        {
            redact_audit_json(payload);
        }
        if let Some(user_agent) = &mut columns.user_agent {
            redact_audit_text(user_agent);
        }
        let tenant_id = tx.tenant_id();
        let audit_id = mirror
            .map(|_| mirror::reserve_id(tx.connection()))
            .transpose()?;
        tracing::debug!(target: "audit.writer", %tenant_id, "append transactional audit row");
        let inserted = sql_query(
            "INSERT INTO mp_audit.audit_log
                (id, tenant_id, surface, actor_kind, actor_id, action, resource_ref,
                 request_id, before, after, ip, ua, created_at)
             VALUES (COALESCE($1, nextval('mp_audit.audit_log_id_seq')),
                     $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::inet, $12, $13)",
        )
        .bind::<Nullable<BigInt>, _>(audit_id)
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<Text, _>(entry.surface)
        .bind::<Text, _>(entry.actor_kind)
        .bind::<Text, _>(entry.actor_id)
        .bind::<Text, _>(entry.action)
        .bind::<Text, _>(entry.resource_ref)
        .bind::<Nullable<SqlUuid>, _>(columns.request_id)
        .bind::<Nullable<Jsonb>, _>(columns.before)
        .bind::<Nullable<Jsonb>, _>(columns.after)
        .bind::<Nullable<Text>, _>(columns.ip)
        .bind::<Nullable<Text>, _>(columns.user_agent)
        .bind::<Timestamptz, _>(entry.created_at)
        .execute(tx.connection())?;
        if let Some((target, id)) = mirror.zip(audit_id) {
            mirror::enqueue(tx.connection(), tenant_id, id, entry.created_at, target)?;
        }
        tracing::debug!(target: "audit.writer", %tenant_id, inserted, "transactional audit row appended");
        Ok(())
    }
}

/// Rejects missing text without including the submitted data in diagnostics.
fn require_text(field: &str, value: &str) -> Result<(), RepositoryError> {
    if value.trim().is_empty() {
        return Err(RepositoryError::Validation(format!(
            "audit entry requires {field}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missing field yields a validation error naming that field.
    fn assert_missing(details: AuditDetails, field: &str) {
        let result = details.into_columns();
        assert!(
            matches!(result, Err(RepositoryError::Validation(ref e)) if e.contains(field)),
            "missing field {field}"
        );
    }

    /// AUTH requires a nonblank agent even when the address and outcome are valid.
    #[test]
    fn should_reject_auth_when_the_agent_is_blank() {
        assert_missing(
            AuditDetails::Auth {
                ip: "2001:db8::1".parse().unwrap(),
                user_agent: " ".into(),
                outcome: 0,
            },
            "ua",
        );
    }

    /// ADMIN requires a request ID and both snapshots.
    #[test]
    fn should_reject_admin_when_any_required_data_is_missing() {
        for (request_id, before, after, field) in [
            (Uuid::nil(), json!({}), json!({}), "request_id"),
            (Uuid::from_u128(1), Value::Null, json!({}), "before"),
            (Uuid::from_u128(1), json!({}), Value::Null, "after"),
        ] {
            assert_missing(
                AuditDetails::Admin {
                    request_id,
                    before,
                    after,
                },
                field,
            );
        }
    }

    /// STATE requires both endpoints and a nonblank reason.
    #[test]
    fn should_reject_state_when_any_transition_data_is_missing() {
        for (before, after, field) in [
            (
                json!({}),
                json!({"to": "published", "reason": "ok"}),
                "before.from",
            ),
            (
                json!({"from": "draft"}),
                json!({"reason": "ok"}),
                "after.to",
            ),
            (
                json!({"from": "draft"}),
                json!({"to": "published", "reason": "  "}),
                "after.reason",
            ),
        ] {
            assert_missing(AuditDetails::State { before, after }, field);
        }
    }

    /// An entry about a secret must identify the affected key.
    #[test]
    fn should_reject_secret_when_the_key_id_is_blank() {
        assert_missing(AuditDetails::Secret { key_id: " ".into() }, "key_id");
    }
}
