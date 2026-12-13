ALTER TABLE ab_im.im_messages
    DROP CONSTRAINT im_messages_edit_consistency,
    DROP COLUMN edit_revision,
    DROP COLUMN edit_date_ms,
    DROP COLUMN edited_content;
