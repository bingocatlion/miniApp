//! Rows shared by API contracts that exercise distribution manifests.

#[cfg(feature = "miniapp-distribution")]
use diesel::{connection::SimpleConnection, PgConnection};
use uuid::Uuid;

/// The tenant, host, and device represented by a manifest token.
pub struct Device {
    pub tenant: Uuid,
    pub host: Uuid,
    pub id: Uuid,
}

#[cfg(feature = "miniapp-distribution")]
/// Seed a real miniapp and canonical artifact for the production manifest route.
pub fn seed_manifest_release(
    admin: &mut PgConnection,
    device: &Device,
    app: Uuid,
    slot: &str,
    code: i64,
    minimum: &str,
) -> mp_server::storage::ObjectKey {
    use mp_server::storage::ObjectKey;

    let org = Uuid::new_v4();
    let owner = 100_000 + code;
    let artifact = Uuid::new_v4();
    let version = Uuid::new_v4();
    let tenant = device.tenant;
    let host = device.host;
    let key = ObjectKey::package(tenant, app, version);
    if slot == "stable" {
        admin
            .batch_execute(&format!(
                "INSERT INTO public.users(id, tenant_id, username, email, password_hash)
                 VALUES ({owner}, '{tenant}', '{app}', '{app}@example.test', 'fixture');
                 INSERT INTO mp_developer.developer_org(id, tenant_id, org_ref, name, owner_user_id)
                 SELECT '{org}', '{tenant}', 'org-{app}', 'Org {code}', id FROM public.users
                   WHERE tenant_id = '{tenant}' AND username = '{app}';
                 INSERT INTO mp_miniapp.miniapp
                   (id, tenant_id, org_id, app_id, app_alias, name, state, listing, capabilities, approved_scopes)
                 VALUES ('{app}', '{tenant}', '{org}', 'mp_app_{code}', 'alias_{code}',
                         'Default name {code}', 'active', 'listed', '[\"file\"]', ARRAY['openid']);
                 INSERT INTO mp_miniapp.miniapp_i18n(miniapp_id, locale, name)
                 VALUES ('{app}', 'en-US', 'English name'), ('{app}', 'zh-CN', '中文名称');
                 INSERT INTO mp_release.miniapp_host_binding(tenant_id, miniapp_id, host_app_id, state)
                 VALUES ('{tenant}', '{app}', '{host}', 'approved');"
            ))
            .unwrap();
    }
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_miniapp.package_artifact
               (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, main_size_bytes,
                file_count, app_config, pages, uploaded_by)
             VALUES ('{artifact}', '{tenant}', '{app}', '{}', decode(repeat('a',64),'hex'),
                     8, 8, 1, '{{\"app\":{{\"ext\":{{\"minDiminaVersion\":\"{minimum}\"}}}}}}',
                     ARRAY['pages/index'], 1);
             INSERT INTO mp_miniapp.miniapp_version
               (id, tenant_id, miniapp_id, version_name, package_id, state, submitted_by)
             VALUES ('{version}', '{tenant}', '{app}', 'v{code}', '{artifact}', 'online', 1);
             INSERT INTO mp_release.release
               (tenant_id, miniapp_id, version_id, version_code, slot, state, ratio, created_by)
             VALUES ('{tenant}', '{app}', '{version}', {code}, '{slot}', 'active', 100, 1);",
            key.as_str()
        ))
        .unwrap();
    key
}
