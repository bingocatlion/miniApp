//! PostgreSQL contract for tenant-scoped native account verification codes.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection, sql_types::BigInt, Connection, PgConnection, QueryableByName,
    RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::{
        native_otp::{NativeOtpContext, NativeOtpIssuance, NativeOtpPurpose, NativeOtpRepository},
        TenantTx,
    },
    RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Checks contact quotas, intent and device separation, attempt caps and single-use verification.
#[test]
fn should_enforce_native_verification_code_scope_limits_and_single_use() {
    let url = pg_test_db::fresh_database_url("native_otp");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let other_host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let other_device = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES
           ('{tenant}','Native OTP','native-otp.example'),
           ('{other_tenant}','Other OTP','other-otp.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source) VALUES
           ('{host}','{tenant}','otp-native-host','Native',ARRAY['ios'],'native'),
           ('{other_host}','{other_tenant}','otp-other-host','Other',ARRAY['ios'],'native');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
           ('{sibling}','{tenant}','{host}',decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex')),
           ('{other_device}','{other_tenant}','{other_host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    let connect = || {
        let mut connection = PgConnection::establish(&url).unwrap();
        connection.batch_execute("SET ROLE mp_auth_app").unwrap();
        connection
    };
    let mut conn = connect();
    let key = [74; 32];
    let now = Utc.timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    let register = NativeOtpContext {
        tenant_id: tenant,
        device_key_id: device,
        login_id: "hello@example.org",
        purpose: NativeOtpPurpose::Register,
    };
    let login = NativeOtpContext {
        purpose: NativeOtpPurpose::Login,
        ..register
    };
    let sibling_login = NativeOtpContext {
        device_key_id: sibling,
        ..login
    };
    let other_register = NativeOtpContext {
        tenant_id: other_tenant,
        device_key_id: other_device,
        ..register
    };
    let mismatched_device = NativeOtpContext {
        tenant_id: other_tenant,
        ..register
    };
    assert!(matches!(
        NativeOtpRepository::issue(&mut conn, mismatched_device, &key, now),
        Err(RepositoryError::NotFound(_))
    ));
    let NativeOtpIssuance::Issued {
        code, expires_at, ..
    } = NativeOtpRepository::issue(&mut conn, register, &key, now).unwrap()
    else {
        panic!("first code was throttled");
    };
    assert_eq!(expires_at, now + Duration::minutes(10));
    assert!(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()));
    assert!(matches!(
        NativeOtpRepository::issue(&mut conn, sibling_login, &key, now + Duration::seconds(59)).unwrap(),
        NativeOtpIssuance::RateLimited { retry_at } if retry_at == now + Duration::minutes(1)
    ));
    assert!(!NativeOtpRepository::consume(&mut conn, sibling_login, &key, &code, now).unwrap());
    assert!(!NativeOtpRepository::consume(&mut conn, login, &key, &code, now).unwrap());
    assert!(!NativeOtpRepository::consume(&mut conn, other_register, &key, &code, now).unwrap());
    let issue_barrier = std::sync::Barrier::new(2);
    let concurrent_issue = std::thread::scope(|threads| {
        [connect(), connect()]
            .map(|mut connection| {
                let barrier = &issue_barrier;
                threads.spawn(move || {
                    barrier.wait();
                    NativeOtpRepository::issue(&mut connection, other_register, &key, now).unwrap()
                })
            })
            .map(|handle| handle.join().unwrap())
    });
    let [first_issue, second_issue] = concurrent_issue;
    let retry = match (first_issue, second_issue) {
        (NativeOtpIssuance::Issued { .. }, NativeOtpIssuance::RateLimited { retry_at })
        | (NativeOtpIssuance::RateLimited { retry_at }, NativeOtpIssuance::Issued { .. }) => {
            retry_at
        }
        _ => panic!("a contact in the other tenant should issue exactly once"),
    };
    assert_eq!(retry, now + Duration::minutes(1));
    let barrier = std::sync::Barrier::new(2);
    let consumed = std::thread::scope(|threads| {
        [connect(), connect()]
            .map(|mut connection| {
                let barrier = &barrier;
                let code = code.as_str();
                threads.spawn(move || {
                    barrier.wait();
                    NativeOtpRepository::consume(&mut connection, register, &key, code, now)
                        .unwrap()
                })
            })
            .map(|handle| handle.join().unwrap())
    });
    assert_ne!(consumed[0], consumed[1]);

    let NativeOtpIssuance::Issued { code, .. } =
        NativeOtpRepository::issue(&mut conn, login, &key, now + Duration::minutes(1)).unwrap()
    else {
        panic!("one-minute limit did not release");
    };
    let wrong = if code.as_str() == "000000" {
        "999999"
    } else {
        "000000"
    };
    let after = now + Duration::minutes(1);
    for _ in 0..5 {
        assert!(!NativeOtpRepository::consume(&mut conn, login, &key, wrong, after).unwrap());
    }
    assert!(!NativeOtpRepository::consume(&mut conn, login, &key, &code, after).unwrap());
    let NativeOtpIssuance::Issued {
        code, expires_at, ..
    } = NativeOtpRepository::issue(&mut conn, login, &key, now + Duration::minutes(2)).unwrap()
    else {
        panic!("following challenge did not issue");
    };
    assert!(!NativeOtpRepository::consume(&mut conn, login, &key, &code, expires_at).unwrap());
    let issued_at = now + Duration::minutes(2);
    let cancelled: Result<(), RepositoryError> = conn.transaction(|transaction| {
        assert!(NativeOtpRepository::consume(
            transaction,
            login,
            &key,
            &code,
            issued_at
        )?);
        Err(RepositoryError::Validation(
            "fixture action cancelled".into(),
        ))
    });
    assert!(matches!(cancelled, Err(RepositoryError::Validation(_))));
    assert!(NativeOtpRepository::consume(&mut conn, login, &key, &code, issued_at).unwrap());
    for minute in 3..10 {
        assert!(matches!(
            NativeOtpRepository::issue(&mut conn, register, &key, now + Duration::minutes(minute))
                .unwrap(),
            NativeOtpIssuance::Issued { .. }
        ));
    }
    assert!(matches!(
        NativeOtpRepository::issue(&mut conn, register, &key, now + Duration::hours(23)).unwrap(),
        NativeOtpIssuance::RateLimited { retry_at } if retry_at == now + Duration::hours(24)
    ));
    assert!(matches!(
        NativeOtpRepository::issue(&mut conn, register, &key, now + Duration::hours(24)).unwrap(),
        NativeOtpIssuance::Issued { .. }
    ));
    let visible = diesel::sql_query("SELECT count(*) AS count FROM mp_auth.native_otp_challenge")
        .get_result::<Count>(&mut conn)
        .unwrap();
    assert_eq!(
        visible.count, 0,
        "auth role without tenant context must see no codes"
    );
    let other_visible = TenantTx::run(&mut conn, other_tenant, |transaction| {
        Ok(
            diesel::sql_query("SELECT count(*) AS count FROM mp_auth.native_otp_challenge")
                .get_result::<Count>(transaction)?
                .count,
        )
    })
    .unwrap();
    assert_eq!(other_visible, 1, "tenant context admits only its own code");
    let stored = diesel::sql_query(
        "SELECT count(*) AS count FROM mp_auth.native_otp_challenge
         WHERE octet_length(code_hash) = 32 AND octet_length(contact_hash) = 32",
    )
    .get_result::<Count>(&mut owner)
    .unwrap();
    assert_eq!(stored.count, 12);
}
