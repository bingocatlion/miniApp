-- Holds the active device binding until the caller finishes the mailbox write.
CREATE FUNCTION mp_im.authorize_mailbox_sender(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint
) RETURNS boolean
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT mp_im.peer_scope_is_enabled(p_tenant, p_app) AND EXISTS (
        SELECT FROM mp_im.peer_certificate_binding(p_tenant, p_app, p_account, p_device) AS binding
        JOIN mp_auth.mp_user u ON u.id = binding.user_id AND u.tenant_id = p_tenant AND u.state = 'active'
        JOIN mp_auth.device_key k ON k.id = binding.device_key_id AND k.tenant_id = p_tenant
                                AND k.host_app_id = binding.host_app_id AND k.user_id = u.id
        WHERE k.state = 'active'
        FOR SHARE OF k
    );
$$;
REVOKE EXECUTE ON FUNCTION mp_im.authorize_mailbox_sender(uuid, bigint, bigint, bigint) FROM PUBLIC;
