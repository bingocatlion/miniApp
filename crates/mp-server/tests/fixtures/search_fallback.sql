INSERT INTO public.tenants (id, name, domain)
VALUES ('00000000-0000-0000-0000-000000000065', 'Fallback A', 'fallback-a.test'),
       ('00000000-0000-0000-0000-000000000066', 'Fallback B', 'fallback-b.test');
INSERT INTO public.users (id, tenant_id, username, email, password_hash)
VALUES (501, '00000000-0000-0000-0000-000000000065', 'owner-a', 'owner@fallback-a.test', 'fixture'),
       (502, '00000000-0000-0000-0000-000000000066', 'owner-b', 'owner@fallback-b.test', 'fixture');
INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
VALUES ('00000000-0000-0000-0000-0000000000c9', '00000000-0000-0000-0000-000000000065', 'org_fallback_a', 'Org A', 501, 'active'),
       ('00000000-0000-0000-0000-0000000000ca', '00000000-0000-0000-0000-000000000065', 'org_fallback_b', 'Org B', 501, 'active'),
       ('00000000-0000-0000-0000-0000000000cb', '00000000-0000-0000-0000-000000000066', 'org_fallback_c', 'Org C', 502, 'active');
INSERT INTO mp_miniapp.miniapp (tenant_id, org_id, app_id, name, app_alias, listing, state, category, app_secret_hash, updated_at)
VALUES ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'mp_app_fallback', E'specific %_\\ scope', 'literal-alias', 'listed', 'active', 'utility', 'private-fixture',
        to_timestamp(1700000000.75)),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000ca',
        'fallback_other_org', 'scope in another org', NULL, 'listed', 'active', 'utility', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'fallback_unbound', 'scope without host', NULL, 'listed', 'active', 'utility', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'fallback_unlisted', 'scope unlisted', NULL, 'unlisted', 'active', 'utility', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'fallback_category', 'scope other category', NULL, 'listed', 'active', 'media', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'fallback_suspended', 'scope suspended', NULL, 'listed', 'suspended', 'utility', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
        'fallback_retired', 'specific retired', NULL, 'listed', 'tombstoned', 'utility', NULL, DEFAULT),
       ('00000000-0000-0000-0000-000000000066', '00000000-0000-0000-0000-0000000000cb',
        'fallback_cross_tenant', E'specific %_\\ scope', 'literal-alias', 'listed', 'active', 'utility', NULL, DEFAULT);
INSERT INTO mp_miniapp.miniapp_i18n (miniapp_id, locale, name)
SELECT id, locale, '天気' FROM mp_miniapp.miniapp CROSS JOIN (VALUES ('ja-JP'), ('ja')) AS locales(locale)
WHERE app_id IN ('mp_app_fallback', 'fallback_cross_tenant');
INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms)
VALUES ('00000000-0000-0000-0000-00000000012d', '00000000-0000-0000-0000-000000000065', 'host_fallback', 'Fixture Host', '{web}');
INSERT INTO mp_release.miniapp_host_binding (tenant_id, miniapp_id, host_app_id, state)
SELECT tenant_id, id, '00000000-0000-0000-0000-00000000012d', 'approved' FROM mp_miniapp.miniapp
WHERE app_id IN ('mp_app_fallback', 'fallback_other_org', 'fallback_unlisted',
                 'fallback_category', 'fallback_suspended');
INSERT INTO mp_miniapp.miniapp (tenant_id, org_id, app_id, name)
SELECT '00000000-0000-0000-0000-000000000065'::uuid, '00000000-0000-0000-0000-0000000000c9'::uuid,
       'fallback_weather_' || s.n, 'weather tool ' || s.n
FROM generate_series(1, 23) AS s(n)
UNION ALL
SELECT '00000000-0000-0000-0000-000000000065', '00000000-0000-0000-0000-0000000000c9',
       'fallback_ranked', 'weather';

DO $$
BEGIN
  CREATE ROLE mp_search_fallback_test NOLOGIN;
EXCEPTION WHEN duplicate_object THEN
  NULL;
END $$;
GRANT mp_miniapp_app, mp_release_app TO mp_search_fallback_test;
SET ROLE mp_search_fallback_test;
