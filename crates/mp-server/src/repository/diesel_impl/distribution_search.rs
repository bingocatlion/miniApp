//! Tenant-scoped search settings and current release visibility for signed hosts.

use diesel::{
    sql_query,
    sql_types::{Array, BigInt, Nullable, Text, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::tenant_tx::TenantTx;
use crate::repository::RepositoryError;

/// Current plan and locale settings of the signed host's tenant.
#[derive(QueryableByName)]
pub(crate) struct SearchSettings {
    #[diesel(sql_type = Text)]
    pub(crate) tier: String,
    #[diesel(sql_type = Text)]
    pub(crate) default_locale: String,
}

/// Current public fields for an app with an approved binding and a stable release.
#[derive(QueryableByName)]
pub(crate) struct VisibleRelease {
    #[diesel(sql_type = SqlUuid)]
    pub(crate) id: Uuid,
    #[diesel(sql_type = Text)]
    pub(crate) app_id: String,
    #[diesel(sql_type = Text)]
    pub(crate) name: String,
    #[diesel(sql_type = Nullable<Text>)]
    pub(crate) category: Option<String>,
    #[diesel(sql_type = BigInt)]
    pub(crate) version_code: i64,
    #[diesel(sql_type = Nullable<Text>)]
    pub(crate) icon_id: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    pub(crate) icon_bucket: Option<String>,
}

/// Reads the assigned plan, or the default plan when the tenant has no assignment.
pub(crate) fn settings(
    conn: &mut PgConnection,
    tenant: Uuid,
    host: Uuid,
) -> Result<SearchSettings, RepositoryError> {
    TenantTx::run(conn, tenant, |conn| {
        Ok(sql_query(
            "SELECT COALESCE(p.search_tier, 'keyword') AS tier, t.default_locale
               FROM public.tenants t
               JOIN mp_identity.host_app h ON h.tenant_id = t.id AND h.id = $2 AND h.state = 'active'
               LEFT JOIN LATERAL (
                    SELECT search_tier FROM mp_saas.tenant_plan
                     WHERE id = t.plan_id OR (t.plan_id IS NULL AND is_default)
                     ORDER BY id LIMIT 1
               ) p ON true
              WHERE t.id = $1 AND t.state = 'active'",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(host)
        .get_result(conn)?)
    })
}

/// Checks a bounded engine page against PostgreSQL in one scoped read.
pub(crate) fn visible_releases(
    conn: &mut PgConnection,
    tenant: Uuid,
    host: Uuid,
    apps: &[Uuid],
    locale: &str,
    default_locale: &str,
) -> Result<Vec<VisibleRelease>, RepositoryError> {
    if apps.is_empty() {
        return Ok(Vec::new());
    }
    TenantTx::run(conn, tenant, |conn| {
        Ok(sql_query(
            "SELECT a.id, a.app_id, COALESCE(localized.name, default_name.name, a.name) AS name,
                    a.category, r.version_code, f.file_id::text AS icon_id, f.bucket::text AS icon_bucket
               FROM mp_miniapp.miniapp a
               JOIN public.tenants t ON t.id = a.tenant_id AND t.state = 'active'
               JOIN mp_identity.host_app h ON h.id = $2 AND h.tenant_id = a.tenant_id AND h.state = 'active'
               JOIN mp_release.miniapp_host_binding b ON b.tenant_id = a.tenant_id
                    AND b.miniapp_id = a.id AND b.host_app_id = h.id AND b.state = 'approved'
               JOIN mp_release.release r ON r.tenant_id = a.tenant_id AND r.miniapp_id = a.id
                    AND r.slot = 'stable' AND r.state = 'active'
               LEFT JOIN mp_miniapp.miniapp_i18n localized ON localized.miniapp_id = a.id AND localized.locale = $4
               LEFT JOIN mp_miniapp.miniapp_i18n default_name ON default_name.miniapp_id = a.id AND default_name.locale = $5
               LEFT JOIN public.files f ON f.id = a.icon_file_id AND f.tenant_id = a.tenant_id
                    AND f.deleted_at IS NULL AND f.upload_status = 'completed' AND f.encrypt_type = 'none'
              WHERE a.tenant_id = $1 AND a.id = ANY($3) AND a.state = 'active' AND a.listing = 'listed'",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(host)
        .bind::<Array<SqlUuid>, _>(apps)
        .bind::<Text, _>(locale)
        .bind::<Text, _>(default_locale)
        .load(conn)?)
    })
}
