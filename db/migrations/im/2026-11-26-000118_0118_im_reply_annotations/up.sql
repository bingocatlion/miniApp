ALTER TABLE ab_im.im_messages
    ADD COLUMN reply_count integer NOT NULL DEFAULT 0 CHECK (reply_count >= 0),
    ADD COLUMN as_of_conv_seq bigint NOT NULL DEFAULT 0
        CHECK (as_of_conv_seq = 0 OR as_of_conv_seq > conv_seq),
    ADD CONSTRAINT im_messages_reply_count_position_check
        CHECK (reply_count = 0 OR as_of_conv_seq > 0);
