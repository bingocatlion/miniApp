DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM ab_im.im_attachment_objects WHERE upload_request_id <> id
    ) THEN
        RAISE EXCEPTION 'cannot roll back attachment expiry with independent upload request IDs';
    END IF;
END;
$$;

DROP INDEX ab_im.ix_im_attachment_objects_proxy_expiry;
DROP INDEX ab_im.ux_im_attachment_objects_upload_request;
ALTER TABLE ab_im.im_attachment_objects
    DROP CONSTRAINT im_attachment_objects_upload_request,
    DROP COLUMN upload_request_id;
