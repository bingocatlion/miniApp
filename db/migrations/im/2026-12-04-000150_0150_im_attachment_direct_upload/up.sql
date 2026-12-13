ALTER TABLE ab_im.im_attachment_objects
    ADD COLUMN direct_upload boolean NOT NULL DEFAULT false,
    ADD COLUMN direct_stage_reclaimed boolean NOT NULL DEFAULT false,
    ADD COLUMN direct_md5 text,
    ADD CONSTRAINT im_attachment_objects_direct_upload_state CHECK (
        (NOT direct_upload AND NOT direct_stage_reclaimed AND direct_md5 IS NULL)
        OR (direct_upload AND upload_request_id IS NOT NULL AND multipart_upload_id IS NULL
            AND (direct_md5 IS NULL OR direct_md5 ~ '^[0-9a-f]{32}$'))
    );

CREATE INDEX ix_im_attachment_objects_direct_expiry
    ON ab_im.im_attachment_objects (tenant_id, app_id, stage_expires_at, id)
    WHERE direct_upload AND NOT direct_stage_reclaimed;
