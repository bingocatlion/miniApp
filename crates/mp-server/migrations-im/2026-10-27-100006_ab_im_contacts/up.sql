-- S4-C09 (P2-IM, 2026-10-27): contact request flow on user_contacts (D10). source native|host_mirror (host
-- mirrors are read-only for native APIs), state requested/accepted/declined/removed, revision bumped on every
-- state change. Existing UakWeb rows are native accepted contacts (importContacts semantics).
ALTER TABLE ab_im.user_contacts
  ADD COLUMN source text NOT NULL DEFAULT 'native' CONSTRAINT ck_user_contacts_source CHECK (source IN ('native', 'host_mirror')),
  ADD COLUMN state text NOT NULL DEFAULT 'accepted' CONSTRAINT ck_user_contacts_state CHECK (state IN ('requested', 'accepted', 'declined', 'removed')),
  ADD COLUMN revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN updated_at timestamp with time zone NOT NULL DEFAULT now();
