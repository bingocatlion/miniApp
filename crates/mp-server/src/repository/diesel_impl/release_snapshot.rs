//! Tenant-scoped PostgreSQL read model for distribution.

use std::collections::{HashMap, HashSet};

use diesel::sql_types::{BigInt, Jsonb, Nullable, Text, Uuid as SqlUuid};
use diesel::{OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
pub use mp_dist::ReleaseSlot;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::repository::RepositoryError;

use super::tenant_tx::TenantTx;

/// Miniapp state used by manifest and launch decisions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MiniAppState {
    Draft,
    Active,
    Suspended,
    Tombstoned,
}

/// Tenant state carried by the same scoped snapshot.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantState {
    Pending,
    Active,
    Suspended,
    Tombstoned,
}

/// Listing state used by manifest and launch decisions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingState {
    Unlisted,
    Listed,
    Delisted,
    TenantOffline,
    PlatformOffline,
}

/// All fields needed to evaluate a miniapp's manifest and launch state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReleaseSnapshot {
    pub tenant_id: Uuid,
    pub miniapp_id: Uuid,
    pub state: MiniAppState,
    pub listing: ListingState,
    pub tenant_state: TenantState,
    pub default_locale: String,
    pub stable: Option<ReleaseSlot>,
    pub candidate: Option<ReleaseSlot>,
    pub host_ids: HashSet<Uuid>,
    pub i18n_names: HashMap<String, String>,
    pub default_name: String,
    pub capabilities: Vec<String>,
    pub approved_scopes: Vec<String>,
}

/// Network domains allowed for each SDK capability in the host key's environment.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct LaunchAllowedDomains {
    pub request: Vec<String>,
    pub upload: Vec<String>,
    pub download: Vec<String>,
    pub socket: Vec<String>,
}

/// Runtime identity, package entry and network policy for one authorized launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchRuntimeSettings {
    pub app_id: String,
    pub entry_path: Option<String>,
    pub allowed_domains: LaunchAllowedDomains,
}

#[derive(QueryableByName)]
struct LaunchRuntimeSettingsRow {
    #[diesel(sql_type = Text)]
    app_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    entry_path: Option<String>,
    #[diesel(sql_type = Jsonb)]
    allowed_domains: serde_json::Value,
}

/// Reads launch runtime settings after the service has authorized the miniapp and host.
pub fn load_launch_runtime_settings(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    miniapp_id: Uuid,
    version_code: Option<i64>,
    environment: &str,
) -> Result<Option<LaunchRuntimeSettings>, RepositoryError> {
    let settings = TenantTx::run(conn, tenant_id, |conn| {
        let row = diesel::sql_query(LAUNCH_SETTINGS_QUERY)
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<SqlUuid, _>(miniapp_id)
            .bind::<Nullable<BigInt>, _>(version_code)
            .bind::<Text, _>(environment)
            .get_result::<LaunchRuntimeSettingsRow>(conn)
            .optional()?;
        row.map(|row| {
            Ok(LaunchRuntimeSettings {
                app_id: row.app_id,
                entry_path: row.entry_path,
                allowed_domains: serde_json::from_value(row.allowed_domains)?,
            })
        })
        .transpose()
    })?;
    tracing::debug!(
        found = settings.is_some(),
        has_entry = settings
            .as_ref()
            .is_some_and(|data| data.entry_path.is_some()),
        "launch runtime settings read"
    );
    Ok(settings)
}

