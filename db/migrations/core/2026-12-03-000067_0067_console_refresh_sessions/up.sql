CREATE TABLE mp_identity.console_session (
    tenant_id uuid NOT NULL REFERENCES public.tenants(id),
    id uuid NOT NULL,
    user_id bigint NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    audience text NOT NULL CHECK (audience IN ('mp-dev', 'mp-tenant', 'mp-ops')),
    mfa boolean NOT NULL,
    created_at timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    PRIMARY KEY (tenant_id, id),
    CHECK ((audience = 'mp-ops') = (tenant_id = '00000000-0000-0000-0000-000000000000')),
    CHECK (created_at <= last_seen_at AND last_seen_at < expires_at)
);

CREATE INDEX ix_console_session_user ON mp_identity.console_session (user_id, tenant_id, audience);

CREATE TABLE mp_identity.console_refresh_token (
    token_hash mp_platform.sha256 PRIMARY KEY,
    tenant_id uuid NOT NULL,
    session_id uuid NOT NULL,
    consumed_at timestamptz,
    FOREIGN KEY (tenant_id, session_id) REFERENCES mp_identity.console_session(tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX ix_console_refresh_session ON mp_identity.console_refresh_token (tenant_id, session_id);
CREATE UNIQUE INDEX ux_console_refresh_current ON mp_identity.console_refresh_token (tenant_id, session_id)
    WHERE consumed_at IS NULL;

-- Resolve exactly one opaque digest before the tenant transaction can be established.
CREATE FUNCTION mp_identity.locate_console_refresh(p_hash bytea, p_audience text)
RETURNS TABLE (tenant_id uuid, session_id uuid)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT token.tenant_id, token.session_id
    FROM mp_identity.console_refresh_token token
    JOIN mp_identity.console_session session
      ON session.tenant_id = token.tenant_id AND session.id = token.session_id
    WHERE token.token_hash = p_hash AND session.audience = p_audience;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.locate_console_refresh(bytea, text) FROM PUBLIC;
