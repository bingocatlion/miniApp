-- Restores the target-scoped constraint; fails if rows of different senders share a target message id.
ALTER TABLE ab_im.im_send_dedup DROP CONSTRAINT uq_im_send_dedup__sender_target_message;
ALTER TABLE ab_im.im_send_dedup
  ADD CONSTRAINT uq_im_send_dedup__target_message UNIQUE (app_id, target_type, target_id, protocol_message_id);
