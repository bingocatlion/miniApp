//! Authority reads for search performed under the serving tenant role.

use diesel::{
    sql_types::{BigInt, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::TenantTx;

#[derive(QueryableByName)]
struct Organization {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

/// Reads active organizations that list this account as a current member.
pub(crate) fn developer_orgs(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
) -> Result<Vec<Uuid>, RepositoryError> {
    let orgs = TenantTx::run(conn, tenant, |conn| {
        Ok(diesel::sql_query(
            "SELECT o.id
               FROM mp_developer.developer_org o
               JOIN mp_developer.developer_member m ON m.org_id = o.id
              WHERE o.tenant_id = $1 AND o.state = 'active'
                AND m.user_id = $2 AND m.state = 'active'
              ORDER BY o.id",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(actor)
        .load::<Organization>(conn)?)
    })?;
    tracing::debug!(%tenant, organizations = orgs.len(), "resolved developer search scope");
    Ok(orgs.into_iter().map(|org| org.id).collect())
}
