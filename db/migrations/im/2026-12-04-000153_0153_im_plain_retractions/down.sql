-- Withdrawn bodies have already been scrubbed. Their safe placeholders remain on downgrade.
ALTER TABLE ab_im.im_messages
    DROP CONSTRAINT im_messages_retraction_consistency,
    DROP COLUMN retracted_at_conv_seq;
