DROP INDEX IF EXISTS idx_updates_dead_letters_created_at;
DROP TABLE IF EXISTS updates_dead_letters;

DROP TABLE IF EXISTS feed_author_follows;

DROP INDEX IF EXISTS idx_feed_item_shares_feed;
DROP TABLE IF EXISTS feed_item_shares;

DROP TABLE IF EXISTS feed_item_favorites;

DROP INDEX IF EXISTS idx_feed_message_refs_feed_updated;
DROP TABLE IF EXISTS feed_message_refs;

DROP INDEX IF EXISTS idx_admin_bot_accounts_tenant_active;
DROP TABLE IF EXISTS admin_bot_accounts;

DROP TABLE IF EXISTS billing_quotas;
