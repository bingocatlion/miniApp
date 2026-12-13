DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM ab_im.im_attachment_objects
        WHERE expected_sha256 IS NOT NULL AND verified_at IS NULL
    ) THEN
        RAISE EXCEPTION 'pending attachment uploads require the immutable upload intent';
    END IF;
END
$$;

ALTER TABLE ab_im.im_attachment_objects
    DROP COLUMN expected_sha256;
