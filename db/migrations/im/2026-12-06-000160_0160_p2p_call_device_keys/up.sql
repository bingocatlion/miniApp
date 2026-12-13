-- A device key remains addressable by its signed revision independently of the peer lease.
CREATE TABLE ab_im.p2p_call_device_keys (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    account_id bigint NOT NULL CHECK (account_id > 0),
    device_id bigint NOT NULL CHECK (device_id > 0),
    device_key_id uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    expires_at bigint NOT NULL CHECK (expires_at > 0),
    public_key bytea NOT NULL CHECK (octet_length(public_key) = 32),
    signature bytea NOT NULL CHECK (octet_length(signature) = 64),
    certificate text NOT NULL CHECK (octet_length(certificate) BETWEEN 1 AND 2048),
    PRIMARY KEY (tenant_id, app_id, account_id, device_id, revision),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);

-- The gateway verifies the certificate and signature before calling this function.
CREATE FUNCTION mp_im.publish_call_device_key(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint, p_device_key uuid,
    p_revision bigint, p_expires_at bigint, p_public_key bytea, p_signature bytea,
    p_certificate text, p_now timestamptz
) RETURNS text
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    latest ab_im.p2p_call_device_keys%ROWTYPE;
BEGIN
    IF p_revision <= 0 OR p_expires_at <= floor(extract(epoch FROM p_now))
       OR octet_length(p_public_key) <> 32 OR octet_length(p_signature) <> 64
       OR octet_length(p_certificate) NOT BETWEEN 1 AND 2048
       OR NOT mp_im.peer_scope_is_enabled(p_tenant, p_app) THEN
        RETURN 'denied';
    END IF;

    -- Serialize even the first publish for this scope. Recheck the device after any lock wait.
    PERFORM pg_advisory_xact_lock(hashtextextended(
        format('mp_im.call_device_key:%s/%s/%s/%s', p_tenant, p_app, p_account, p_device), 0));
    IF NOT EXISTS (
        SELECT FROM mp_im.peer_certificate_binding(p_tenant, p_app, p_account, p_device) AS binding
        WHERE binding.device_key_id = p_device_key
    ) OR NOT mp_im.peer_scope_is_enabled(p_tenant, p_app) THEN
        RETURN 'denied';
    END IF;

    SELECT * INTO latest FROM ab_im.p2p_call_device_keys AS k
    WHERE (k.tenant_id, k.app_id, k.account_id, k.device_id) = (p_tenant, p_app, p_account, p_device)
    ORDER BY k.revision DESC LIMIT 1;
    IF p_revision = latest.revision THEN
        IF (latest.device_key_id, latest.expires_at, latest.public_key, latest.signature)
           = (p_device_key, p_expires_at, p_public_key, p_signature) THEN
            RETURN 'replayed';
        END IF;
        RETURN 'conflict';
    END IF;
    IF p_revision - 1 <> coalesce(latest.revision, 0) THEN
        RETURN 'conflict';
    END IF;

    INSERT INTO ab_im.p2p_call_device_keys
        (tenant_id, app_id, account_id, device_id, device_key_id, revision, expires_at, public_key, signature, certificate)
    VALUES (p_tenant, p_app, p_account, p_device, p_device_key, p_revision, p_expires_at, p_public_key, p_signature, p_certificate);
    RETURN 'published';
END;
$$;

-- Absent revision means current only. Select the revision before checking expiry to prevent fallback.
CREATE FUNCTION mp_im.read_call_device_key(
    p_tenant uuid, p_app bigint, p_account bigint, p_device bigint, p_revision bigint, p_now timestamptz
) RETURNS TABLE (revision bigint, expires_at bigint, public_key bytea, signature bytea, certificate text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT selected.revision, selected.expires_at, selected.public_key, selected.signature, selected.certificate
    FROM (
        SELECT k.revision, k.expires_at, k.public_key, k.signature, k.certificate, k.device_key_id
        FROM ab_im.p2p_call_device_keys AS k
        WHERE (k.tenant_id, k.app_id, k.account_id, k.device_id) = (p_tenant, p_app, p_account, p_device)
          AND (p_revision IS NULL OR k.revision = p_revision)
        ORDER BY k.revision DESC LIMIT 1
    ) AS selected
    WHERE selected.expires_at > floor(extract(epoch FROM p_now))
      AND mp_im.peer_scope_is_enabled(p_tenant, p_app)
      AND EXISTS (
          SELECT FROM mp_im.peer_certificate_binding(p_tenant, p_app, p_account, p_device) AS binding
          WHERE binding.device_key_id = selected.device_key_id
      );
$$;

REVOKE EXECUTE ON FUNCTION
    mp_im.publish_call_device_key(uuid,bigint,bigint,bigint,uuid,bigint,bigint,bytea,bytea,text,timestamptz),
    mp_im.read_call_device_key(uuid,bigint,bigint,bigint,bigint,timestamptz)
    FROM PUBLIC;
