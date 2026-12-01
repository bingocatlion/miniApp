CREATE TABLE ab_im.dialog_unread_marks (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL CHECK (app_id > 0),
    owner_user_id bigint NOT NULL CHECK (owner_user_id > 0),
    mark_key varchar(64) NOT NULL,
    unread boolean NOT NULL,
    PRIMARY KEY (tenant_id, app_id, owner_user_id, mark_key),
    FOREIGN KEY (tenant_id, app_id)
        REFERENCES ab_im.tenant_app_id_mappings (tenant_id, app_id) ON DELETE CASCADE
);
