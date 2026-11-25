//! PostgreSQL contracts for durable device certificate key rotation.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection, sql_types::Bool, Connection, PgConnection, QueryableByName,
    RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::{
    device_certificate::{
        DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
    },
    ids::PublicIdKind,
};
use mp_server::repository::{
    diesel_impl::device_certificate_keys::DeviceCertificateKeyRepository as Keys, RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Keeps the old signing key usable after committed rotation and across a new database connection.
#[test]
fn should_keep_the_retired_certificate_key_for_a_full_day() {
    let url = pg_test_db::fresh_database_url("device_cert_keys");
    let mut owner = PgConnection::establish(&url).unwrap();
    let role = format!("certificate_registry_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {role};
         INSERT INTO mp_auth.signing_key(kid,alg,public_jwk,kms_ref,state)
         VALUES ('oauth-legacy','RS256','{{}}','fixture:other-purpose','current');"
        ))
        .unwrap();
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(None).unwrap();
    let connection = || PgConnection::establish(restricted.as_str()).unwrap();
    let mut conn = connection();
    let first = SigningKey::from_bytes(&[0x41; 32]);
    let second = SigningKey::from_bytes(&[0x44; 32]);
    let now = Utc.timestamp_opt(Utc::now().timestamp(), 0).unwrap();
    let kid = Keys::activate(
        &mut conn,
        "fixture:first-cert-key",
        first.verifying_key().as_bytes(),
        now,
    )
    .unwrap();
    assert_eq!(kid, "TKJNFNKKTJKAFXR6");
    let claims = DeviceCertificateClaims {
        version: DEVICE_CERTIFICATE_VERSION,
        serial: [0x55; 16],
        tenant_ref: PublicIdKind::Tenant.encode(1),
        host_ref: PublicIdKind::Host.encode(2),
        device_key_ref: PublicIdKind::DeviceKey.encode(3),
        user_ref: PublicIdKind::EndUser.encode(4),
        public_key: [0x33; 32],
        not_before: now.timestamp(),
        not_after: (now + Duration::hours(24)).timestamp(),
        kid: kid.clone(),
    };
    let payload = DeviceCertificatePayload::from_claims(claims.clone()).unwrap();
    let signature = first.sign(&payload.signing_input()).to_bytes();
    let certificate = SignedDeviceCertificate { payload, signature };
    let rotation = now + Duration::hours(1);
    let abort = conn.transaction::<(), RepositoryError, _>(|conn| {
        Keys::activate(
            conn,
            "fixture:second-cert-key",
            second.verifying_key().as_bytes(),
            rotation,
        )?;
        Err(RepositoryError::Internal("fixture rollback".into()))
    });
    assert!(
        matches!(abort, Err(RepositoryError::Internal(message)) if message == "fixture rollback")
    );
    let before_rotation = Keys::verification_keys(&mut connection(), rotation).unwrap();
    assert_eq!(before_rotation.len(), 1);
    assert_eq!(before_rotation[0].kid, kid);
    let next_kid = Keys::activate(
        &mut conn,
        "fixture:second-cert-key",
        second.verifying_key().as_bytes(),
        rotation,
    )
    .unwrap();
    assert_ne!(next_kid, kid);
    assert_eq!(
        Keys::activate(
            &mut conn,
            "fixture:second-cert-key",
            second.verifying_key().as_bytes(),
            rotation + Duration::minutes(1)
        )
        .unwrap(),
        next_kid
    );
    let state = diesel::sql_query(format!(
        "SELECT (SELECT state='current' AND activated_at='{rotation}'::timestamptz
                   FROM mp_auth.signing_key WHERE kid='{next_kid}')
            AND (SELECT state='retired' AND retired_at='{rotation}'::timestamptz
                   FROM mp_auth.signing_key WHERE kid='{kid}')
            AND (SELECT state='current' FROM mp_auth.signing_key WHERE kid='oauth-legacy') AS ok",
    ))
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(state.ok);
    drop(conn);

    let keys = Keys::verification_keys(&mut connection(), rotation + Duration::hours(12)).unwrap();
    assert_eq!(keys.len(), 2);
    let old = keys.iter().find(|key| key.kid == kid).unwrap();
    assert!(certificate
        .verify(
            &old.public_key,
            &claims.tenant_ref,
            &claims.host_ref,
            (rotation + Duration::hours(12)).timestamp()
        )
        .is_ok());
    let public = old.public_jwk();
    assert_eq!(public["kid"], kid);
    assert_eq!(public["kty"], "OKP");
    assert_eq!(public["crv"], "Ed25519");
    assert_eq!(public["alg"], "Ed25519");
    assert!(public.get("d").is_none());
    assert!(public.get("kms_ref").is_none());
    assert!(!public.to_string().contains("fixture:"));
    let boundary = rotation + Duration::hours(24);
    assert_eq!(
        Keys::verification_keys(&mut connection(), boundary)
            .unwrap()
            .len(),
        2
    );
    let expired =
        Keys::verification_keys(&mut connection(), boundary + Duration::seconds(1)).unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].kid, next_kid);
}
