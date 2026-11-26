-- Detached v2 cache entries that can be resumed across protocol nodes.
CREATE TABLE ab_im.wire2_resume_sessions (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    app_ref text NOT NULL,
    static_key_hash bytea NOT NULL CHECK (octet_length(static_key_hash) = 32),
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    user_id bigint NOT NULL CHECK (user_id > 0),
    device_id bigint NOT NULL CHECK (device_id > 0),
    protocol_session_id bigint NOT NULL CHECK (protocol_session_id > 0),
    auth_session_id uuid NOT NULL,
    account_ref text NOT NULL,
    session_expires_at_us bigint NOT NULL,
    gate smallint NOT NULL CHECK (gate IN (0, 1, 2)),
    push_state bytea NOT NULL,
    expires_at timestamptz NOT NULL,
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id)
);
CREATE INDEX ix_wire2_resume_sessions_expiry ON ab_im.wire2_resume_sessions (expires_at);

-- The handshake has no trusted tenant context yet. The exact binding is required in the DELETE itself.
CREATE FUNCTION ab_im.take_wire2_resume(
    p_token_hash bytea, p_app_ref text, p_static_key_hash bytea
)
RETURNS TABLE (
    tenant_id uuid, app_id bigint, user_id bigint, device_id bigint, protocol_session_id bigint,
    auth_session_id uuid, account_ref text, session_expires_at_us bigint, gate smallint,
    push_state bytea, expired boolean
)
LANGUAGE sql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    DELETE FROM ab_im.wire2_resume_sessions AS r
    WHERE r.token_hash = p_token_hash AND r.app_ref = p_app_ref
      AND r.static_key_hash = p_static_key_hash
    RETURNING r.tenant_id, r.app_id, r.user_id, r.device_id, r.protocol_session_id,
        r.auth_session_id, r.account_ref, r.session_expires_at_us, r.gate, r.push_state,
        r.expires_at <= clock_timestamp();
$$;

-- A node can prune expired entries only, in bounded batches that skip concurrent claims.
CREATE FUNCTION ab_im.purge_expired_wire2_resumes() RETURNS boolean
LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path = pg_catalog AS $$
    WITH victims AS (
        SELECT r.token_hash FROM ab_im.wire2_resume_sessions AS r
        WHERE r.expires_at <= statement_timestamp()
        ORDER BY r.expires_at, r.token_hash
        LIMIT 500
        FOR UPDATE SKIP LOCKED
    ), removed AS (
        DELETE FROM ab_im.wire2_resume_sessions AS r USING victims AS v
        WHERE r.token_hash = v.token_hash
        RETURNING 1
    )
    SELECT count(*) = 500 FROM removed;
$$;

REVOKE EXECUTE ON FUNCTION ab_im.take_wire2_resume(bytea, text, bytea),
    ab_im.purge_expired_wire2_resumes() FROM PUBLIC;
