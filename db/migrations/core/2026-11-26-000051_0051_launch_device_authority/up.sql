-- Exposes only a verified device's rollout hash to the distribution domain.
CREATE FUNCTION mp_dist.read_launch_device_hash(p_tenant_id uuid, p_host_id uuid, p_device_id uuid)
RETURNS bytea
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT device.device_hash::bytea
      FROM mp_auth.device_key AS device
      JOIN mp_identity.host_app AS host
        ON host.id = device.host_app_id AND host.tenant_id = device.tenant_id
     WHERE device.tenant_id = p_tenant_id
       AND device.tenant_id::text = nullif(current_setting('ab.tenant_id', true), '')
       AND device.host_app_id = p_host_id AND device.id = p_device_id
       AND device.state = 'active' AND host.state = 'active';
$$;
REVOKE EXECUTE ON FUNCTION mp_dist.read_launch_device_hash(uuid, uuid, uuid) FROM PUBLIC;
