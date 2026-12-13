-- A retry must match the bytes reserved before the object write.
ALTER TABLE ab_im.im_attachment_objects
    ADD COLUMN expected_sha256 mp_platform.sha256,
    ADD CONSTRAINT im_attachment_objects_sha256_expected
        CHECK (expected_sha256 IS NULL OR sha256 IS NULL OR sha256 = expected_sha256);
