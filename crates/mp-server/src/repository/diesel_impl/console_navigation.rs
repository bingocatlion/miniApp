//! Scoped console profile and navigation reads.

use diesel::{
    prelude::*,
    sql_types::{BigInt, Jsonb, Nullable, Text, Uuid as SqlUuid},
};
use uuid::Uuid;

use crate::{
    db::DbPool, models::Router, repository::RepositoryError, schema::routers,
    services::auth::console::ConsoleIdentity,
};

use super::tenant_tx::TenantTx;

/// Narrow account projection returned by the identity schema.
#[derive(QueryableByName)]
pub(crate) struct ProfileRow {
    #[diesel(sql_type = Text)]
    pub username: String,
    #[diesel(sql_type = Jsonb)]
    pub orgs: serde_json::Value,
    #[diesel(sql_type = Nullable<Text>)]
    pub i18n_override_etag: Option<String>,
}

/// Translation payload and revision read in the same PostgreSQL statement.
#[derive(QueryableByName)]
pub(crate) struct LocaleOverrideRow {
    #[diesel(sql_type = Text)]
    pub etag: String,
    #[diesel(sql_type = Jsonb)]
    pub messages: serde_json::Value,
}

/// Reads navigation data through the API's restricted PostgreSQL pool.
pub(crate) struct PgConsoleNavigation {
    pool: DbPool,
}

impl PgConsoleNavigation {
    /// Uses the console's existing serving connection pool.
    pub(crate) fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Looks up profile data using the authenticated session's account and tenant.
    pub(crate) async fn profile(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Option<ProfileRow>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, identity.tenant_id, |conn| {
                Ok(diesel::sql_query(
                    "SELECT username, orgs, i18n_override_etag
                     FROM mp_identity.console_navigation_profile($1,$2,$3,$4)",
                )
                .bind::<SqlUuid, _>(identity.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<SqlUuid, _>(identity.public_id)
                .bind::<Text, _>(identity.kind.as_str())
                .get_result(conn)
                .optional()?)
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    /// Reads display-only overrides for the signed staff member's tenant and language.
    pub(crate) async fn locale_overrides(
        &self,
        identity: ConsoleIdentity,
        locale: String,
    ) -> Result<Option<LocaleOverrideRow>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, identity.tenant_id, |conn| {
                Ok(diesel::sql_query(
                    "SELECT profile.i18n_override_etag AS etag,
                       coalesce(jsonb_object_agg(entry.key, entry.value)
                         FILTER (WHERE entry.key IS NOT NULL), '{}'::jsonb) AS messages
                     FROM mp_identity.console_navigation_profile($1,$2,$3,'tenant_staff') profile
                     LEFT JOIN mp_saas.tenant_i18n_override entry
                       ON entry.tenant_id = $1 AND entry.locale = $4
                       AND (starts_with(entry.key,'page.') OR starts_with(entry.key,'labels.'))
                     GROUP BY profile.i18n_override_etag",
                )
                .bind::<SqlUuid, _>(identity.tenant_id)
                .bind::<BigInt, _>(identity.user_id)
                .bind::<SqlUuid, _>(identity.public_id)
                .bind::<Text, _>(locale)
                .get_result(conn)
                .optional()?)
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    /// Reads the chosen surface's active global and tenant-specific menu rows.
    pub(crate) async fn menus(
        &self,
        tenant: Uuid,
        surface: &'static str,
    ) -> Result<Vec<Router>, RepositoryError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run(&mut conn, tenant, |conn| {
                Ok(routers::table
                    .filter(
                        routers::tenant_id
                            .eq(Some(tenant))
                            .or(routers::tenant_id.is_null()),
                    )
                    .filter(routers::surface.eq(surface))
                    .filter(routers::deleted_at.is_null())
                    .filter(routers::status.eq(1))
                    .select(Router::as_select())
                    .load(conn)?)
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }
}
