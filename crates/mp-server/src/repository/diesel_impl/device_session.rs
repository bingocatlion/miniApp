//! Issuance and authority checks for platform device sessions.

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use uuid::Uuid;

use super::{
    device_key::DeviceScope,
    host_app::RedactedBind,
    revocation::{RevocationCause, RevocationChain},
    TenantTx,
};
use crate::repository::RepositoryError;

/// Device and public key observed by the verified proof of possession.
pub struct DeviceSessionProof<'a> {
    pub device_key_id: Uuid,
    pub public_key: &'a [u8; 32],
    pub host_session_id: Option<Uuid>,
}

/// New device session sent to an authenticated device after commit.
#[derive(Debug)]
pub struct IssuedDeviceSession {
    pub token: OpaqueToken,
    pub expires_at: DateTime<Utc>,
    pub user_id: Option<Uuid>,
}

/// Authenticated session context read from authoritative state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, QueryableByName)]
pub struct DeviceSessionBinding {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub user_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub host_session_id: Option<Uuid>,
    #[diesel(sql_type = Timestamptz)]
    pub created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// Minimal certificate eligibility data derived in a single database snapshot.
#[derive(QueryableByName)]
pub(crate) struct DeviceCertificateAuthority {
    #[diesel(embed)]
    pub binding: DeviceSessionBinding,
    #[diesel(sql_type = Binary)]
    pub public_key: Vec<u8>,
    #[diesel(sql_type = Bool)]
    pub p2p_disabled: bool,
}

/// The IM identity reserved in the same transaction as the authoritative device-session check.
#[cfg(feature = "im")]
#[derive(QueryableByName)]
pub(crate) struct PreparedImDeviceCredentials {
    #[diesel(sql_type = Nullable<Text>)]
    pub denial: Option<String>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub auth_session_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<diesel::sql_types::BigInt>)]
    pub im_app_id: Option<i64>,
    #[diesel(sql_type = Nullable<diesel::sql_types::BigInt>)]
    pub im_user_id: Option<i64>,
    #[diesel(sql_type = Nullable<diesel::sql_types::BigInt>)]
    pub im_device_id: Option<i64>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    pub expires_at: Option<DateTime<Utc>>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub device_auth_session_id: Option<Uuid>,
}

/// Live platform authority that matches the gateway's exact IM scope.
#[cfg(feature = "im")]
#[derive(QueryableByName)]
pub(crate) struct PlatformWire2DeviceAuthority {
    #[diesel(sql_type = SqlUuid)]
    pub host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    pub device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    pub expires_at: DateTime<Utc>,
}

/// Current device proof key and the tenant's authority for a requested issuer hostname.
#[derive(QueryableByName)]
pub struct DeviceProofAuthority {
    #[diesel(sql_type = Binary)]
    pub public_key: Vec<u8>,
    #[diesel(sql_type = Nullable<Text>)]
    pub tenant_ref: Option<String>,
    #[diesel(sql_type = Bool)]
    pub has_custom_domain: bool,
    #[diesel(sql_type = Bool)]
    pub custom_match: bool,
}

/// PostgreSQL repository for partitioned device sessions.
pub struct DeviceSessionRepository;

/// Authorization result for a logout by the currently bound native device.
pub(crate) enum DeviceLogout {
    Revoked,
    Inactive,
    NotNative,
}

