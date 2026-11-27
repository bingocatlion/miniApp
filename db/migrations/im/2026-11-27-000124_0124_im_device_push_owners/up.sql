-- Lists active account IDs on a device only after proving the requesting authorization.
CREATE INDEX idx_auth_refresh_sessions_active_device
    ON public.auth_refresh_sessions (tenant_id, app_id, device_id, user_id)
    WHERE revoked_at IS NULL;

CREATE FUNCTION mp_im.read_device_push_owners(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint, p_session bigint, p_auth uuid
)
RETURNS TABLE (user_id bigint)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT DISTINCT active.user_id
    FROM public.auth_refresh_sessions AS active
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
      AND p_app > 0 AND p_user > 0 AND p_device > 0 AND p_session > 0
      AND EXISTS (SELECT 1 FROM ab_im.tenant_app_id_mappings AS m
                  WHERE m.tenant_id = p_tenant AND m.app_id = p_app)
      AND EXISTS (SELECT 1 FROM public.auth_refresh_sessions AS current_login
                  WHERE current_login.tenant_id = p_tenant AND current_login.app_id = p_app
                    AND current_login.user_id = p_user AND current_login.device_id = p_device
                    AND current_login.protocol_session_id = p_session AND current_login.auth_session_id = p_auth
                    AND current_login.revoked_at IS NULL AND current_login.expires_at > now())
      AND active.tenant_id = p_tenant AND active.app_id = p_app
      AND active.device_id = p_device AND active.user_id > 0
      AND active.revoked_at IS NULL AND active.expires_at > now()
    ORDER BY active.user_id;
$$;
REVOKE ALL ON FUNCTION mp_im.read_device_push_owners(uuid,bigint,bigint,bigint,bigint,uuid) FROM PUBLIC;
