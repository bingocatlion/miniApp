-- Preserve the upload owner's scoped foreign key and record authorized forwards separately.
ALTER TABLE ab_im.im_messages
    ADD COLUMN forwarded_attachment_id uuid,
    ADD CONSTRAINT im_messages_attachment_role_check CHECK (attachment_id IS NULL OR forwarded_attachment_id IS NULL),
    ADD CONSTRAINT im_messages_forwarded_attachment_fkey
        FOREIGN KEY (tenant_id, app_id, forwarded_attachment_id)
        REFERENCES ab_im.im_attachment_objects (tenant_id, app_id, id);

CREATE INDEX ix_im_messages_forwarded_attachment
    ON ab_im.im_messages (tenant_id, app_id, forwarded_attachment_id)
    WHERE forwarded_attachment_id IS NOT NULL;
