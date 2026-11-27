//! PostgreSQL access to a single recipient's tenant-console inbox.

use diesel::{
    connection::SimpleConnection,
    sql_types::{Array, BigInt, Bool, Jsonb, Nullable, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use serde_json::Value;
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::TenantTx;

/// Recipient identity resolved by the tenant console's authentication chain.
#[derive(Clone, Copy)]
pub(crate) struct Recipient {
    pub tenant_id: Uuid,
    pub user_id: i64,
}

/// Items and total captured by the same SQL statement, including empty pages.
#[derive(QueryableByName)]
pub(crate) struct InboxPage {
    #[diesel(sql_type = BigInt)]
    pub total: i64,
    #[diesel(sql_type = Array<Jsonb>)]
    pub items: Vec<Value>,
}

impl Recipient {
    /// Loads only this recipient's tenant notifications in stable creation order.
    pub(crate) fn list(
        self,
        conn: &mut PgConnection,
        unread: bool,
        newest_first: bool,
        limit: i64,
        offset: i64,
    ) -> Result<InboxPage, RepositoryError> {
        let direction = if newest_first { "DESC" } else { "ASC" };
        self.in_tenant(conn, |tx| {
            Ok(diesel::sql_query(format!(
                "WITH matching AS NOT MATERIALIZED (
                     SELECT id, kind, title_key, params, link, read_at, created_at
                       FROM mp_notify.inbox_item
                      WHERE tenant_id = $1 AND surface = 'tenant' AND recipient_user_id = $2
                        AND (NOT $3 OR read_at IS NULL)
                 )
                 SELECT (SELECT count(*) FROM matching) AS total,
                        ARRAY(SELECT to_jsonb(item) FROM matching AS item
                               ORDER BY created_at {direction}, id {direction}
                               LIMIT $4 OFFSET $5) AS items"
            ))
            .bind::<SqlUuid, _>(self.tenant_id)
            .bind::<BigInt, _>(self.user_id)
            .bind::<Bool, _>(unread)
            .bind::<BigInt, _>(limit)
            .bind::<BigInt, _>(offset)
            .get_result(tx)?)
        })
    }

    /// Marks selected unread items, or all unread items when no ID filter is supplied.
    pub(crate) fn mark_read(
        self,
        conn: &mut PgConnection,
        ids: Option<Vec<i64>>,
    ) -> Result<usize, RepositoryError> {
        self.in_tenant(conn, |tx| {
            Ok(diesel::sql_query(
                "UPDATE mp_notify.inbox_item SET read_at = CURRENT_TIMESTAMP
                  WHERE tenant_id = $1 AND surface = 'tenant' AND recipient_user_id = $2
                    AND read_at IS NULL AND ($3 IS NULL OR id = ANY($3))",
            )
            .bind::<SqlUuid, _>(self.tenant_id)
            .bind::<BigInt, _>(self.user_id)
            .bind::<Nullable<Array<BigInt>>, _>(ids)
            .execute(tx)?)
        })
    }

    /// Pins the tenant and notification role for the lifetime of the transaction.
    fn in_tenant<T>(
        self,
        conn: &mut PgConnection,
        f: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        TenantTx::run(conn, self.tenant_id, |tx| {
            tx.batch_execute("SET LOCAL ROLE mp_notify_app")?;
            f(tx)
        })
    }
}
