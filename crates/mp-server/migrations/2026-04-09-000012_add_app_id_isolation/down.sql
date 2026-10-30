-- ============================================================================
-- Rollback: add_app_id_isolation
-- ============================================================================

-- Remove app_id from casbin_rule
DROP INDEX IF EXISTS idx_casbin_rule_app_id;
ALTER TABLE casbin_rule DROP COLUMN IF EXISTS app_id;

-- Drop tenant_app_id_mappings
DROP INDEX IF EXISTS idx_tam_app_id;
DROP TABLE IF EXISTS tenant_app_id_mappings;
