ALTER TABLE ab_im.im_messages
    ADD COLUMN retracted_at_conv_seq bigint NOT NULL DEFAULT 0,
    ADD CONSTRAINT im_messages_retraction_consistency CHECK (
        retracted_at_conv_seq = 0 OR (
            retracted_at_conv_seq > conv_seq AND edited_content IS NULL
            AND attachment_id IS NULL AND forwarded_attachment_id IS NULL
            AND reply_count = 0 AND as_of_conv_seq = 0
        )
    );
