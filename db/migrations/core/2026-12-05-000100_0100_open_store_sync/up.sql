CREATE SEQUENCE mp_file.store_kv_version_seq AS bigint;
SELECT setval('mp_file.store_kv_version_seq',
    GREATEST(COALESCE((SELECT max(version) FROM mp_file.store_kv), 0) + 1, 1), false);
CREATE UNIQUE INDEX store_kv_scope_version ON mp_file.store_kv (tenant_id, miniapp_id, user_id, version);

INSERT INTO mp_auth.scope_catalog (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
VALUES ('store.sync', '{"zh-CN":"同步小程序存储","en":"Sync mini-app storage"}',
        '{"zh-CN":"在设备之间同步此小程序的存储数据","en":"Sync this mini-app’s stored data across devices"}', true, true)
ON CONFLICT (scope) DO NOTHING;
