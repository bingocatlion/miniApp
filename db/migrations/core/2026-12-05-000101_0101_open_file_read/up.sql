INSERT INTO mp_auth.scope_catalog (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
VALUES ('file.read', '{"zh-CN":"读取小程序文件","en-US":"Read mini-app files"}',
        '{"zh-CN":"读取或下载此小程序有权访问的文件","en-US":"Read or download files available to this mini-app"}',
        true, true)
ON CONFLICT (scope) DO NOTHING;
