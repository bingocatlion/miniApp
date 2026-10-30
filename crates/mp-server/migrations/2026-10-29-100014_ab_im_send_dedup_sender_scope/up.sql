-- AB-H-24 (2026-10-29): the legacy send path numbers a message with the SENDER's pts (`protocol_message_id`), and
-- `target_id` is the recipient user or the chat. Two senders whose pts are equal therefore produced the same
-- (app, target, protocol_message_id), and uq_im_send_dedup__target_message rejected the second message with
-- REQUEST_CONFLICT. The id is unique per sender, so the constraint includes the sender.
-- The design DDL (detailed-design/db 0003_im) keeps its constraint: there protocol_message_id is conversation-scoped
-- (AB-P1-05); see detailed-design/db/im-alignment.md.
ALTER TABLE ab_im.im_send_dedup DROP CONSTRAINT uq_im_send_dedup__target_message;
ALTER TABLE ab_im.im_send_dedup
  ADD CONSTRAINT uq_im_send_dedup__sender_target_message
  UNIQUE (app_id, sender_protocol_user_id, target_type, target_id, protocol_message_id);
