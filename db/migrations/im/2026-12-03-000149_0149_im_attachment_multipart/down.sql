DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM ab_im.im_attachment_objects WHERE multipart_upload_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'cannot roll back attachment multipart storage with multipart objects';
    END IF;
END;
$$;

DROP TABLE ab_im.im_attachment_parts;
ALTER TABLE ab_im.im_attachment_objects
    DROP CONSTRAINT im_attachment_objects_multipart_state,
    DROP COLUMN multipart_aborted,
    DROP COLUMN multipart_md5,
    DROP COLUMN multipart_upload_id;
