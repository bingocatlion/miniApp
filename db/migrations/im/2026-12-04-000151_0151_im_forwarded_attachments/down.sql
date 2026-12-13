DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM ab_im.im_messages WHERE forwarded_attachment_id IS NOT NULL) THEN
        RAISE EXCEPTION 'IM forwarded attachments still reference the 0151 schema';
    END IF;
END $$;

ALTER TABLE ab_im.im_messages DROP COLUMN forwarded_attachment_id;
