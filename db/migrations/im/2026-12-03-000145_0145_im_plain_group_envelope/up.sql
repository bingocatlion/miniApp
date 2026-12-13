-- Basic groups share canonical envelope storage with DMs and reference the scoped roster.
ALTER TABLE ab_im.im_conversations
    ADD COLUMN chat_id bigint,
    DROP CONSTRAINT im_conversations_kind_check,
    DROP CONSTRAINT im_conversations_user_lo_check,
    DROP CONSTRAINT im_conversations_check,
    DROP CONSTRAINT im_conversations_check2,
    ADD CONSTRAINT im_conversations_canonical_peer_check CHECK (
        (kind = 1 AND chat_id IS NULL AND user_lo > 0 AND user_hi >= user_lo
            AND conversation_id = 'dm:' || user_lo::text || ':' || user_hi::text)
        OR
        (kind = 2 AND chat_id IS NOT NULL AND chat_id > 0 AND user_lo = 0 AND user_hi = 0
            AND policy = 1 AND conversation_id = 'chat:' || chat_id::text)
    ),
    ADD CONSTRAINT im_conversations_chat_scope_fkey
        FOREIGN KEY (tenant_id, app_id, chat_id) REFERENCES ab_im.chats (tenant_id, app_id, id);

-- Membership intervals use the group's PTS, while canonical history pages use conv_seq.
ALTER TABLE ab_im.im_messages
    ADD COLUMN group_pts bigint,
    ADD CONSTRAINT im_messages_group_position_check CHECK (
        (conversation_id LIKE 'dm:%' AND group_pts IS NULL)
        OR
        (conversation_id LIKE 'chat:%' AND group_pts IS NOT NULL AND group_pts > 0)
    );

CREATE UNIQUE INDEX uq_im_messages_group_position
    ON ab_im.im_messages(tenant_id, app_id, conversation_id, group_pts)
    WHERE group_pts IS NOT NULL;
