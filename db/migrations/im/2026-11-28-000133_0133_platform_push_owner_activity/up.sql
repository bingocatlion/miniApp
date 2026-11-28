-- Resolve only the device-owner tuple needed by endpoint registration recovery.
CREATE FUNCTION mp_im.has_active_platform_push_owner(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint, p_now timestamptz
) RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT nullif(current_setting('ab.tenant_id', true), '')::uuid IS NOT DISTINCT FROM p_tenant
       AND EXISTS (
            SELECT 1
            FROM ab_im.device_ids d
            JOIN mp_auth.device_session s ON s.device_key_id = d.device_key_id
              AND s.tenant_id = p_tenant AND s.revoked_at IS NULL AND s.expires_at > p_now
            JOIN mp_im.user_map u ON u.tenant_id = p_tenant AND u.mp_user_id = s.user_id
              AND u.im_user_id = p_user
            JOIN ab_im.tenant_app_id_mappings m ON m.tenant_id = p_tenant AND m.app_id = p_app
            JOIN LATERAL mp_auth.resolve_device_session(s.token_hash, p_now) live
              ON live.tenant_id = p_tenant AND live.host_app_id = m.ab_app_id
               AND live.device_key_id = d.device_key_id AND live.user_id = u.mp_user_id
               AND live.created_at = s.created_at
            WHERE d.device_id = p_device
        )
       AND NOT EXISTS (
            SELECT 1 FROM mp_saas.tenant_settings ts
            WHERE ts.tenant_id = p_tenant AND (ts.auth_policy -> 'disabled_scopes') ? 'im.session'
        );
$$;
REVOKE ALL ON FUNCTION mp_im.has_active_platform_push_owner(uuid,bigint,bigint,bigint,timestamptz) FROM PUBLIC;
