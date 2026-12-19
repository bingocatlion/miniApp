//! Checks the projection row shapes against the migrated PostgreSQL tables.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection, sql_query, sql_types::Bool, QueryableByName, RunQueryDsl,
};
use mp_server::search::document::{
    DocBuilder, DocumentChange, MiniAppRow, MiniAppTranslationRow, OrgRow, VersionRow,
};
use mp_server::search::projection::{self, ProjectionKey};
use mp_server::search_index::IndexKind;
use serde_json::{json, Value};
use uuid::Uuid;

const FIXTURE: &str = r#"
INSERT INTO public.tenants (id, name, domain)
VALUES ('b4000000-0000-0000-0000-000000000001', 'Projection fixture', 'projection.test');
INSERT INTO public.users (id, tenant_id, username, email, password_hash, real_name)
VALUES (840001, 'b4000000-0000-0000-0000-000000000001', 'fixture-owner',
        'owner@projection.test', 'fixture-only', 'Fixture Owner');
INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state, profile)
VALUES ('b4000000-0000-0000-0000-000000000002', 'b4000000-0000-0000-0000-000000000001',
        'org_projection_fixture', 'Fixture Org', 840001, 'active', '{"company":"Fixture Co","contact":"fixture-only"}');
INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, listing, state, category, description)
VALUES ('b4000000-0000-0000-0000-000000000003', 'b4000000-0000-0000-0000-000000000001',
        'b4000000-0000-0000-0000-000000000002', 'mp_app_projection_fixture',
        'Fixture App', 'listed', 'active', 'utility', repeat('猫', 2001));
INSERT INTO mp_miniapp.miniapp_i18n (miniapp_id, locale, name)
VALUES ('b4000000-0000-0000-0000-000000000003', 'ja-JP', 'サンプル');
INSERT INTO mp_miniapp.package_artifact
    (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, main_size_bytes, file_count, app_config, pages, uploaded_by)
VALUES ('b4000000-0000-0000-0000-000000000004', 'b4000000-0000-0000-0000-000000000001',
        'b4000000-0000-0000-0000-000000000003', 'fixture.pkg', decode(repeat('ab', 32), 'hex'),
        100, 100, 1, '{}', '{}', 840001);
INSERT INTO mp_miniapp.miniapp_version (id, tenant_id, miniapp_id, package_id, version_name, state, submitted_by)
VALUES ('b4000000-0000-0000-0000-000000000005', 'b4000000-0000-0000-0000-000000000001',
        'b4000000-0000-0000-0000-000000000003', 'b4000000-0000-0000-0000-000000000004', '1.2.3', 'approved', 840001);
INSERT INTO mp_release.release (tenant_id, miniapp_id, version_id, version_code, slot, created_by)
VALUES ('b4000000-0000-0000-0000-000000000001', 'b4000000-0000-0000-0000-000000000003',
        'b4000000-0000-0000-0000-000000000005', 1042, 'stable', 840001);
INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
VALUES ('b4000000-0000-0000-0000-000000000006', 'b4000000-0000-0000-0000-000000000001',
        'host_projection_fixture', 'Fixture Host', '{web}');
INSERT INTO mp_release.miniapp_host_binding (tenant_id, miniapp_id, host_app_id, state)
VALUES ('b4000000-0000-0000-0000-000000000001', 'b4000000-0000-0000-0000-000000000003',
        'b4000000-0000-0000-0000-000000000006', 'approved');
INSERT INTO mp_analytics.daily_snapshot (tenant_id, miniapp_id, host_app_id, day, metrics)
VALUES ('b4000000-0000-0000-0000-000000000001', 'b4000000-0000-0000-0000-000000000003',
        'b4000000-0000-0000-0000-000000000006', CURRENT_DATE - 1, '{"launches":17}');
"#;

