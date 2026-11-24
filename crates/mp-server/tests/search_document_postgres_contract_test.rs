//! Checks the projection row shapes against the migrated PostgreSQL tables.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, sql_query, RunQueryDsl};
use mp_server::search::document::{
    DocBuilder, DocumentChange, MiniAppRow, MiniAppTranslationRow, OrgRow, VersionRow,
};
use serde_json::{json, Value};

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
        "SELECT v.id, v.tenant_id, v.miniapp_id, a.app_id, a.name AS app_name, v.version_name,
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
