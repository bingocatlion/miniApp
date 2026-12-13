-- The independent IM host stages scoped objects before a PLAIN envelope can reference them.
CREATE TABLE ab_im.im_attachment_objects (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    id uuid NOT NULL,
    uploader_user_id bigint NOT NULL CHECK (uploader_user_id > 0),
    conversation_id text NOT NULL CHECK (conversation_id ~ '^(dm:[1-9][0-9]{0,18}:[1-9][0-9]{0,18}|chat:[1-9][0-9]{0,18})$'),
    byte_size bigint NOT NULL CHECK (byte_size > 0),
    mime_type text NOT NULL CHECK (length(mime_type) <= 100 AND mime_type ~ '^[a-z0-9][a-z0-9.+-]*/[a-z0-9][a-z0-9.+-]*$'),
    original_name text NOT NULL CHECK (length(original_name) BETWEEN 1 AND 255 AND original_name !~ '[[:cntrl:]/\\]'),
    created_at timestamptz NOT NULL DEFAULT now(),
    stage_expires_at timestamptz NOT NULL CHECK (stage_expires_at > created_at),
    verified_at timestamptz,
    sha256 mp_platform.sha256,
    PRIMARY KEY (tenant_id, app_id, id),
    UNIQUE (tenant_id, app_id, conversation_id, uploader_user_id, id),
    FOREIGN KEY (tenant_id, app_id) REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id),
    CHECK ((verified_at IS NULL AND sha256 IS NULL) OR
           (verified_at IS NOT NULL AND sha256 IS NOT NULL AND verified_at >= created_at AND verified_at < stage_expires_at))
);

ALTER TABLE ab_im.im_messages
    ADD COLUMN attachment_id uuid,
    ADD CONSTRAINT im_messages_attachment_scope_fkey
        FOREIGN KEY (tenant_id, app_id, conversation_id, sender_user_id, attachment_id)
        REFERENCES ab_im.im_attachment_objects (tenant_id, app_id, conversation_id, uploader_user_id, id);

CREATE INDEX ix_im_messages_attachment
    ON ab_im.im_messages (tenant_id, app_id, attachment_id) WHERE attachment_id IS NOT NULL;
CREATE INDEX ix_im_attachment_objects_stage_expiry
    ON ab_im.im_attachment_objects (stage_expires_at);
