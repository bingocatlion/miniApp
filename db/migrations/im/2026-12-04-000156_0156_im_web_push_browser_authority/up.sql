-- Resolve the browser's existing Device credential without granting access to Auth tables.
CREATE FUNCTION mp_im.read_web_push_browser(p_tenant uuid, p_app bigint, p_digest bytea)
RETURNS TABLE (user_id bigint, device_id bigint, auth_session_id uuid, subscription_version uuid, enabled boolean)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH live AS MATERIALIZED (
        SELECT * FROM mp_auth.resolve_device_session(p_digest, statement_timestamp())
        WHERE p_tenant = nullif(current_setting('ab.tenant_id', true), '')::uuid
    )
    SELECT u.im_user_id, d.device_id, session.im_session_id, s.subscription_version,
           s.sealed_subscription IS NOT NULL
    FROM live l
    JOIN mp_auth.device_session session ON session.tenant_id = p_tenant AND session.token_hash = p_digest
      AND session.created_at = l.created_at AND session.device_key_id = l.device_key_id
      AND session.user_id = l.user_id AND session.im_session_id IS NOT NULL
    JOIN mp_auth.device_key k ON k.id = l.device_key_id AND k.platform = 'web'
    JOIN mp_im.user_map u ON u.tenant_id = p_tenant AND u.mp_user_id = l.user_id
    JOIN ab_im.device_ids d ON d.device_key_id = l.device_key_id
    LEFT JOIN ab_im.web_push_subscriptions s ON s.tenant_id = p_tenant AND s.app_id = p_app
      AND s.user_id = u.im_user_id AND s.device_id = d.device_id AND s.auth_session_id = session.im_session_id
    WHERE l.tenant_id = p_tenant AND (SELECT count(*) FROM live) = 1
      AND EXISTS (SELECT 1 FROM mp_im.read_platform_wire2_device_session(
          p_tenant, session.im_session_id, p_app, u.im_user_id, d.device_id, statement_timestamp()));
$$;
REVOKE EXECUTE ON FUNCTION mp_im.read_web_push_browser(uuid,bigint,bytea) FROM PUBLIC;
