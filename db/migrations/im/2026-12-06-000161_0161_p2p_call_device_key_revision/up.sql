-- Keep the publication sequence after the current proof expires. The gateway limits this lookup to the requesting device.
CREATE FUNCTION mp_im.read_own_call_key_revision(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint
) RETURNS bigint
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT CASE WHEN mp_im.peer_scope_is_enabled(p_tenant, p_app) AND EXISTS (
        SELECT FROM mp_im.peer_certificate_binding(p_tenant, p_app, p_account, p_device)
    ) THEN coalesce((
        SELECT k.revision FROM ab_im.p2p_call_device_keys AS k
        WHERE (k.tenant_id, k.app_id, k.account_id, k.device_id) = (p_tenant, p_app, p_account, p_device)
        ORDER BY k.revision DESC LIMIT 1
    ), 0) END;
$$;
REVOKE EXECUTE ON FUNCTION mp_im.read_own_call_key_revision(uuid,bigint,bigint,bigint) FROM PUBLIC;
