-- Canonical v2 DM storage. The migration runner installs tenant RLS and ab_im grants.
CREATE TABLE ab_im.im_conversations (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    conversation_id text NOT NULL,
    kind smallint NOT NULL CHECK (kind = 1),
    user_lo bigint NOT NULL CHECK (user_lo > 0),
    user_hi bigint NOT NULL CHECK (user_hi >= user_lo),
    policy smallint NOT NULL DEFAULT 1 CHECK (policy IN (1, 2)),
    next_conv_seq bigint NOT NULL DEFAULT 1 CHECK (next_conv_seq >= 1),
    top_conv_seq bigint NOT NULL DEFAULT 0 CHECK (top_conv_seq >= 0 AND top_conv_seq < next_conv_seq),
    top_date timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, app_id, conversation_id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id),
    CHECK (conversation_id = 'dm:' || user_lo::text || ':' || user_hi::text)
);
CREATE TRIGGER tg_im_conversations_monotonic BEFORE UPDATE OF next_conv_seq ON ab_im.im_conversations
    FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('next_conv_seq');

CREATE TABLE ab_im.im_messages (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    conversation_id text NOT NULL,
    conv_seq bigint NOT NULL CHECK (conv_seq > 0),
    sender_user_id bigint NOT NULL CHECK (sender_user_id > 0),
    random_id bigint NOT NULL CHECK (random_id <> 0),
    date timestamptz NOT NULL,
    envelope bytea NOT NULL CHECK (octet_length(envelope) <= 1048576),
    PRIMARY KEY (tenant_id, app_id, conversation_id, conv_seq),
    FOREIGN KEY (tenant_id, app_id, conversation_id)
        REFERENCES ab_im.im_conversations (tenant_id, app_id, conversation_id)
);

-- Keep the original receipt independently of the retained PTS window.
CREATE TABLE ab_im.im_envelope_dedup (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    conversation_id text NOT NULL,
    sender_user_id bigint NOT NULL CHECK (sender_user_id > 0),
    random_id bigint NOT NULL CHECK (random_id <> 0),
    conv_seq bigint NOT NULL CHECK (conv_seq > 0),
    date timestamptz NOT NULL,
    pts bigint NOT NULL CHECK (pts > 0),
    payload_sha256 mp_platform.sha256 NOT NULL,
    PRIMARY KEY (tenant_id, app_id, conversation_id, sender_user_id, random_id),
    FOREIGN KEY (tenant_id, app_id, conversation_id)
        REFERENCES ab_im.im_conversations (tenant_id, app_id, conversation_id)
);

CREATE TABLE ab_im.im_dialogs (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL CHECK (user_id > 0),
    conversation_id text NOT NULL,
    read_inbox_max_conv_seq bigint NOT NULL DEFAULT 0 CHECK (read_inbox_max_conv_seq >= 0),
    unread_count bigint NOT NULL DEFAULT 0 CHECK (unread_count >= 0),
    unread_mentions_count bigint NOT NULL DEFAULT 0 CHECK (unread_mentions_count >= 0),
    sort_date timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, app_id, user_id, conversation_id),
    FOREIGN KEY (tenant_id, app_id, conversation_id)
        REFERENCES ab_im.im_conversations (tenant_id, app_id, conversation_id)
);

-- Grant the IM writer only the answer to the scoped recipient check.
CREATE FUNCTION mp_im.plain_dm_allowed(p_tenant uuid, p_app bigint, p_sender bigint, p_peer bigint)
RETURNS boolean LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT EXISTS (
        SELECT 1
        FROM ab_im.tenant_app_id_mappings m
        JOIN mp_im.user_map u ON u.tenant_id = m.tenant_id AND u.im_user_id = p_peer
        JOIN mp_auth.mp_user a ON a.tenant_id = u.tenant_id AND a.id = u.mp_user_id
        WHERE nullif(current_setting('ab.tenant_id', true), '')::uuid = p_tenant
          AND m.tenant_id = p_tenant AND m.app_id = p_app
          AND a.state = 'active' AND a.deleted_at IS NULL
          AND (
              a.host_app_id = m.ab_app_id
              OR EXISTS (
                  SELECT 1 FROM mp_auth.device_key k
                  WHERE k.tenant_id = p_tenant AND k.host_app_id = m.ab_app_id
                    AND k.user_id = a.id AND k.state = 'active'
              )
          )
          AND NOT EXISTS (
              SELECT 1 FROM ab_im.user_blocked_users b
              WHERE b.tenant_id = p_tenant AND b.app_id = p_app
                AND b.owner_user_id = p_peer AND b.blocked_user_id = p_sender
          )
    );
$$;
REVOKE ALL ON FUNCTION mp_im.plain_dm_allowed(uuid,bigint,bigint,bigint) FROM PUBLIC;
