ALTER TABLE mp_notify.native_otp_delivery
  ADD COLUMN attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 3),
  ADD COLUMN next_attempt_at timestamptz;
UPDATE mp_notify.native_otp_delivery SET next_attempt_at = created_at;
ALTER TABLE mp_notify.native_otp_delivery
  ALTER COLUMN next_attempt_at SET DEFAULT now(),
  ALTER COLUMN next_attempt_at SET NOT NULL;
CREATE INDEX ix_native_otp_delivery_due ON mp_notify.native_otp_delivery (next_attempt_at, challenge_id);
CREATE INDEX ix_native_otp_delivery_expiry ON mp_notify.native_otp_delivery (expires_at, challenge_id);
