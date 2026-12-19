DROP INDEX mp_notify.ix_native_otp_delivery_expiry;
DROP INDEX mp_notify.ix_native_otp_delivery_due;
ALTER TABLE mp_notify.native_otp_delivery DROP COLUMN next_attempt_at, DROP COLUMN attempts;
