ALTER TABLE ab_im.im_attachment_objects
    ADD COLUMN multipart_upload_id uuid,
    ADD COLUMN multipart_md5 text,
    ADD COLUMN multipart_aborted boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT im_attachment_objects_multipart_state CHECK (
        (multipart_upload_id IS NULL AND multipart_md5 IS NULL AND NOT multipart_aborted)
        OR (multipart_upload_id IS NOT NULL AND upload_request_id IS NOT NULL
            AND (multipart_md5 IS NULL OR multipart_md5 ~ '^[0-9a-f]{32}$')
            AND (NOT multipart_aborted OR verified_at IS NULL))
    );

CREATE TABLE ab_im.im_attachment_parts (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    attachment_id uuid NOT NULL,
    part_number integer NOT NULL CHECK (part_number BETWEEN 1 AND 128),
    byte_size integer NOT NULL CHECK (byte_size BETWEEN 1 AND 262144),
    sha256 mp_platform.sha256 NOT NULL,
    part_data bytea CHECK (octet_length(part_data) = byte_size),
    PRIMARY KEY (tenant_id, app_id, attachment_id, part_number),
    FOREIGN KEY (tenant_id, app_id, attachment_id)
        REFERENCES ab_im.im_attachment_objects (tenant_id, app_id, id) ON DELETE CASCADE
);
