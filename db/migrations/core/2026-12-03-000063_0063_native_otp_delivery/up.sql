-- Auth inserts one protected delivery intent in the same transaction as the challenge.
CREATE TABLE mp_notify.native_otp_delivery (
  challenge_id uuid PRIMARY KEY REFERENCES mp_auth.native_otp_challenge(id) ON DELETE CASCADE,
  tenant_id uuid NOT NULL REFERENCES public.tenants(id),
  channel text NOT NULL CHECK (channel IN ('email', 'sms')),
  envelope bytea NOT NULL CHECK (octet_length(envelope) BETWEEN 36 AND 289),
  created_at timestamptz NOT NULL,
  expires_at timestamptz NOT NULL CHECK (expires_at = created_at + interval '10 minutes')
);
