-- A deleted credential retains its revision so recreating it cannot hit a prior cache entry.
ALTER TABLE mp_identity.push_credential ALTER COLUMN credential_enc DROP NOT NULL;
