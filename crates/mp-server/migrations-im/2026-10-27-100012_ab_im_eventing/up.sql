-- S4-C16 (P2-IM, 2026-10-27): ADR-0006 eventing tables for IM (domain_outbox, outbox_delivery, relay_lease,
-- domain_inbox, inbox_key_cursor). IM writes domain_outbox in the same transaction as the IM change
-- (DieselMessageRepository::create_idempotent writes im.message.accepted with the message row).
SELECT ab_platform.install_eventing('ab_im', 'im');