/// Decodes all three projection shapes from migrated tables and their joined source records.
#[test]
fn should_project_migrated_rows_with_optional_and_joined_fields() {
    let pool = pg_test_db::fresh_pool("search_document", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(FIXTURE).unwrap();

    let app = sql_query(
        "SELECT a.id, a.tenant_id, a.app_id, a.app_alias, a.org_id, a.name, a.description, a.category,
                ARRAY[]::text[] AS tags,
                ARRAY(SELECT b.host_app_id FROM mp_release.miniapp_host_binding b
                      WHERE b.miniapp_id = a.id AND b.tenant_id = a.tenant_id AND b.state = 'approved') AS host_app_ids,
                a.listing, a.state, v.version_name, r.version_code,
                COALESCE((SELECT SUM((s.metrics->>'launches')::bigint)::bigint
                    FROM mp_analytics.daily_snapshot s WHERE s.miniapp_id = a.id AND s.tenant_id = a.tenant_id
                    AND s.day >= CURRENT_DATE - 30), 0::bigint) AS launch_30d,
                a.updated_at
         FROM mp_miniapp.miniapp a
         LEFT JOIN mp_release.release r ON r.miniapp_id = a.id AND r.tenant_id = a.tenant_id
            AND r.state = 'active' AND r.slot = 'stable'
         LEFT JOIN mp_miniapp.miniapp_version v ON v.id = r.version_id AND v.tenant_id = a.tenant_id AND v.miniapp_id = a.id
         WHERE a.app_id = 'mp_app_projection_fixture'",
    )
    .get_result::<MiniAppRow>(&mut conn)
    .unwrap();
    let translations = sql_query(
        "SELECT i.locale, i.name, i.description FROM mp_miniapp.miniapp_i18n i
         JOIN mp_miniapp.miniapp a ON a.id = i.miniapp_id WHERE a.app_id = 'mp_app_projection_fixture'",
    )
    .load::<MiniAppTranslationRow>(&mut conn)
    .unwrap();
    let app = payload(DocBuilder::miniapp(app, &translations, &["ja-JP".into()], 41).unwrap());
    assert_eq!(app["name_ja"], "サンプル");
    assert_eq!(app["description"].as_str().unwrap().chars().count(), 2000);
    assert_eq!(
        app["host_app_ids"],
        json!(["b4000000-0000-0000-0000-000000000006"])
    );
    assert_eq!(app["launch_30d"], 17);
    assert_eq!(app["version_code"], 1042);
    assert_eq!(app["version_name"], "1.2.3");

    let version = sql_query(
        "SELECT v.id, v.tenant_id, v.miniapp_id, a.org_id, a.app_id, a.name AS app_name, v.version_name,
                (SELECT max(r.version_code) FROM mp_release.release r WHERE r.tenant_id=v.tenant_id AND r.version_id=v.id) AS version_code,
                v.state, v.submitted_by, v.submitted_at, v.updated_at, (a.state = 'tombstoned') AS app_tombstoned
         FROM mp_miniapp.miniapp_version v
         JOIN mp_miniapp.miniapp a ON a.id = v.miniapp_id AND a.tenant_id = v.tenant_id
         WHERE a.app_id = 'mp_app_projection_fixture'",
    )
    .get_result::<VersionRow>(&mut conn)
    .unwrap();
    let version = payload(DocBuilder::version(version, 42).unwrap());
    assert_eq!(version["miniapp_id"], app["id"]);
    assert_eq!(version["app_name"], app["name"]);
    assert_eq!(version["submitted_at"], Value::Null);
    assert_eq!(version["generation"], 42);

    let org = sql_query(
        "SELECT o.id, o.tenant_id, o.org_ref, o.name, o.state, o.updated_at,
                COALESCE(u.real_name, u.username)::text AS owner_name, o.profile->>'company' AS company
         FROM mp_developer.developer_org o
         JOIN public.users u ON u.id = o.owner_user_id AND u.tenant_id = o.tenant_id
         WHERE o.org_ref = 'org_projection_fixture'",
    )
    .get_result::<OrgRow>(&mut conn)
    .unwrap();
    let org = payload(DocBuilder::org(org, 43).unwrap());
    assert_eq!(org["id"], app["org_id"]);
    assert_eq!(org["tenant_id"], app["tenant_id"]);
    assert_eq!(org["owner_name"], "Fixture Owner");
    assert_eq!(org["company"], "Fixture Co");
    assert!(org.get("profile").is_none());
}

/// Extracts the body that would be sent to a search engine.
fn payload(change: DocumentChange) -> Value {
    let DocumentChange::Upsert { document, .. } = change else {
        panic!("fixture row must produce an upsert");
    };
    document
}

/// Rebuild scans stay inside the requested tenant and index with a bounded UUID cursor.
#[test]
fn should_scan_rebuild_source_keys_and_load_latest_intents() {
    let pool = pg_test_db::fresh_pool("search_rebuild_keys", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(FIXTURE).unwrap();
    conn.batch_execute(
        "INSERT INTO public.tenants (id, name, domain)
         VALUES ('b4000000-0000-0000-0000-000000000010', 'Other tenant', 'outside-projection.test');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash)
         VALUES (840002, 'b4000000-0000-0000-0000-000000000010', 'outside-owner',
                 'outside@projection.test', 'fixture-only');
         INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id)
         VALUES ('b4000000-0000-0000-0000-000000000011', 'b4000000-0000-0000-0000-000000000010',
                 'org_projection_outside', 'Outside org', 840002);
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name)
         VALUES
           ('b4000000-0000-0000-0000-000000000008', 'b4000000-0000-0000-0000-000000000001',
            'b4000000-0000-0000-0000-000000000002', 'fixture_no_outbox', 'No outbox yet'),
           ('b4000000-0000-0000-0000-000000000009', 'b4000000-0000-0000-0000-000000000010',
            'b4000000-0000-0000-0000-000000000011', 'fixture_outside_tenant', 'Outside tenant');
         INSERT INTO mp_search.search_outbox (tenant_id, index, doc_id, op, generation)
         VALUES
           ('b4000000-0000-0000-0000-000000000001', 'miniapps',
            'B4000000-0000-0000-0000-000000000003', 'delete', 20),
           ('b4000000-0000-0000-0000-000000000001', 'miniapps',
            'b4000000-0000-0000-0000-000000000003', 'upsert', 20),
           ('b4000000-0000-0000-0000-000000000001', 'miniapps',
            'b4000000-0000-0000-0000-000000000003', 'upsert', 19),
           ('b4000000-0000-0000-0000-000000000010', 'miniapps',
            'b4000000-0000-0000-0000-000000000003', 'upsert', 100),
           ('b4000000-0000-0000-0000-000000000001', 'miniapps', '*', 'upsert', 200),
           ('b4000000-0000-0000-0000-000000000001', 'versions',
            'b4000000-0000-0000-0000-000000000005', 'upsert', 50);
         SET ROLE mp_search_worker;",
    )
    .unwrap();

    let tenant = Uuid::from_u128(0xb4000000_0000_0000_0000_000000000001);
    let app = Uuid::from_u128(0xb4000000_0000_0000_0000_000000000003);
    let page = projection::rebuild_keys(&mut conn, tenant, IndexKind::MiniApps, None, 1).unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].doc_id, app);
    assert_eq!(page[0].generation, 20);
    assert!(page[0].deleted);
    let page =
        projection::rebuild_keys(&mut conn, tenant, IndexKind::MiniApps, Some(app), 500).unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(
        page[0].doc_id,
        Uuid::from_u128(0xb4000000_0000_0000_0000_000000000008)
    );
    assert_eq!(page[0].generation, 0);
    assert!(!page[0].deleted);
    assert!(projection::rebuild_keys(
        &mut conn,
        tenant,
        IndexKind::MiniApps,
        Some(page[0].doc_id),
        500
    )
    .unwrap()
    .is_empty());
    for (kind, doc_id, generation) in [
        (
            IndexKind::Versions,
            Uuid::from_u128(0xb4000000_0000_0000_0000_000000000005),
            50,
        ),
        (
            IndexKind::Orgs,
            Uuid::from_u128(0xb4000000_0000_0000_0000_000000000002),
            0,
        ),
    ] {
        let page = projection::rebuild_keys(&mut conn, tenant, kind, None, 500).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].doc_id, doc_id);
        assert_eq!(page[0].generation, generation);
        assert!(!page[0].deleted);
    }
    for size in [0, 501] {
        assert!(
            projection::rebuild_keys(&mut conn, tenant, IndexKind::MiniApps, None, size).is_err()
        );
    }
}

