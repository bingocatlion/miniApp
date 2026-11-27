-- Permit an authenticated renewal only within the same device and OAuth client.
CREATE FUNCTION mp_im.can_rotate_wire2_user_session(
    p_tenant uuid, p_app bigint, p_user bigint, p_device bigint,
    p_old_access uuid, p_old_device uuid, p_new_access uuid, p_new_device uuid,
    p_now timestamptz
) RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH previous AS MATERIALIZED (
        SELECT authority.host_app_id, authority.device_key_id, a.client_id
        FROM mp_im.read_platform_wire2_user_session(
            p_tenant, p_old_access, p_old_device, p_app, p_user, p_device, p_now
        ) authority
        JOIN mp_auth.access_token a ON a.tenant_id = p_tenant AND a.im_session_id = p_old_access
    ), replacement AS MATERIALIZED (
        SELECT authority.host_app_id, authority.device_key_id, a.client_id
        FROM mp_im.read_platform_wire2_user_session(
            p_tenant, p_new_access, p_new_device, p_app, p_user, p_device, p_now
        ) authority
        JOIN mp_auth.access_token a ON a.tenant_id = p_tenant AND a.im_session_id = p_new_access
    )
    SELECT nullif(current_setting('ab.tenant_id', true), '')::uuid IS NOT DISTINCT FROM p_tenant
       AND (SELECT count(*) FROM previous) = 1
       AND (SELECT count(*) FROM replacement) = 1
       AND EXISTS (
          SELECT 1 FROM previous p
          JOIN replacement r USING (host_app_id, device_key_id, client_id)
       );
$$;
REVOKE ALL ON FUNCTION mp_im.can_rotate_wire2_user_session(
    uuid,bigint,bigint,bigint,uuid,uuid,uuid,uuid,timestamptz
) FROM PUBLIC;
