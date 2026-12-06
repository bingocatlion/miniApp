CREATE TABLE ab_im.im_offline_push_intents (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    user_id bigint NOT NULL CHECK (user_id > 0),
    pts bigint NOT NULL CHECK (pts > 0),
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    claim_id uuid,
    PRIMARY KEY (tenant_id, app_id, user_id, pts),
    FOREIGN KEY (tenant_id, app_id)
        REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id) ON DELETE CASCADE
);

CREATE INDEX im_offline_push_intents_due
    ON ab_im.im_offline_push_intents (tenant_id, app_id, next_attempt_at, user_id, pts);
