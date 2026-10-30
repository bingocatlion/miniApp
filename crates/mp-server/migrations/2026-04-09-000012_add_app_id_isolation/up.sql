-- ============================================================================
-- Migration: add_app_id_isolation
-- Purpose: Add app_id column to all IM tables for multi-tenant data isolation
-- Date: 2026-04-09
-- ============================================================================

-- ============================================================================
-- 1. Create tenant_app_id_mappings bridge table
-- ============================================================================
CREATE TABLE IF NOT EXISTS tenant_app_id_mappings (
    tenant_id   UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    app_id      BIGINT NOT NULL,
    label       VARCHAR(128),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (tenant_id, app_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tam_app_id ON tenant_app_id_mappings(app_id);

-- f2 task 2.6 split: sections 2-15 (IM tables) moved to migrations-im/2026-04-09-000012_add_app_id_isolation_im.

-- ============================================================================
-- 16. Add app_id to casbin_rule
-- ============================================================================
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_name='casbin_rule' AND column_name='app_id') THEN
        ALTER TABLE casbin_rule ADD COLUMN app_id BIGINT NOT NULL DEFAULT 0;
    END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_casbin_rule_app_id ON casbin_rule (app_id);

