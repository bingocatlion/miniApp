//! Platform device certificate verification keys in the auth key registry.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Jsonb, Nullable, Text, Timestamptz},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::VerifyingKey;
use mp_kernel::device_certificate::signing_key_id;
use serde_json::{json, Value};

use super::host_app::RedactedBind;
use crate::repository::RepositoryError;

/// One public key used to validate a platform device certificate.
pub struct DeviceCertificateKey {
    pub kid: String,
    pub public_key: [u8; 32],
}

impl DeviceCertificateKey {
    /// Renders this verification key in public JWK form.
    pub fn public_jwk(&self) -> Value {
        json!({
            "kid": self.kid,
            "kty": "OKP",
            "crv": "Ed25519",
            "alg": "Ed25519",
            "use": "sig",
            "x": URL_SAFE_NO_PAD.encode(self.public_key),
        })
    }
}

/// Persists the platform-wide Ed25519 verification key history.
pub struct DeviceCertificateKeyRepository;

#[derive(QueryableByName)]
struct VerificationKeyRow {
    #[diesel(sql_type = Text)]
    kid: String,
    #[diesel(sql_type = Text)]
    x: String,
}

impl TryFrom<VerificationKeyRow> for DeviceCertificateKey {
    type Error = RepositoryError;

    /// Checks the stored public coordinate and derives its expected key ID.
    fn try_from(row: VerificationKeyRow) -> Result<Self, Self::Error> {
        let bytes = URL_SAFE_NO_PAD.decode(row.x).map_err(|_| invalid_key())?;
        let public_key = bytes.try_into().map_err(|_| invalid_key())?;
        if signing_key_id(&public_key) != row.kid {
            return Err(invalid_key());
        }
        Ok(Self {
            kid: row.kid,
            public_key,
        })
    }
}

impl DeviceCertificateKeyRepository {
    /// Activates a trusted key and retires the prior certificate key in the same transaction.
    pub fn activate(
        conn: &mut PgConnection,
        key_ref: &str,
        public_key: &[u8; 32],
        now: DateTime<Utc>,
    ) -> Result<String, RepositoryError> {
        VerifyingKey::from_bytes(public_key).map_err(|_| invalid_key())?;
        if key_ref.trim().is_empty() {
            return Err(RepositoryError::Validation(
                "certificate signing key reference".into(),
            ));
        }
        let key = DeviceCertificateKey {
            kid: signing_key_id(public_key),
            public_key: *public_key,
        };
        conn.transaction::<_, RepositoryError, _>(|conn| {
            diesel::sql_query(
                "SELECT pg_advisory_xact_lock(pg_catalog.hashtextextended(
                   'mp_auth.device_certificate_signing_key', 0)) /* system */",
            )
            .execute(conn)?;
            diesel::sql_query(
                "UPDATE mp_auth.signing_key SET state = 'retired', retired_at = $2
                 WHERE tenant_id IS NULL AND alg = 'Ed25519' AND state = 'current' AND kid <> $1 /* system */",
            )
            .bind::<Text, _>(&key.kid)
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
            let changed = diesel::sql_query(
                "INSERT INTO mp_auth.signing_key AS existing
                     (kid, alg, public_jwk, kms_ref, state, activated_at)
                 VALUES ($1, 'Ed25519', $2, $3, 'current', $4)
                 ON CONFLICT (kid) DO UPDATE SET state = 'current', kms_ref = EXCLUDED.kms_ref,
                    activated_at = CASE WHEN existing.state = 'current' THEN existing.activated_at ELSE $4 END,
                    retired_at = NULL
                 WHERE existing.tenant_id IS NULL AND existing.alg = 'Ed25519'
                    AND existing.public_jwk = EXCLUDED.public_jwk /* system */",
            )
            .bind::<Text, _>(&key.kid)
            .bind::<Jsonb, _>(key.public_jwk())
            .bind::<Text, _>(RedactedBind(key_ref))
            .bind::<Timestamptz, _>(now)
            .execute(conn)?;
            if changed != 1 {
                return Err(RepositoryError::AlreadyExists("signing key identifier".into()));
            }
            Ok(())
        })?;
        tracing::debug!(kid = %key.kid, "platform certificate signing key activated");
        Ok(key.kid)
    }

    /// Returns the platform certificate verification keys within their overlap period.
    pub fn verification_keys(
        conn: &mut PgConnection,
        now: DateTime<Utc>,
    ) -> Result<Vec<DeviceCertificateKey>, RepositoryError> {
        let rows = Self::eligible_keys(conn, now, None)?;
        tracing::debug!(
            keys = rows.len(),
            "platform certificate verification keys loaded"
        );
        rows.into_iter()
            .map(DeviceCertificateKey::try_from)
            .collect()
    }

    /// Loads one currently published platform verification key.
    #[cfg(feature = "im")]
    pub(crate) fn verification_key(
        conn: &mut PgConnection,
        now: DateTime<Utc>,
        kid: &str,
    ) -> Result<Option<DeviceCertificateKey>, RepositoryError> {
        Self::eligible_keys(conn, now, Some(kid))?
            .pop()
            .map(DeviceCertificateKey::try_from)
            .transpose()
    }

    /// Loads public coordinates through the same database capability for JWKS and IM.
    fn eligible_keys(
        conn: &mut PgConnection,
        now: DateTime<Utc>,
        kid: Option<&str>,
    ) -> Result<Vec<VerificationKeyRow>, RepositoryError> {
        Ok(diesel::sql_query(
            "SELECT kid, x FROM mp_auth.device_certificate_public_keys($1, $2) /* system */",
        )
        .bind::<Timestamptz, _>(now)
        .bind::<Nullable<Text>, _>(kid)
        .load(conn)?)
    }
}

/// Reports malformed verification data without echoing the record.
fn invalid_key() -> RepositoryError {
    RepositoryError::Validation("certificate signing public key".into())
}
