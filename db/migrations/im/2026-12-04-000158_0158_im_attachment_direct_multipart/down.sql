DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM ab_im.im_attachment_objects WHERE direct_multipart) THEN
        RAISE EXCEPTION 'cannot roll back attachment direct multipart with catalog objects';
    END IF;
END;
$$;

ALTER TABLE ab_im.im_attachment_objects
    DROP CONSTRAINT im_attachment_objects_s3_multipart_state,
    DROP COLUMN s3_multipart_upload_id,
    DROP COLUMN direct_multipart_stage_reclaimed,
    DROP COLUMN direct_multipart;
