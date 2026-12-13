ALTER TABLE ab_im.chat_participants
    ADD COLUMN pinned_order integer CHECK (pinned_order > 0);

CREATE UNIQUE INDEX uq_chat_participants_owner_pinned_order
    ON ab_im.chat_participants (tenant_id, app_id, user_id, pinned_order)
    WHERE pinned_order IS NOT NULL;