/// One online authorization scope to check within its tenant transaction.
#[cfg(feature = "im")]
#[derive(serde::Serialize)]
pub(crate) struct PlatformWire2SessionProbe {
    pub slot: i32,
    pub session_id: Uuid,
    pub device_session_id: Option<Uuid>,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

#[derive(QueryableByName)]
struct IssuedBinding {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    user_id: Option<Uuid>,
}

impl DeviceSessionRepository {
    /// Returns only inactive probes, using the same restricted functions as the Noise handshake.
    #[cfg(feature = "im")]
    pub(crate) fn read_inactive_platform_wire2_sessions(
        conn: &mut PgConnection,
        tenant_id: Uuid,
        probes: &[PlatformWire2SessionProbe],
        now: DateTime<Utc>,
    ) -> Result<Vec<i32>, RepositoryError> {
        use diesel::sql_types::{Integer, Jsonb};

        #[derive(QueryableByName)]
        struct InactiveProbe {
            #[diesel(sql_type = Integer)]
            slot: i32,
        }

        let probes = serde_json::to_value(probes)
            .map_err(|_| RepositoryError::Internal("invalid online IM probe batch".into()))?;
        TenantTx::run(conn, tenant_id, |conn| {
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
    #[cfg(feature = "im")]
    pub(crate) fn read_platform_wire2_authority(
        conn: &mut PgConnection,
        scope: &crate::repository::AuthSessionScope,
        device_auth_session_id: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<Option<PlatformWire2DeviceAuthority>, RepositoryError> {
        use diesel::sql_types::BigInt;

        TenantTx::run(conn, scope.tenant_id, |conn| {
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
    #[cfg(feature = "im")]
    pub(crate) fn has_active_platform_push_owner(
        conn: &mut PgConnection,
        scope: &crate::repository::DevicePushTokenScope,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        use diesel::sql_types::BigInt;

        #[derive(QueryableByName)]
        struct OwnerActivity {
            #[diesel(sql_type = Bool)]
            active: bool,
        }

        TenantTx::run(conn, scope.tenant_id, |conn| {
            let status: OwnerActivity = diesel::sql_query(
                "SELECT mp_im.has_active_platform_push_owner($1, $2, $3, $4, $5) AS active",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<BigInt, _>(scope.app_id)
            .bind::<BigInt, _>(scope.user_id)
            .bind::<BigInt, _>(scope.device_id)
            .bind::<Timestamptz, _>(now)
            .get_result(conn)?;
            tracing::debug!(
                app_id = scope.app_id,
                active = status.active,
                "checked platform push owner activity"
            );
            Ok(status.active)
        })
    }

    /// Confirms two live access/session pairs belong to the same SDK OAuth client and device.
    #[cfg(feature = "im")]
    pub(crate) fn can_rotate_wire2_user_session(
        conn: &mut PgConnection,
        next: &crate::repository::AuthSessionScope,
        old_access: Uuid,
        old_device: Uuid,
        next_device: Uuid,
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        use diesel::sql_types::BigInt;

        #[derive(QueryableByName)]
        struct Rotation {
            #[diesel(sql_type = Bool)]
            allowed: bool,
        }
        TenantTx::run(conn, next.tenant_id, |conn| {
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
            .map_err(RepositoryError::from)
        })
    }

    /// Reads the proof key and active issuer domains inside the authenticated tenant and host.
    pub fn proof_authority(
        conn: &mut PgConnection,
        scope: DeviceScope,
        device_id: Uuid,
        request_host: &str,
    ) -> Result<Option<DeviceProofAuthority>, RepositoryError> {
        TenantTx::run(conn, scope.tenant_id, |conn| {
            Ok(diesel::sql_query(
                "WITH custom AS MATERIALIZED (
                    SELECT domain FROM mp_saas.tenant_domain
                    WHERE tenant_id = $1 AND kind = 'auth_issuer' AND state = 'active'
                 )
                 SELECT d.public_key, t.tenant_ref,
                    EXISTS (SELECT 1 FROM custom) AS has_custom_domain,
                    EXISTS (SELECT 1 FROM custom WHERE lower(domain) = $4) AS custom_match
                 FROM mp_auth.device_key d
                 JOIN public.tenants t ON t.id = d.tenant_id AND t.state = 'active'
                 WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3 AND d.state = 'active'",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(device_id)
            .bind::<Text, _>(request_host)
            .get_result::<DeviceProofAuthority>(conn)
            .optional()?)
        })
    }

    /// Issues a 24-hour session for a device whose proof is still current.
    /// An enclosing transaction must commit before the caller exposes the credential.
    pub fn issue(
        conn: &mut PgConnection,
        scope: DeviceScope,
        proof: DeviceSessionProof<'_>,
        now: DateTime<Utc>,
    ) -> Result<IssuedDeviceSession, RepositoryError> {
        let expires_at = now
            .checked_add_signed(Duration::hours(24))
            .ok_or_else(|| RepositoryError::Validation("device session expiry overflow".into()))?;
        let token = OpaqueToken::generate(TokenPrefix::DeviceSession)
            .map_err(|error| RepositoryError::Internal(error.to_string()))?;
        let digest = token.hash();
        let inserted = TenantTx::run(conn, scope.tenant_id, |conn| {
            let inserted = diesel::sql_query(
                "WITH eligible AS (
                    SELECT d.id, d.user_id
                    FROM mp_auth.device_key d
                    JOIN mp_identity.host_app h ON h.id = d.host_app_id AND h.tenant_id = d.tenant_id
                    JOIN public.tenants t ON t.id = d.tenant_id
                    LEFT JOIN mp_auth.mp_user u ON u.id = d.user_id AND u.tenant_id = d.tenant_id
                    WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3 AND d.public_key = $4
                      AND d.state = 'active' AND h.state = 'active' AND t.state = 'active'
                      AND (d.user_id IS NULL OR (u.state = 'active' AND (u.source = 'native' OR u.host_app_id = h.id)))
                      AND (u.source IS DISTINCT FROM 'host' OR $5::uuid IS NOT NULL)
                      AND ($5::uuid IS NULL OR (u.source = 'host' AND EXISTS (
                           SELECT 1 FROM mp_dist.host_session hs
                           WHERE hs.id = $5 AND hs.tenant_id = d.tenant_id AND hs.host_app_id = h.id
                             AND hs.user_id = d.user_id AND hs.expires_at > $7)))
                    FOR SHARE OF d
                 ) INSERT INTO mp_auth.device_session
                     (token_hash, tenant_id, device_key_id, user_id, host_session_id, expires_at, created_at)
                 SELECT $6, $1, id, user_id, $5, $8, $7 FROM eligible
                 RETURNING user_id",
            )
            .bind::<SqlUuid, _>(scope.tenant_id)
            .bind::<SqlUuid, _>(scope.host_app_id)
            .bind::<SqlUuid, _>(proof.device_key_id)
            .bind::<Binary, _>(proof.public_key.as_slice())
            .bind::<Nullable<SqlUuid>, _>(proof.host_session_id)
            .bind::<Binary, _>(digest.as_slice())
            .bind::<Timestamptz, _>(now)
            .bind::<Timestamptz, _>(expires_at)
            .get_result::<IssuedBinding>(conn)
            .optional()?;
            Ok(inserted)
        })?;
        tracing::debug!(tenant_id = %scope.tenant_id, host_app_id = %scope.host_app_id,
            inserted = inserted.is_some(), "platform device session issuance resolved");
        let Some(binding) = inserted else {
            return Err(RepositoryError::NotFound(
                "eligible device session binding".into(),
            ));
        };
        Ok(IssuedDeviceSession {
            token,
            expires_at,
            user_id: binding.user_id,
        })
    }

    /// Looks up a presented credential before tenant scope is known.
    pub fn lookup(
        conn: &mut PgConnection,
        presented: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceSessionBinding>, RepositoryError> {
        let Some(digest) = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, presented)
        else {
            return Ok(None);
        };
        Self::lookup_digest(conn, &digest, now)
    }

    /// Resolves a prevalidated bearer digest against current session authority.
    pub fn lookup_digest(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceSessionBinding>, RepositoryError> {
        let rows = diesel::sql_query("SELECT * FROM mp_auth.resolve_device_session($1, $2)")
            .bind::<Binary, _>(RedactedBind(digest.as_slice()))
            .bind::<Timestamptz, _>(now)
            .load::<DeviceSessionBinding>(conn)?;
        let active = match rows.as_slice() {
            [binding] => Some(*binding),
            _ => None,
        };
        tracing::debug!(
            active = active.is_some(),
            "platform device session lookup resolved"
        );
        Ok(active)
    }

    /// Unbinds the current native user and retires that device's credentials atomically.
    pub(crate) fn logout_native(
        conn: &mut PgConnection,
        binding: DeviceSessionBinding,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<DeviceLogout, RepositoryError> {
        let Some(user_id) = binding
            .user_id
            .filter(|_| binding.host_session_id.is_none())
        else {
            return Ok(DeviceLogout::NotNative);
        };
        TenantTx::run(conn, binding.tenant_id, |conn| {
            let device = diesel::sql_query(
                "SELECT d.user_id FROM mp_auth.device_key d
                 JOIN mp_identity.host_app h ON h.tenant_id = d.tenant_id AND h.id = d.host_app_id
                 JOIN mp_auth.mp_user u ON u.tenant_id = d.tenant_id AND u.id = d.user_id
                 WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3 AND d.user_id = $4
                   AND d.state = 'active' AND d.bound_host_session_id IS NULL
                   AND h.user_source = 'native' AND u.source = 'native'
                 FOR NO KEY UPDATE OF d",
            )
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<SqlUuid, _>(binding.host_app_id)
            .bind::<SqlUuid, _>(binding.device_key_id)
            .bind::<SqlUuid, _>(user_id)
            .get_result::<IssuedBinding>(conn)
            .optional()?;
            if Self::lookup_digest(conn, digest, now)? != Some(binding) {
                return Ok(DeviceLogout::Inactive);
            }
            if device.is_none() {
                return Ok(DeviceLogout::NotNative);
            }
            diesel::sql_query(
                "UPDATE mp_auth.device_key SET user_id = NULL, bound_host_session_id = NULL
                 WHERE tenant_id = $1 AND host_app_id = $2 AND id = $3 AND user_id = $4",
            )
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<SqlUuid, _>(binding.host_app_id)
            .bind::<SqlUuid, _>(binding.device_key_id)
            .bind::<SqlUuid, _>(user_id)
            .execute(conn)?;
            RevocationChain::execute(
                conn,
                binding.tenant_id,
                RevocationCause::DeviceLoggedOut {
                    device_key_id: binding.device_key_id,
                },
                now,
            )?;
            Ok(DeviceLogout::Revoked)
        })
    }

    /// Rechecks the device session and reserves the credentials inside the caller's transaction.
    #[cfg(feature = "im")]
    pub(crate) fn prepare_im_credentials(
        conn: &mut PgConnection,
        binding: &DeviceSessionBinding,
        digest: &[u8; 32],
        access_digest: Option<[u8; 32]>,
        environment: &str,
        candidate: i64,
        now: DateTime<Utc>,
    ) -> Result<PreparedImDeviceCredentials, RepositoryError> {
        use diesel::sql_types::BigInt;
        let query = if access_digest.is_some() {
            "SELECT * FROM mp_im.prepare_user_credentials($1, $7, $2, $3, $4::mp_platform.environment, $5, $6)"
        } else {
            "SELECT prepared.*, NULL::uuid AS device_auth_session_id
             FROM mp_im.prepare_device_credentials($1, $2, $3, $4::mp_platform.environment, $5, $6) prepared"
        };
        let mut statement = diesel::sql_query(query)
            .into_boxed()
            .bind::<SqlUuid, _>(binding.tenant_id)
            .bind::<Binary, _>(RedactedBind(digest.as_slice()))
            .bind::<SqlUuid, _>(binding.device_key_id)
            .bind::<Text, _>(environment)
            .bind::<BigInt, _>(candidate)
            .bind::<Timestamptz, _>(now);
        if let Some(access_digest) = access_digest.as_ref() {
            statement = statement.bind::<Binary, _>(RedactedBind(access_digest.as_slice()));
        }
        Ok(statement.get_result(conn)?)
    }

    /// Distinguishes tenant suspension for a known bearer denied by IM credential issuance.
    #[cfg(feature = "im")]
    pub(crate) fn im_tenant_suspended(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<bool, RepositoryError> {
        #[derive(QueryableByName)]
        struct Status {
            #[diesel(sql_type = Bool)]
            suspended: bool,
        }

        let status: Status = diesel::sql_query(
            "SELECT mp_im.is_device_credential_tenant_suspended($1, $2) AS suspended",
        )
        .bind::<Binary, _>(RedactedBind(digest.as_slice()))
        .bind::<Timestamptz, _>(now)
        .get_result(conn)?;
        tracing::debug!(
            suspended = status.suspended,
            "checked IM credential tenant suspension"
        );
        Ok(status.suspended)
    }

    /// Reuses live device authority and loads the public key and current P2P policy.
    pub(crate) fn certificate_authority(
        conn: &mut PgConnection,
        digest: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceCertificateAuthority>, RepositoryError> {
        let mut rows =
            diesel::sql_query("SELECT * FROM mp_auth.read_device_certificate_authority($1, $2)")
                .bind::<Binary, _>(RedactedBind(digest.as_slice()))
                .bind::<Timestamptz, _>(now)
                .load(conn)?;
        let active = rows.len() == 1;
        tracing::debug!(active, "device certificate authority resolved");
        Ok(if active { rows.pop() } else { None })
    }
}
