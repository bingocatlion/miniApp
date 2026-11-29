//! Scoped PostgreSQL reads for live platform credentials.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Bool, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

/// Live platform authority that matches the gateway's exact IM scope.
#[derive(QueryableByName)]
pub(super) struct PlatformWire2DeviceAuthority {
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// One online authorization scope to check within its tenant transaction.
#[derive(serde::Serialize)]
pub(super) struct PlatformWire2SessionProbe {
    pub slot: i32,
    pub session_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

/// Returns only inactive probes, using the same restricted functions as the Noise handshake.
pub(super) fn read_inactive_platform_wire2_sessions(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    probes: &[PlatformWire2SessionProbe],
    now: DateTime<Utc>,
) -> Result<Vec<i32>, diesel::result::Error> {
    use diesel::sql_types::{Integer, Jsonb};

    #[derive(QueryableByName)]
    struct InactiveProbe {
        #[diesel(sql_type = Integer)]
        slot: i32,
    }

    let probes = serde_json::to_value(probes).map_err(|_| {
        diesel::result::Error::SerializationError("invalid online IM probe batch".into())
    })?;
    crate::tenancy::run_for_tenant(conn, tenant_id, |conn| {
        let rows = diesel::sql_query(
            "SELECT probe.slot
               FROM jsonb_to_recordset($1) AS probe(slot integer, session_id uuid,
                   device_session_id uuid, app_id bigint, user_id bigint, device_id bigint)
              WHERE CASE WHEN probe.device_session_id IS NULL THEN
                  (SELECT count(*) FROM mp_im.read_platform_wire2_device_session(
                     $2, probe.session_id, probe.app_id, probe.user_id, probe.device_id, $3)) <> 1
              ELSE
                  (SELECT count(*) FROM mp_im.read_platform_wire2_user_session(
                     $2, probe.session_id, probe.device_session_id, probe.app_id,
                     probe.user_id, probe.device_id, $3)) <> 1
              END /* tenant_scope_via_authority */",
        )
        .bind::<Jsonb, _>(probes)
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<Timestamptz, _>(now)
        .load::<InactiveProbe>(conn)?;
        Ok(rows.into_iter().map(|row| row.slot).collect())
    })
}

/// Resolves only the live device session bound to this tenant, host application and IM identity.
pub(super) fn read_platform_wire2_authority(
    conn: &mut PgConnection,
    scope: &super::PlatformSessionScope,
    device_auth_session_id: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<Option<PlatformWire2DeviceAuthority>, diesel::result::Error> {
    use diesel::sql_types::BigInt;

    crate::tenancy::run_for_tenant(conn, scope.tenant_id, |conn| {
        let query = if device_auth_session_id.is_some() {
            "SELECT * FROM mp_im.read_platform_wire2_user_session($1, $2, $7, $3, $4, $5, $6)"
        } else {
            "SELECT * FROM mp_im.read_platform_wire2_device_session($1, $2, $3, $4, $5, $6)"
        };
        let mut statement = diesel::sql_query(query)
            .into_boxed()
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.auth_session_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<BigInt, _>(scope.device_id)
            .bind::<Timestamptz, _>(now);
        if let Some(device_auth_session_id) = device_auth_session_id {
            statement = statement.bind::<SqlUuid, _>(device_auth_session_id);
        }
        let mut rows = statement.load(conn)?;
        let active = rows.len() == 1;
        tracing::debug!(tenant_id = %scope.tenant_id, app_id = scope.app_id, active, "resolved platform Wire2 device authority");
        Ok(if active { rows.pop() } else { None })
    })
}

/// Checks the current bound device without requiring a live app access token.
pub(super) fn has_active_platform_push_owner(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    now: DateTime<Utc>,
) -> Result<bool, diesel::result::Error> {
    use diesel::sql_types::BigInt;

    #[derive(QueryableByName)]
    struct OwnerActivity {
        #[diesel(sql_type = Bool)]
        active: bool,
    }

    crate::tenancy::run_for_tenant(conn, tenant_id, |conn| {
        let status: OwnerActivity = diesel::sql_query(
            "SELECT mp_im.has_active_platform_push_owner($1, $2, $3, $4, $5) AS active",
        )
        .bind::<SqlUuid, _>(tenant_id)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<BigInt, _>(device_id)
        .bind::<Timestamptz, _>(now)
        .get_result(conn)?;
        tracing::debug!(
            app_id,
            active = status.active,
            "checked platform push owner activity"
        );
        Ok(status.active)
    })
}

/// Confirms two live access/session pairs belong to the same SDK OAuth client and device.
pub(super) fn can_rotate_wire2_user_session(
    conn: &mut PgConnection,
    next: &super::PlatformSessionScope,
    old_access: Uuid,
    old_device: Uuid,
    next_device: Uuid,
    now: DateTime<Utc>,
) -> Result<bool, diesel::result::Error> {
    use diesel::sql_types::BigInt;

    #[derive(QueryableByName)]
    struct Rotation {
        #[diesel(sql_type = Bool)]
        allowed: bool,
    }
    crate::tenancy::run_for_tenant(conn, next.tenant_id, |conn| {
        diesel::sql_query(
            "SELECT mp_im.can_rotate_wire2_user_session($1,$2,$3,$4,$5,$6,$7,$8,$9) AS allowed",
        )
        .bind::<SqlUuid, _>(next.tenant_id)
        .bind::<BigInt, _>(next.app_id)
        .bind::<BigInt, _>(next.user_id)
        .bind::<BigInt, _>(next.device_id)
        .bind::<SqlUuid, _>(old_access)
        .bind::<SqlUuid, _>(old_device)
        .bind::<SqlUuid, _>(next.auth_session_id)
        .bind::<SqlUuid, _>(next_device)
        .bind::<Timestamptz, _>(now)
        .get_result::<Rotation>(conn)
        .map(|row| row.allowed)
    })
}