/// A version document carries its parent organization and any assigned release code.
#[test]
fn version_projection_supports_organization_filters_and_unreleased_versions() {
    let pool = pg_test_db::fresh_pool("search_version_scope", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(FIXTURE).unwrap();
    conn.batch_execute(
        "INSERT INTO mp_miniapp.miniapp_version(id,tenant_id,miniapp_id,package_id,version_name,submitted_by)
         VALUES ('b4000000-0000-0000-0000-00000000000a','b4000000-0000-0000-0000-000000000001',
                 'b4000000-0000-0000-0000-000000000003','b4000000-0000-0000-0000-000000000004','2.0.0',840001);
         INSERT INTO mp_release.release(tenant_id,miniapp_id,version_id,version_code,slot,state,created_by)
         VALUES ('b4000000-0000-0000-0000-000000000001','b4000000-0000-0000-0000-000000000003',
                 'b4000000-0000-0000-0000-000000000005',1043,'stable','superseded',840001);
         SET ROLE mp_search_worker;",
    ).unwrap();
    let tenant_id = Uuid::from_u128(0xb4000000_0000_0000_0000_000000000001);
    let keys = [5, 10].map(|suffix| ProjectionKey {
        tenant_id,
        doc_id: Uuid::from_u128(0xb4000000_0000_0000_0000_000000000000 + suffix),
    });
    let documents: Vec<_> = projection::versions(&mut conn, &keys)
        .unwrap()
        .into_iter()
        .map(|row| payload(DocBuilder::version(row, 1).unwrap()))
        .collect();
    for (name, code) in [("1.2.3", json!(1043)), ("2.0.0", Value::Null)] {
        let document = documents
            .iter()
            .find(|doc| doc["version_name"] == name)
            .unwrap();
        assert_eq!(document["org_id"], "b4000000-0000-0000-0000-000000000002");
        assert_eq!(document.get("version_code"), Some(&code));
    }
}

/// The worker reads its batch by tenant and document key without receiving source table grants.
#[test]
fn should_read_a_scoped_projection_batch_as_the_search_worker() {
    #[derive(QueryableByName)]
    struct Allowed {
        #[diesel(sql_type = Bool)]
        source_table: bool,
        #[diesel(sql_type = Bool)]
        worker_only: bool,
    }

    let pool = pg_test_db::fresh_pool("search_projection_worker", 1);
    let mut conn = pool.get().unwrap();
    conn.batch_execute(FIXTURE).unwrap();
    let tenant_id = Uuid::parse_str("b4000000-0000-0000-0000-000000000001").unwrap();
    let key = |doc_id: &str| ProjectionKey {
        tenant_id,
        doc_id: Uuid::parse_str(doc_id).unwrap(),
    };
    let app_key = key("b4000000-0000-0000-0000-000000000003");
    let version_key = key("b4000000-0000-0000-0000-000000000005");
    let org_key = key("b4000000-0000-0000-0000-000000000002");
    let wrong_tenant = |key: ProjectionKey| ProjectionKey {
        tenant_id: Uuid::new_v4(),
        ..key
    };
    conn.batch_execute("SET ROLE mp_search_worker").unwrap();

    let mut apps =
        projection::miniapps(&mut conn, &[wrong_tenant(app_key), app_key, app_key]).unwrap();
    assert_eq!(apps.len(), 1);
    let app = apps.pop().unwrap();
    assert_eq!(app.row.id, app_key.doc_id);
    assert_eq!(app.row.tenant_id, tenant_id);
    let document =
        payload(DocBuilder::miniapp(app.row, &app.translations, &["ja-JP".into()], 71).unwrap());
    assert_eq!(document["name_ja"], "サンプル");
    assert_eq!(document["launch_30d"], 17);
    assert_eq!(
        document["host_app_ids"],
        json!(["b4000000-0000-0000-0000-000000000006"])
    );
    assert_eq!(document["version_code"], 1042);
    assert!(document.get("app_secret_hash").is_none());

    let versions =
        projection::versions(&mut conn, &[wrong_tenant(version_key), version_key]).unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].app_id, "mp_app_projection_fixture");
    let orgs = projection::orgs(&mut conn, &[wrong_tenant(org_key), org_key]).unwrap();
    assert_eq!(orgs.len(), 1);
    assert_eq!(orgs[0].owner_name, "Fixture Owner");
    assert_eq!(orgs[0].company.as_deref(), Some("Fixture Co"));
    assert!(projection::miniapps(&mut conn, &[]).unwrap().is_empty());
    assert_eq!(
        projection::miniapps(&mut conn, &[app_key; 500])
            .unwrap()
            .len(),
        1
    );
    assert!(projection::miniapps(&mut conn, &[app_key; 501]).is_err());
    assert!(sql_query(
        "SELECT id FROM mp_search.read_miniapps(ARRAY[NULL::uuid], ARRAY[]::uuid[])"
    )
    .execute(&mut conn)
    .is_err());
    assert!(sql_query("SELECT id FROM mp_miniapp.miniapp")
        .execute(&mut conn)
        .is_err());
    conn.batch_execute("RESET ROLE").unwrap();

    let privileges = sql_query(
        "SELECT has_table_privilege('mp_search_worker', 'mp_miniapp.miniapp', 'SELECT') AS source_table,
                has_function_privilege('mp_search_worker', 'mp_search.read_miniapps(uuid[],uuid[])', 'EXECUTE') AND
                NOT has_function_privilege('mp_search_app', 'mp_search.read_miniapps(uuid[],uuid[])', 'EXECUTE') AND
                NOT has_function_privilege('mp_dist_app', 'mp_search.read_versions(uuid[],uuid[])', 'EXECUTE') AND
                has_function_privilege('mp_search_worker', 'mp_search.read_versions_with_scope(uuid[],uuid[])', 'EXECUTE') AND
                NOT has_function_privilege('mp_search_app', 'mp_search.read_versions_with_scope(uuid[],uuid[])', 'EXECUTE') AND
                NOT has_function_privilege('mp_search_readonly', 'mp_search.read_orgs(uuid[],uuid[])', 'EXECUTE')
                AS worker_only",
    ).get_result::<Allowed>(&mut conn).unwrap();
    assert!(!privileges.source_table);
    assert!(privileges.worker_only);
}
