-- S4-C11 (P2-IM, 2026-10-27): drop the legacy UakWeb `messages`/`message_deliveries` tables (never mirrored into
-- ab_im). Message analytics count ab_im.protocol_messages (api/admin_impl/admin_analytics.rs).
DROP TABLE IF EXISTS public.message_deliveries;
DROP TABLE IF EXISTS public.messages;
