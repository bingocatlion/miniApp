-- The P2P registration subject comes from existing trusted IM mappings.
CREATE FUNCTION mp_im.peer_certificate_binding(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint
) RETURNS TABLE (host_app_id uuid, user_id uuid, device_key_id uuid)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT m.ab_app_id, u.mp_user_id, d.device_key_id
    FROM ab_im.tenant_app_id_mappings m
    JOIN mp_im.user_map u ON u.tenant_id = m.tenant_id AND u.im_user_id = p_account
    JOIN ab_im.device_ids d ON d.device_id = p_device
    JOIN mp_auth.device_key k ON k.id = d.device_key_id AND k.tenant_id = m.tenant_id
                            AND k.user_id = u.mp_user_id AND k.host_app_id = m.ab_app_id
    WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
      AND m.tenant_id = p_tenant AND m.app_id = p_app;
$$;
REVOKE EXECUTE ON FUNCTION mp_im.peer_certificate_binding(uuid, bigint, bigint, bigint) FROM PUBLIC;
