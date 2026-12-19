-- Native account challenges carry an explicit tenant scope for standard RLS.
CREATE TABLE mp_auth.native_otp_challenge (
  id uuid PRIMARY KEY,
  tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  device_key_id uuid NOT NULL REFERENCES mp_auth.device_key(id) ON DELETE CASCADE,
  purpose text NOT NULL CHECK (purpose IN ('register', 'login')),
  contact_hash mp_platform.sha256 NOT NULL,
  code_hash mp_platform.sha256 NOT NULL,
  attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
  created_at timestamptz NOT NULL,
  expires_at timestamptz NOT NULL CHECK (expires_at = created_at + interval '10 minutes'),
  consumed_at timestamptz CHECK (consumed_at >= created_at AND consumed_at < expires_at)
);

CREATE INDEX ix_native_otp_contact_created
  ON mp_auth.native_otp_challenge (tenant_id, contact_hash, created_at DESC);
CREATE INDEX ix_native_otp_device
  ON mp_auth.native_otp_challenge (device_key_id);
