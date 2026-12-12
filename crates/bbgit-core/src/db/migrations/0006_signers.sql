-- Multi-party layers (G4). An event names the users who must sign it; until each has
-- (or a commissioner has), it is pending and the values it changed are locked. Signatures stay
-- outside the hash, so signing adds a row here and appends no event.

ALTER TABLE event ADD COLUMN signers TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(signers));
ALTER TABLE event_signature ADD COLUMN role TEXT;
ALTER TABLE event_signature ADD COLUMN signed_at TEXT;

-- System accounts (the server, which rolls dice away from the table) are never league members
-- and can never be acted as.
ALTER TABLE app_user ADD COLUMN is_system INTEGER NOT NULL DEFAULT 0 CHECK (is_system IN (0, 1));
