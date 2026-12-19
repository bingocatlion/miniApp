-- The runner loads these tables before applying the synthetic distribution fixture.
CREATE TEMP TABLE perf_tenant (
  id uuid, host uuid, org uuid, owner bigint, domain text,
  tenant_ref text, host_ref text, org_ref text, cloned bool
);
CREATE TEMP TABLE perf_app (
  tenant uuid, host uuid, org uuid, owner bigint, id uuid, public_id text,
  artifact uuid, version uuid, cloned bool
);
CREATE TEMP TABLE perf_device (
  tenant uuid, host uuid, id uuid, device_hash text, token_hash text
);
