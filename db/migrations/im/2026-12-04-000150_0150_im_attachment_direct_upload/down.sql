DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM ab_im.im_attachment_objects WHERE direct_upload) THEN
        RAISE EXCEPTION 'cannot roll back attachment direct upload with live direct objects';
    END IF;
END;
$$;

DROP INDEX ab_im.ix_im_attachment_objects_direct_expiry;
ALTER TABLE ab_im.im_attachment_objects
    DROP CONSTRAINT im_attachment_objects_direct_upload_state,
    DROP COLUMN direct_md5,
    DROP COLUMN direct_stage_reclaimed,
    DROP COLUMN direct_upload;
