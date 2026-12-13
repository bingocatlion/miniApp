ALTER TABLE ab_im.im_messages
    ADD COLUMN edited_content bytea,
    ADD COLUMN edit_date_ms bigint NOT NULL DEFAULT 0,
    ADD COLUMN edit_revision integer NOT NULL DEFAULT 0,
    ADD CONSTRAINT im_messages_edit_consistency CHECK (
        (edited_content IS NULL AND edit_date_ms = 0 AND edit_revision = 0)
        OR (edited_content IS NOT NULL AND octet_length(edited_content) BETWEEN 1 AND 65536
            AND edit_date_ms > 0 AND edit_revision > 0 AND as_of_conv_seq > conv_seq)
    );
