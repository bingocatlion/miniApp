//! CT-34 PostgreSQL contract for multipart upload session persistence.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[macro_use]
#[path = "support/tenant_rls_cases.rs"]
mod tenant_rls_cases;

use chrono::DateTime;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use mp_server::assert_tenant_predicate;
use mp_server::repository::diesel_impl::upload_session::{
    NewUploadSession, UploadPurpose, UploadSessionRepository, UploadSessionState,
};
use mp_server::repository::RepositoryError;
use serde_json::json;
use std::sync::Barrier;
use uuid::Uuid;

/// An initialized package upload with a checksum and enough bytes for three parts.
fn new_package_upload() -> NewUploadSession {
    NewUploadSession {
        miniapp_id: Uuid::from_u128(11),
        user_id: None,
        file_id: None,
        purpose: UploadPurpose::Package,
        meta: json!({"version_name": "0.1.0", "uploaded_by": 7}),
        storage_upload_id: Some("fixture-multipart-upload".into()),
        part_size: 8 * 1024 * 1024,
        total_size: 20 * 1024 * 1024,
        sha256: Some([0x51_u8; 32]),
        expires_at: DateTime::from_timestamp(2_000_000_000, 0).unwrap(),
    }
}

/// Runs the fixture with the same row-level policies applied to file requests.
fn as_file_app<T>(
    conn: &mut PgConnection,
    f: impl FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
) -> T {
    conn.transaction(|conn| {
        conn.batch_execute("SET LOCAL ROLE mp_file_app")?;
        f(conn)
    })
    .unwrap()
}

/// An app role can create and read its own session while another tenant sees no row.
#[test]
fn should_restore_open_package_upload_only_for_the_owning_tenant() {
    // given
    let pool = pg_test_db::fresh_pool("upload_session_package", 1);
    let mut conn = pool.get().unwrap();
    let tenant = Uuid::from_u128(1);
    let other_tenant = Uuid::from_u128(2);
    let package = new_package_upload();

    as_file_app(&mut conn, |conn| {
        // when
        let created = UploadSessionRepository::create(conn, tenant, &package)?;
        let found = UploadSessionRepository::find(conn, tenant, created.id)?.unwrap();

        // then
        assert_eq!(created.id.get_version_num(), 7);
        assert_eq!(found.id, created.id);
        assert_eq!(found.tenant_id, tenant);
        assert_eq!(found.state, UploadSessionState::Open);
        assert!(found.parts_done.is_empty());
        assert_eq!(found.data.purpose, UploadPurpose::Package);
        assert_eq!(found.data.miniapp_id, package.miniapp_id);
        assert_eq!(found.data.user_id, package.user_id);
        assert_eq!(found.data.file_id, package.file_id);
        assert_eq!(found.data.meta, package.meta);
        assert_eq!(found.data.storage_upload_id, package.storage_upload_id);
        assert_eq!(found.data.part_size, package.part_size);
        assert_eq!(found.data.total_size, package.total_size);
        assert_eq!(found.data.sha256, package.sha256);
        assert_eq!(found.data.expires_at, package.expires_at);
        assert!(UploadSessionRepository::find(conn, other_tenant, created.id)?.is_none());
        Ok(())
    });
}

