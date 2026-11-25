//! Tenant-scoped PostgreSQL read model for distribution.

use std::collections::{HashMap, HashSet};

use diesel::{OptionalExtension, PgConnection, QueryableByName, RunQueryDsl};
use semver::Version;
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

/// Distribution metadata for one active release slot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReleaseSlot {
    pub version_code: i64,
    pub version_name: String,
    pub storage_key: String,
    pub sha256: String,
    pub size: i64,
    pub ratio: i32,
    pub min_dimina: Option<Version>,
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

#[derive(QueryableByName)]
struct SnapshotRow {
    #[diesel(sql_type = diesel::sql_types::Jsonb)]
    snapshot: serde_json::Value,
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
