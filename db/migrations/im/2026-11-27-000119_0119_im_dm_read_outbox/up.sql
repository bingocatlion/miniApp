ALTER TABLE ab_im.im_dialogs
    ADD COLUMN read_outbox_max_conv_seq bigint NOT NULL DEFAULT 0
    CHECK (read_outbox_max_conv_seq >= 0);

-- Keep the outbox positions already returned by canonical dialog snapshots.
UPDATE ab_im.im_dialogs AS dialog
SET read_outbox_max_conv_seq = peer.read_inbox_max_conv_seq
FROM ab_im.im_conversations AS conversation, ab_im.im_dialogs AS peer
WHERE (conversation.tenant_id, conversation.app_id, conversation.conversation_id)
    = (dialog.tenant_id, dialog.app_id, dialog.conversation_id)
  AND (peer.tenant_id, peer.app_id, peer.conversation_id)
    = (dialog.tenant_id, dialog.app_id, dialog.conversation_id)
  AND peer.user_id = CASE WHEN dialog.user_id = conversation.user_lo
                        THEN conversation.user_hi ELSE conversation.user_lo END
  AND peer.read_inbox_max_conv_seq > 0;
