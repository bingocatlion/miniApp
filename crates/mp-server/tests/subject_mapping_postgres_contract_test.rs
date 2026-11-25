//! PostgreSQL contracts for pairwise subject mappings.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{sync::Barrier, thread};

use diesel::{
    connection::SimpleConnection, sql_types::BigInt, Connection, PgConnection, QueryableByName,
    RunQueryDsl,
};
use mp_kernel::identity_derivation::{openid, unionid};
use mp_server::repository::{
    diesel_impl::subject_mapping::{SubjectMappingRepository, SubjectTarget},
    RepositoryError,
};
use uuid::Uuid;

#[derive(QueryableByName)]
struct MappingCounts {
    #[diesel(sql_type = BigInt)]
    openids: i64,
    #[diesel(sql_type = BigInt)]
    unionids: i64,
}

/// Seeds a tenant, end user, organization and application all owned by that tenant.
fn seed_scope(conn: &mut PgConnection, owner: u64) -> (Uuid, Uuid, Uuid, Uuid) {
    let tenant = Uuid::now_v7();
    let user = Uuid::now_v7();
    let org = Uuid::now_v7();
    let app = Uuid::now_v7();
    conn.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain)
           VALUES ('{tenant}','Pairwise {owner}','pairwise-{owner}.example');
         INSERT INTO public.users (id,tenant_id,username,email,password_hash)
           VALUES ({owner},'{tenant}','owner','owner@example.test','fixture');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source)
           VALUES ('{user}','{tenant}','fixture-user-{owner}','native');
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id)
           VALUES ('{org}','{tenant}','fixture-org-{owner}','Fixture Organization',{owner});
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name)
           VALUES ('{app}','{tenant}','{org}','mp_app_fixture_{owner}','Fixture App');",
    ))
    .unwrap();
    (tenant, user, org, app)
}

/// Connects using the domain role exercised by the runtime.
fn auth_connection(url: &str) -> PgConnection {
    let mut conn = PgConnection::establish(url).unwrap();
    conn.batch_execute("SET ROLE mp_auth_app").unwrap();
    conn
}

/// Checks repeat and concurrent allocation, stored values, and boundaries of reverse resolution.
#[test]
fn should_persist_and_reverse_resolve_each_subject_in_its_tenant_scope() {
    let url = pg_test_db::fresh_database_url("subject_mapping");
    let mut owner = PgConnection::establish(&url).unwrap();
    let (tenant, user, org, app) = seed_scope(&mut owner, 100_101);
    let (other_tenant, other_user, other_org, other_app) = seed_scope(&mut owner, 100_102);
    let sibling_app = Uuid::now_v7();
    let conflicting_app = Uuid::now_v7();
    let key = [0x31; 32];
    let historical = openid(&key, user.as_bytes(), conflicting_app.as_bytes());
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name)
           VALUES ('{sibling_app}','{tenant}','{org}','mp_app_fixture_sibling','Sibling App'),
                  ('{conflicting_app}','{tenant}','{org}','mp_app_fixture_conflict','Conflicting App');
         INSERT INTO mp_auth.openid_mapping (user_id,miniapp_id,openid)
           VALUES ('{user}','{sibling_app}','{historical}');",
        ))
        .unwrap();

    let target = SubjectTarget::Miniapp(app);
    let sibling = SubjectTarget::Miniapp(sibling_app);
    let conflicting = SubjectTarget::Miniapp(conflicting_app);
    let organization = SubjectTarget::Organization(org);
    let expected_openid = openid(&key, user.as_bytes(), app.as_bytes());
    let expected_unionid = unionid(&key, user.as_bytes(), org.as_bytes());
    let mut conn = auth_connection(&url);
    assert_eq!(
        SubjectMappingRepository::get_or_create(&mut conn, tenant, user, sibling, &key).unwrap(),
        historical
    );
    assert!(matches!(
        SubjectMappingRepository::get_or_create(&mut conn, tenant, user, conflicting, &key),
        Err(RepositoryError::NotFound(_))
    ));
    assert_eq!(
        SubjectMappingRepository::lookup_user(&mut conn, tenant, conflicting, &historical).unwrap(),
        None
    );
    let barrier = Barrier::new(4);
    thread::scope(|scope| {
        let tasks: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = auth_connection(&url);
                    barrier.wait();
                    SubjectMappingRepository::get_or_create(&mut conn, tenant, user, target, &key)
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.join().unwrap().unwrap(), expected_openid);
        }
    });
    for _ in 0..2 {
        assert_eq!(
            SubjectMappingRepository::get_or_create(&mut conn, tenant, user, organization, &key)
                .unwrap(),
            expected_unionid
        );
    }
    for (scope, subject) in [
        (target, expected_openid.as_str()),
        (sibling, historical.as_str()),
        (organization, expected_unionid.as_str()),
    ] {
        assert_eq!(
            SubjectMappingRepository::lookup_user(&mut conn, tenant, scope, subject).unwrap(),
            Some(user)
        );
        assert_eq!(
            SubjectMappingRepository::lookup_user(&mut conn, other_tenant, scope, subject).unwrap(),
            None
        );
    }
    for (requested_user, scope) in [
        (other_user, target),
        (user, SubjectTarget::Miniapp(other_app)),
        (user, SubjectTarget::Organization(other_org)),
    ] {
        assert!(matches!(
            SubjectMappingRepository::get_or_create(&mut conn, tenant, requested_user, scope, &key),
            Err(RepositoryError::NotFound(_))
        ));
    }
    assert_eq!(
        SubjectMappingRepository::lookup_user(&mut conn, tenant, sibling, &expected_openid)
            .unwrap(),
        None
    );
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.mp_user SET state = 'banned' WHERE id = '{user}'",
        ))
        .unwrap();
    assert_eq!(
        SubjectMappingRepository::lookup_user(&mut conn, tenant, target, &expected_openid).unwrap(),
        None
    );
    let count_sql = "SELECT (SELECT count(*) FROM mp_auth.openid_mapping) AS openids,
                            (SELECT count(*) FROM mp_auth.unionid_mapping) AS unionids";
    let counts = diesel::sql_query(count_sql)
        .get_result::<MappingCounts>(&mut conn)
        .unwrap();
    assert_eq!((counts.openids, counts.unionids), (0, 0));
    let counts = diesel::sql_query(count_sql)
        .get_result::<MappingCounts>(&mut owner)
        .unwrap();
    assert_eq!((counts.openids, counts.unionids), (2, 1));
}
