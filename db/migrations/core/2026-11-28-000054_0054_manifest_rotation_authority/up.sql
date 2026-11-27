-- Hold the current authority through proof validation and token rotation.
CREATE FUNCTION mp_dist.lock_manifest_rotation_device(
    p_tenant_id uuid, p_host_id uuid, p_device_id uuid
)
RETURNS bytea
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    device_public_key bytea;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '') IS DISTINCT FROM p_tenant_id::text THEN
        RETURN NULL;
    END IF;

    PERFORM 1 FROM public.tenants
     WHERE id = p_tenant_id AND state = 'active'
     FOR SHARE;
    IF NOT FOUND THEN RETURN NULL; END IF;

    PERFORM 1 FROM mp_identity.host_app
     WHERE tenant_id = p_tenant_id AND id = p_host_id AND state = 'active'
     FOR SHARE;
    IF NOT FOUND THEN RETURN NULL; END IF;

    SELECT public_key INTO device_public_key FROM mp_auth.device_key
     WHERE tenant_id = p_tenant_id AND host_app_id = p_host_id AND id = p_device_id
       AND state = 'active'
     FOR NO KEY UPDATE;
    RETURN device_public_key;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_dist.lock_manifest_rotation_device(uuid, uuid, uuid) FROM PUBLIC;