const LAUNCH_SETTINGS_QUERY: &str = r#"
SELECT app.app_id,
       COALESCE(NULLIF(artifact.app_config #>> '{app,entryPagePath}', ''), artifact.pages[1]) AS entry_path,
       COALESCE(client.allowed_domains, '{}'::jsonb) AS allowed_domains
FROM mp_miniapp.miniapp AS app
LEFT JOIN mp_release.release AS release
  ON release.tenant_id = app.tenant_id AND release.miniapp_id = app.id
 AND release.version_code = $3
LEFT JOIN mp_miniapp.miniapp_version AS version
  ON version.tenant_id = app.tenant_id AND version.miniapp_id = app.id
 AND version.id = release.version_id
LEFT JOIN mp_miniapp.package_artifact AS artifact
  ON artifact.tenant_id = app.tenant_id AND artifact.miniapp_id = app.id
 AND artifact.id = version.package_id
LEFT JOIN mp_auth.oauth_client AS client
  ON client.tenant_id = app.tenant_id AND client.miniapp_id = app.id
 AND client.environment = $4::mp_platform.environment
WHERE app.tenant_id = $1 AND app.id = $2
"#;

#[derive(QueryableByName)]
struct SnapshotRow {
    #[diesel(sql_type = diesel::sql_types::Jsonb)]
    snapshot: serde_json::Value,
}

#[derive(QueryableByName)]
struct MiniappId {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    id: Uuid,
}

/// Resolve a public ID or alias in the active tenant, preferring an exact public ID.
pub fn resolve_manifest_app(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: &str,
) -> Result<Option<Uuid>, RepositoryError> {
    TenantTx::run(conn, tenant_id, |conn| {
        let row = diesel::sql_query(
            "SELECT id FROM mp_miniapp.miniapp
             WHERE tenant_id = $1 AND (app_id = $2 OR app_alias = $2)
             ORDER BY (app_id = $2) DESC LIMIT 1",
        )
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .bind::<diesel::sql_types::Text, _>(app_id)
        .get_result::<MiniappId>(conn)
        .optional()?;
        Ok(row.map(|row| row.id))
    })
}

/// Read the miniapp and its dependent data in one statement under the tenant's RLS scope.
pub fn load_release_snapshot(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    miniapp_id: Uuid,
) -> Result<Option<ReleaseSnapshot>, RepositoryError> {
    let snapshot = TenantTx::run(conn, tenant_id, |conn| {
        let row = diesel::sql_query(SNAPSHOT_QUERY)
            .bind::<diesel::sql_types::Uuid, _>(tenant_id)
            .bind::<diesel::sql_types::Uuid, _>(miniapp_id)
            .get_result::<SnapshotRow>(conn)
            .optional()?;
        row.map(|row| serde_json::from_value(row.snapshot))
            .transpose()
            .map_err(RepositoryError::from)
    })?;
    tracing::debug!(%tenant_id, %miniapp_id, found = snapshot.is_some(), "release snapshot read");
    Ok(snapshot)
}

const SNAPSHOT_QUERY: &str = r#"
SELECT jsonb_build_object(
    'tenant_id', app.tenant_id,
    'miniapp_id', app.id,
    'state', app.state,
    'listing', app.listing,
    'tenant_state', tenant.state,
    'default_locale', tenant.default_locale,
    'default_name', app.name,
    'capabilities', app.capabilities,
    'approved_scopes', app.approved_scopes,
    'stable', releases.slots -> 'stable',
    'candidate', releases.slots -> 'candidate',
    'i18n_names', COALESCE((
        SELECT jsonb_object_agg(i18n.locale, i18n.name)
        FROM mp_miniapp.miniapp_i18n AS i18n
        WHERE i18n.miniapp_id = app.id
    ), '{}'::jsonb),
    'host_ids', ARRAY(
        SELECT binding.host_app_id
        FROM mp_release.miniapp_host_binding AS binding
        JOIN mp_identity.host_app AS host
          ON host.id = binding.host_app_id AND host.tenant_id = app.tenant_id
        WHERE binding.miniapp_id = app.id AND binding.tenant_id = app.tenant_id
          AND binding.state = 'approved'
    )
) AS snapshot
FROM mp_miniapp.miniapp AS app
JOIN public.tenants AS tenant ON tenant.id = app.tenant_id
LEFT JOIN LATERAL (
    SELECT jsonb_object_agg(release.slot, jsonb_build_object(
        'version_code', release.version_code,
        'version_name', version.version_name,
        'storage_key', artifact.storage_key,
        'sha256', encode(artifact.sha256, 'hex'),
        'size', artifact.size_bytes,
        'ratio', release.ratio,
        'min_dimina', artifact.app_config #> '{app,ext,minDiminaVersion}'
    )) AS slots
    FROM mp_release.release AS release
    JOIN mp_miniapp.miniapp_version AS version
      ON version.id = release.version_id AND version.miniapp_id = app.id
     AND version.tenant_id = app.tenant_id
    JOIN mp_miniapp.package_artifact AS artifact
      ON artifact.id = version.package_id AND artifact.miniapp_id = app.id
     AND artifact.tenant_id = app.tenant_id
    WHERE release.miniapp_id = app.id AND release.tenant_id = app.tenant_id
      AND release.state = 'active'
) AS releases ON true
WHERE app.tenant_id = $1 AND app.id = $2
"#;
