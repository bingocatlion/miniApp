-- Rows without credential material are only revision markers.
DELETE FROM mp_identity.push_credential WHERE credential_enc IS NULL;
ALTER TABLE mp_identity.push_credential ALTER COLUMN credential_enc SET NOT NULL;
