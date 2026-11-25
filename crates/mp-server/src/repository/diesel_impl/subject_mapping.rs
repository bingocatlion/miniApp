//! Tenant-scoped OpenID and UnionID persistence.

use diesel::{
    sql_types::{Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::identity_derivation::{openid, unionid};
use uuid::Uuid;

use super::TenantTx;
use crate::repository::RepositoryError;

/// Application or organization scope of a pairwise subject.
#[derive(Debug, Clone, Copy)]
pub enum SubjectTarget {
    Miniapp(Uuid),
    Organization(Uuid),
}

struct MappingScope {
    id: Uuid,
    table: &'static str,
    target_table: &'static str,
    target_column: &'static str,
    subject_column: &'static str,
}

impl SubjectTarget {
    /// Selects the fixed SQL identifiers for the target type.
    fn mapping(self) -> MappingScope {
        match self {
            Self::Miniapp(id) => MappingScope {
                id,
                table: "mp_auth.openid_mapping",
                target_table: "mp_miniapp.miniapp",
                target_column: "miniapp_id",
                subject_column: "openid",
            },
            Self::Organization(id) => MappingScope {
                id,
                table: "mp_auth.unionid_mapping",
                target_table: "mp_developer.developer_org",
                target_column: "org_id",
                subject_column: "unionid",
            },
        }
    }
}

impl MappingScope {
    /// Joins the mapping to its user and target, validating both against the same tenant.
    fn scoped_mappings(&self) -> String {
        let Self {
            table,
            target_table,
            target_column,
            ..
        } = self;
        format!(
            "FROM {table} m
             JOIN mp_auth.mp_user u ON u.id = m.user_id
             JOIN {target_table} t ON t.id = m.{target_column} AND t.tenant_id = u.tenant_id
             WHERE u.tenant_id = $1 AND t.id = $2 AND u.state = 'active'"
        )
    }
}

#[derive(QueryableByName)]
struct SubjectRow {
    #[diesel(sql_type = Text)]
    subject: String,
}

#[derive(QueryableByName)]
struct UserRow {
    #[diesel(sql_type = SqlUuid)]
    user_id: Uuid,
}

/// PostgreSQL repository for persistent pairwise subjects.
pub struct SubjectMappingRepository;

impl SubjectMappingRepository {
    /// Returns the existing subject or persists a newly derived subject.
    pub fn get_or_create(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        user_id: Uuid,
        target: SubjectTarget,
        tenant_key: &[u8; 32],
    ) -> Result<String, RepositoryError> {
        let candidate = match target {
            SubjectTarget::Miniapp(id) => openid(tenant_key, user_id.as_bytes(), id.as_bytes()),
            SubjectTarget::Organization(id) => {
                unionid(tenant_key, user_id.as_bytes(), id.as_bytes())
            }
        };
        let scope = target.mapping();
        let MappingScope {
            id,
            table,
            target_table,
            target_column,
            subject_column,
        } = scope;
        let result = TenantTx::run(conn, tenant_id, |conn| {
            let inserted = diesel::sql_query(format!(
                "INSERT INTO {table} (user_id, {target_column}, {subject_column})
                 SELECT u.id, t.id, $4
                 FROM mp_auth.mp_user u
                 JOIN {target_table} t ON t.id = $2 AND t.tenant_id = u.tenant_id
                 WHERE u.tenant_id = $1 AND u.id = $3 AND u.state = 'active'
                 ON CONFLICT DO NOTHING
                 RETURNING {subject_column} AS subject"
            ))
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(id)
            .bind::<SqlUuid, _>(user_id)
            .bind::<Text, _>(&candidate)
            .get_result::<SubjectRow>(conn)
            .optional()?;
            if let Some(row) = inserted {
                return Ok(row.subject);
            }

            // Either unique index can see a concurrent insert first. A fresh statement only accepts
            // the committed value for this exact user and target.
            let stored = diesel::sql_query(format!(
                "SELECT m.{subject_column} AS subject {} AND u.id = $3",
                scope.scoped_mappings()
            ))
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(id)
            .bind::<SqlUuid, _>(user_id)
            .get_result::<SubjectRow>(conn)
            .optional()?;
            stored.map(|row| row.subject).ok_or_else(|| {
                RepositoryError::NotFound("active user and target in tenant scope".into())
            })
        });
        tracing::debug!(%tenant_id, ?target, resolved = result.is_ok(), "pairwise subject allocation");
        result
    }

    /// Resolves a subject within the specified tenant and target.
    pub fn lookup_user(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        target: SubjectTarget,
        subject: &str,
    ) -> Result<Option<Uuid>, RepositoryError> {
        let scope = target.mapping();
        let row = TenantTx::run(conn, tenant_id, |conn| {
            Ok(diesel::sql_query(format!(
                "SELECT m.user_id {} AND m.{} = $3",
                scope.scoped_mappings(),
                scope.subject_column
            ))
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(scope.id)
            .bind::<Text, _>(subject)
            .get_result::<UserRow>(conn)
            .optional()?)
        })?;
        tracing::debug!(%tenant_id, ?target, found = row.is_some(), "pairwise subject resolution");
        Ok(row.map(|row| row.user_id))
    }
}
