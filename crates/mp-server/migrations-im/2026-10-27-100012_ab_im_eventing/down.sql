-- Reverts 2026-10-27-100012_ab_im_eventing.
DROP TABLE IF EXISTS ab_im.inbox_key_cursor, ab_im.domain_inbox, ab_im.relay_lease, ab_im.outbox_delivery, ab_im.domain_outbox;
