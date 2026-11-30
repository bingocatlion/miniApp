//! Compatibility entry points and platform IM device identity.

#[cfg(all(feature = "protocol-storage-postgres", feature = "diesel-backend"))]
use diesel::{pg::PgConnection, prelude::*, QueryableByName};

pub use mp_im::protocol::storage::{
    build_protocol_storage, ProtocolStorageBackend, ProtocolStorageConfig, SharedServerStorage,
};

/// Reserves the protocol ID using the verified device's tenant key, preserving prior bindings.
#[cfg(all(feature = "protocol-storage-postgres", feature = "diesel-backend"))]
pub fn register_platform_device_id(
    conn: &mut PgConnection,
    device_key_id: uuid::Uuid,
    tenant_key: &[u8; 32],
) -> Result<i64, crate::repository::RepositoryError> {
    use crate::repository::RepositoryError;
    use diesel::sql_types::{BigInt, Uuid as SqlUuid};

    #[derive(QueryableByName)]
    struct ReservedDeviceId {
        #[diesel(sql_type = BigInt)]
        device_id: i64,
    }

    let device_id = derive_platform_device_id(device_key_id, tenant_key)?;
    tracing::debug!(device_id, "reserving platform IM device ID");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let reserved = diesel::sql_query(
        "INSERT INTO ab_im.device_ids (device_id, created_at, updated_at, device_key_id)
         SELECT $1, $2, $2, $3
         WHERE NOT EXISTS (SELECT 1 FROM ab_im.device_ids WHERE device_key_id = $3)
         ON CONFLICT DO NOTHING
         RETURNING device_id",
    )
    .bind::<BigInt, _>(device_id)
    .bind::<BigInt, _>(now)
    .bind::<SqlUuid, _>(device_key_id)
    .get_result::<ReservedDeviceId>(conn)
    .optional()?;
    let reserved = match reserved {
        Some(reserved) => Some(reserved),
        // A new statement can also see the binding won by a concurrent insert.
        None => diesel::sql_query(
            "UPDATE ab_im.device_ids SET updated_at = greatest(updated_at, $2)
             WHERE device_key_id = $1 RETURNING device_id",
        )
        .bind::<SqlUuid, _>(device_key_id)
        .bind::<BigInt, _>(now)
        .get_result::<ReservedDeviceId>(conn)
        .optional()?,
    };
    if let Some(reserved) = reserved {
        tracing::debug!(
            device_id = reserved.device_id,
            "reserved platform IM device ID"
        );
        Ok(reserved.device_id)
    } else {
        tracing::warn!(device_id, "platform IM device ID collision");
        Err(RepositoryError::AlreadyExists(
            "IM device ID is already reserved".into(),
        ))
    }
}

/// Derives the ADR-0001 candidate, leaving collision and legacy binding handling to the database.
#[cfg(feature = "diesel-backend")]
pub(crate) fn derive_platform_device_id(
    device_key_id: uuid::Uuid,
    tenant_key: &[u8; 32],
) -> Result<i64, crate::repository::RepositoryError> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    if device_key_id.is_nil() {
        return Err(crate::repository::RepositoryError::Validation(
            "invalid platform device key".into(),
        ));
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(tenant_key).expect("HMAC accepts a 32-byte key");
    mac.update(b"imdev\0");
    mac.update(device_key_id.as_bytes());
    let mut prefix = [0_u8; 8];
    prefix.copy_from_slice(&mac.finalize().into_bytes()[..8]);
    Ok((i64::from_be_bytes(prefix) & i64::MAX).max(1))
}
