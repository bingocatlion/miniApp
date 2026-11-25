-- Lock the live tenant, host and device in registration order before issuing a launch ticket.
CREATE FUNCTION mp_dist.lock_launch_device(p_tenant_id uuid, p_host_id uuid, p_device_id uuid)
RETURNS text
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    tenant_state text;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '') IS DISTINCT FROM p_tenant_id::text THEN
        RETURN NULL;
    END IF;

    SELECT state INTO tenant_state
      FROM public.tenants
     WHERE id = p_tenant_id AND state IN ('active', 'suspended')
     FOR SHARE;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    PERFORM 1 FROM mp_identity.host_app
     WHERE tenant_id = p_tenant_id AND id = p_host_id AND state = 'active'
     FOR SHARE;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    PERFORM 1 FROM mp_auth.device_key
     WHERE tenant_id = p_tenant_id AND host_app_id = p_host_id AND id = p_device_id
       AND state = 'active'
     FOR SHARE;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    RETURN tenant_state;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_dist.lock_launch_device(uuid, uuid, uuid) FROM PUBLIC;
