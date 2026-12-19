//! Project the tenant directory using the existing operations read-only scope.

use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text, Uuid as SqlUuid},
};
use uuid::Uuid;

use crate::pagination::{CreatedAtOnly, PageParams, SortDir};
use crate::repository::RepositoryError;

use super::{SystemScope, TenantTx};

#[derive(diesel::QueryableByName)]
pub(crate) struct TenantRow {
    #[diesel(sql_type = SqlUuid)]
    pub id: Uuid,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = Text)]
    pub state: String,
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    total: i64,
}

/// Lists real tenants and excludes the virtual system tenant.
pub(crate) fn list(
    conn: &mut PgConnection,
    params: PageParams<CreatedAtOnly>,
    state: Option<&str>,
) -> Result<(Vec<TenantRow>, i64), RepositoryError> {
    TenantTx::run_system(conn, SystemScope::OpsReadonly, |conn| {
        let total = diesel::sql_query(
            "SELECT count(*) AS total FROM public.tenants
             WHERE id <> $1 AND ($2 IS NULL OR state = $2)",
        )
        .bind::<SqlUuid, _>(Uuid::nil())
        .bind::<Nullable<Text>, _>(state)
        .get_result::<Count>(conn)?;
        let rows = diesel::sql_query(
            "SELECT id, name, state FROM public.tenants
             WHERE id <> $1 AND ($2 IS NULL OR state = $2)
             ORDER BY CASE WHEN $3 THEN created_at END ASC,
                      CASE WHEN NOT $3 THEN created_at END DESC, id
             LIMIT $4 OFFSET $5",
        )
        .bind::<SqlUuid, _>(Uuid::nil())
        .bind::<Nullable<Text>, _>(state)
        .bind::<Bool, _>(params.sort.dir == SortDir::Asc)
        .bind::<BigInt, _>(i64::from(params.page_size))
        .bind::<BigInt, _>(params.offset() as i64)
        .load::<TenantRow>(conn)?;
        Ok((rows, total.total))
    })
}
