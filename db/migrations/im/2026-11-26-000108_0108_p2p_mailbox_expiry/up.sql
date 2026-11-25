-- The app-scoped index starts with app_id. The worker sweeps across apps by expiry.
CREATE INDEX idx_p2p_mailbox_global_expiry ON ab_im.p2p_mailbox_items (expires_at);
