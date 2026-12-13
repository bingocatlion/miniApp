-- A successful native device binding establishes durable app membership; logout only unbinds a device.
CREATE TABLE mp_auth.native_user_host (
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES mp_auth.mp_user(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, host_app_id, user_id)
);

CREATE FUNCTION mp_auth.remember_native_user_host() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.user_id IS NOT NULL AND NEW.state = 'active' THEN
        INSERT INTO mp_auth.native_user_host(tenant_id,host_app_id,user_id)
        SELECT u.tenant_id,h.id,u.id
        FROM mp_auth.mp_user u
        JOIN mp_identity.host_app h ON h.tenant_id=u.tenant_id AND h.id=NEW.host_app_id
        WHERE u.id=NEW.user_id AND u.tenant_id=NEW.tenant_id AND u.source='native'
        ON CONFLICT DO NOTHING;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION mp_auth.remember_native_user_host() FROM PUBLIC;
CREATE TRIGGER remember_native_user_host AFTER INSERT OR UPDATE OF user_id, state ON mp_auth.device_key
FOR EACH ROW EXECUTE FUNCTION mp_auth.remember_native_user_host();

-- Preserve proven historical native associations before a device is rebound or session partitions expire.
INSERT INTO mp_auth.native_user_host(tenant_id,host_app_id,user_id)
SELECT u.tenant_id,h.id,u.id
FROM mp_auth.device_key k
JOIN mp_auth.mp_user u ON u.id=k.user_id AND u.tenant_id=k.tenant_id AND u.source='native'
JOIN mp_identity.host_app h ON h.id=k.host_app_id AND h.tenant_id=k.tenant_id
UNION
SELECT u.tenant_id,h.id,u.id
FROM mp_auth.device_session s
JOIN mp_auth.device_key k ON k.id=s.device_key_id AND k.tenant_id=s.tenant_id
JOIN mp_auth.mp_user u ON u.id=s.user_id AND u.tenant_id=s.tenant_id AND u.source='native'
JOIN mp_identity.host_app h ON h.id=k.host_app_id AND h.tenant_id=s.tenant_id
ON CONFLICT DO NOTHING;
COMMENT ON TABLE mp_auth.native_user_host IS 'Durable native subject membership established by authenticated device bindings; device logout does not delete it.';
