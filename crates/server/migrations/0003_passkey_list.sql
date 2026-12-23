ALTER TABLE passkeys ADD COLUMN name TEXT NOT NULL DEFAULT 'Passkey', ADD COLUMN last_used_at BIGINT;

-- The passkey that began a passkey session, so that removing it ends the session.
ALTER TABLE sessions ADD COLUMN passkey BYTEA REFERENCES passkeys ON DELETE CASCADE;
CREATE INDEX sessions_passkey ON sessions (passkey) WHERE passkey IS NOT NULL;
-- For older ones it is not known. They last an hour at most, so their owners sign in again.
DELETE FROM sessions WHERE principal IS NULL;

-- To find a principal's last entry when it is revoked.
CREATE INDEX log_author ON log (account, author, seq);
