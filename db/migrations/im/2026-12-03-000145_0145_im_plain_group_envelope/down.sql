-- Revalidate the DM-only schema before removing any group position data.
ALTER TABLE ab_im.im_conversations
    ADD CONSTRAINT im_conversations_kind_check CHECK (kind = 1),
    ADD CONSTRAINT im_conversations_user_lo_check CHECK (user_lo > 0),
    ADD CONSTRAINT im_conversations_check CHECK (user_hi >= user_lo),
    ADD CONSTRAINT im_conversations_check2
        CHECK (conversation_id = 'dm:' || user_lo::text || ':' || user_hi::text);

DROP INDEX ab_im.uq_im_messages_group_position;
ALTER TABLE ab_im.im_messages
    DROP CONSTRAINT im_messages_group_position_check,
    DROP COLUMN group_pts;

ALTER TABLE ab_im.im_conversations
    DROP CONSTRAINT im_conversations_chat_scope_fkey,
    DROP CONSTRAINT im_conversations_canonical_peer_check,
    DROP COLUMN chat_id;
