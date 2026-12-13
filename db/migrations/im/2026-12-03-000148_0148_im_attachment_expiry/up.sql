-- Preserve old proxy upload retries while giving new reservations independent object IDs.
ALTER TABLE ab_im.im_attachment_objects ADD COLUMN upload_request_id uuid;
UPDATE ab_im.im_attachment_objects
SET upload_request_id = id
WHERE expected_sha256 IS NOT NULL;

ALTER TABLE ab_im.im_attachment_objects ADD CONSTRAINT im_attachment_objects_upload_request
    CHECK ((upload_request_id IS NULL) = (expected_sha256 IS NULL));

CREATE UNIQUE INDEX ux_im_attachment_objects_upload_request
    ON ab_im.im_attachment_objects (tenant_id, app_id, upload_request_id)
    WHERE upload_request_id IS NOT NULL;
CREATE INDEX ix_im_attachment_objects_proxy_expiry
    ON ab_im.im_attachment_objects (tenant_id, app_id, stage_expires_at, id)
    WHERE upload_request_id IS NOT NULL;
