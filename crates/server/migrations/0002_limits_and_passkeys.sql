-- When the session began. Existing sessions count as old.
ALTER TABLE sessions ADD COLUMN created_at BIGINT NOT NULL DEFAULT 0;

-- An upload that is under way reserves its size, so that parallel uploads cannot pass the limit together.
ALTER TABLE blob_garbage ADD COLUMN account TEXT, ADD COLUMN size BIGINT;
CREATE INDEX blob_garbage_reserved ON blob_garbage (account) WHERE account IS NOT NULL;

-- 'add': another passkey for an existing account.
ALTER TABLE ceremonies DROP CONSTRAINT ceremonies_kind_check;
ALTER TABLE ceremonies ADD CONSTRAINT ceremonies_kind_check CHECK (kind IN ('register', 'login', 'add'));
