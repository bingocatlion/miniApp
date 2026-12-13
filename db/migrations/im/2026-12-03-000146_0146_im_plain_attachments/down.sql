DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM ab_im.im_attachment_objects) THEN
        RAISE EXCEPTION 'attachment storage must be retained while staged or referenced objects exist';
    END IF;
END
$$;

DROP INDEX ab_im.ix_im_messages_attachment;
ALTER TABLE ab_im.im_messages DROP COLUMN attachment_id;
DROP TABLE ab_im.im_attachment_objects;
