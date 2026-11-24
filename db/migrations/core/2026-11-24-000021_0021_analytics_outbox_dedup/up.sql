-- Reserve a tenant-scoped key independently of the outbox table's monthly partitions.
CREATE TABLE mp_analytics.analytics_outbox_key (
  tenant_id uuid NOT NULL,
  dedup_key text NOT NULL,
  created_at timestamptz NOT NULL,
  PRIMARY KEY (tenant_id, dedup_key)
);
CREATE INDEX ix_analytics_outbox_key_created_at ON mp_analytics.analytics_outbox_key(created_at);

CREATE FUNCTION mp_analytics.claim_analytics_outbox_key()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
  -- Leave missing and mismatched tenant contexts to the outbox RLS policy.
  IF NEW.dedup_key IS NULL OR NEW.tenant_id IS DISTINCT FROM
      nullif(current_setting('ab.tenant_id', true), '')::uuid THEN
    RETURN NEW;
  END IF;

  INSERT INTO mp_analytics.analytics_outbox_key (tenant_id, dedup_key, created_at)
  VALUES (NEW.tenant_id, NEW.dedup_key, NEW.created_at)
  ON CONFLICT DO NOTHING;
  IF NOT FOUND THEN
    RETURN NULL;
  END IF;

  -- Reserve keys of surviving pre-0021 rows lazily to keep this migration additive.
  IF EXISTS (SELECT 1 FROM mp_analytics.analytics_outbox AS historical
      WHERE historical.tenant_id = NEW.tenant_id AND historical.dedup_key = NEW.dedup_key) THEN
    RETURN NULL;
  END IF;
  RETURN NEW;
END $$;

REVOKE ALL ON FUNCTION mp_analytics.claim_analytics_outbox_key() FROM PUBLIC;
CREATE TRIGGER claim_analytics_outbox_key BEFORE INSERT ON mp_analytics.analytics_outbox
FOR EACH ROW EXECUTE FUNCTION mp_analytics.claim_analytics_outbox_key();
