//! Resolves existing platform mappings for an authenticated peer registration.

use diesel::{
    sql_types::{BigInt, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::tenant_tx::TenantTx;
use crate::repository::RepositoryError;

/// Platform identity behind a scoped IM connection.
#[derive(QueryableByName)]
pub(crate) struct PeerCertificateBinding {
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub user_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
}

/// Maps only the exact tenant, app, account, and device authenticated by the gateway.
pub(crate) fn read(
    connection: &mut PgConnection,
    tenant: Uuid,
    app: i64,
    account: i64,
    device: i64,
) -> Result<Option<PeerCertificateBinding>, RepositoryError> {
    TenantTx::run(connection, tenant, |connection| {
        Ok(diesel::sql_query(
            "SELECT host_app_id, user_id, device_key_id FROM mp_im.peer_certificate_binding($1,$2,$3,$4)",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app)
        .bind::<BigInt, _>(account)
        .bind::<BigInt, _>(device)
        .get_result(connection)
        .optional()?)
    })
}
