-- Queue the auth worker job only for a host suspended in the caller's tenant transaction.
CREATE FUNCTION mp_identity.enqueue_host_suspension(p_tenant_id uuid, p_host_app_id uuid)
RETURNS void LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id THEN
        RAISE EXCEPTION 'host suspension scope mismatch' USING ERRCODE = '42501';
    END IF;
    INSERT INTO mp_auth.revocation_job (tenant_id, reason, scope, created_at)
    SELECT h.tenant_id, 'host_app_suspended', jsonb_build_object('host_app_id', h.id), clock_timestamp()
    FROM mp_identity.host_app h
    WHERE h.tenant_id = p_tenant_id AND h.id = p_host_app_id AND h.state = 'suspended';
    IF NOT FOUND THEN
        RAISE EXCEPTION 'host suspension authority unavailable' USING ERRCODE = '42501';
    END IF;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_identity.enqueue_host_suspension(uuid,uuid) FROM PUBLIC;