/// Terminal transitions affect only the owner's open session and cannot overwrite the first result.
#[test]
fn should_transition_each_open_upload_once_when_owned_by_the_tenant() {
    // given
    let pool = pg_test_db::fresh_pool("upload_session_states", 1);
    let tenant = Uuid::from_u128(21);
    let other_tenant = Uuid::from_u128(22);
    let scenarios = [
        (UploadPurpose::UserFile, UploadSessionState::Completed),
        (UploadPurpose::Sticker, UploadSessionState::Aborted),
        (UploadPurpose::Export, UploadSessionState::Expired),
    ];
    assert_tenant_predicate!(pool, {
        let mut conn = pool.get().unwrap();
        as_file_app(&mut conn, |conn| {
            for (purpose, terminal) in scenarios {
                let upload = NewUploadSession {
                    user_id: Some(Uuid::from_u128(23)),
                    file_id: Some(Uuid::from_u128(24)),
                    purpose,
                    sha256: None,
                    storage_upload_id: None,
                    ..new_package_upload()
                };
                let open = UploadSessionRepository::create(conn, tenant, &upload)?;
                assert_eq!(open.state, UploadSessionState::Open);
                assert!(matches!(
                    UploadSessionRepository::transition_open(
                        conn,
                        tenant,
                        open.id,
                        UploadSessionState::Open
                    ),
                    Err(RepositoryError::Validation(_))
                ));
                assert!(UploadSessionRepository::transition_open(
                    conn,
                    other_tenant,
                    open.id,
                    terminal
                )?
                .is_none());

                // when
                let updated =
                    UploadSessionRepository::transition_open(conn, tenant, open.id, terminal)?
                        .expect("own open session can change state");

                // then
                assert_eq!(updated.state, terminal);
                assert_eq!(updated.data.purpose, purpose);
                assert_eq!(updated.data.user_id, upload.user_id);
                assert_eq!(updated.data.file_id, upload.file_id);
                assert_eq!(updated.data.sha256, None);
                assert_eq!(updated.data.storage_upload_id, None);
                assert!(
                    UploadSessionRepository::transition_open(conn, tenant, open.id, terminal)?
                        .is_none()
                );
                let stored = UploadSessionRepository::find(conn, tenant, open.id)?.unwrap();
                assert_eq!(stored.state, terminal);
            }
            Ok(())
        });
    });
}

/// Concurrent completion and cancellation cannot both win against the same open row.
#[test]
fn should_commit_one_terminal_state_when_two_operations_compete() {
    // given
    let pool = pg_test_db::fresh_pool("upload_session_concurrent", 2);
    let tenant = Uuid::from_u128(41);
    let mut first_connection = pool.get().unwrap();
    let id = as_file_app(&mut first_connection, |conn| {
        Ok(UploadSessionRepository::create(conn, tenant, &new_package_upload())?.id)
    });
    let second_connection = pool.get().unwrap();
    let start = Barrier::new(2);

    // when
    let results = std::thread::scope(|scope| {
        let start = &start;
        let attempts = [
            (first_connection, UploadSessionState::Completed),
            (second_connection, UploadSessionState::Aborted),
        ];
        attempts
            .map(|(mut conn, terminal)| {
                scope.spawn(move || {
                    start.wait();
                    as_file_app(&mut conn, |conn| {
                        Ok(
                            UploadSessionRepository::transition_open(conn, tenant, id, terminal)?
                                .map(|row| row.state),
                        )
                    })
                })
            })
            .map(|attempt| attempt.join().unwrap())
    });

    // then
    let mut winners = results.into_iter().flatten();
    let winner = winners.next().expect("one transition committed");
    assert!(winners.next().is_none());
    let mut conn = pool.get().unwrap();
    let stored = as_file_app(&mut conn, |conn| {
        Ok(UploadSessionRepository::find(conn, tenant, id)?
            .unwrap()
            .state)
    });
    assert_eq!(stored, winner);
}

tenant_rls_shared_cases! {
    upload_session_rls,
    table: "mp_file.upload_session",
    role: "mp_file_app",
    key: "tenant_id",
    seed: |tenant: uuid::Uuid, n: i64| format!(
        "INSERT INTO mp_file.upload_session (id, tenant_id, miniapp_id, purpose, part_size, total_size, expires_at) \
         VALUES ('{}', '{tenant}', '{}', 'package', 8388608, 20971520, '2033-05-18T03:33:20Z')",
        uuid::Uuid::from_u128(0x34_0000 + n as u128),
        uuid::Uuid::from_u128(0x34_1000 + n as u128)
    ),
}
