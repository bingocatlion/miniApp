ALTER TABLE ab_im.im_attachment_objects
    ADD COLUMN direct_multipart boolean NOT NULL DEFAULT false;
ALTER TABLE ab_im.im_attachment_objects
    ADD COLUMN direct_multipart_stage_reclaimed boolean NOT NULL DEFAULT false;
ALTER TABLE ab_im.im_attachment_objects ADD COLUMN s3_multipart_upload_id text;
ALTER TABLE ab_im.im_attachment_objects
    ADD CONSTRAINT im_attachment_objects_s3_multipart_state CHECK (
        (NOT direct_multipart AND NOT direct_multipart_stage_reclaimed AND s3_multipart_upload_id IS NULL)
        OR (direct_multipart AND NOT direct_upload AND multipart_upload_id IS NOT NULL
            AND (s3_multipart_upload_id IS NULL OR char_length(s3_multipart_upload_id) BETWEEN 1 AND 2048))
    ) NOT VALID;
