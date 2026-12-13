-- PLAIN reaction state is independent of edit revisions and remains versioned after the last removal.
ALTER TABLE ab_im.im_messages ADD COLUMN reaction_as_of_conv_seq bigint NOT NULL DEFAULT 0
    CHECK (reaction_as_of_conv_seq = 0 OR reaction_as_of_conv_seq > conv_seq);

CREATE TABLE ab_im.im_message_reactions (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    conversation_id text NOT NULL,
    conv_seq bigint NOT NULL CHECK (conv_seq > 0),
    user_id bigint NOT NULL CHECK (user_id > 0),
    emoji text NOT NULL CHECK (emoji IN ('👍', '❤️', '😂', '😮', '😢', '🔥', '🎉')),
    applied_conv_seq bigint NOT NULL CHECK (applied_conv_seq > conv_seq),
    PRIMARY KEY (tenant_id, app_id, conversation_id, conv_seq, emoji, user_id),
    FOREIGN KEY (tenant_id, app_id, conversation_id, conv_seq)
        REFERENCES ab_im.im_messages (tenant_id, app_id, conversation_id, conv_seq) ON DELETE CASCADE
);
