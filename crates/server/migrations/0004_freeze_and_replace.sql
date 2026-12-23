-- frozen_at: by the recovery key, with no end. erase_at: the account was deleted and is erased then.
ALTER TABLE accounts
    ADD COLUMN frozen_at BIGINT,
    ADD COLUMN erase_at BIGINT,
    -- The old recovery key's signature under the last key replacement.
    ADD COLUMN replacement_authorization TEXT,
    -- Old authors, and versions of the longest collection key, that the last key replacement kept.
    -- They do not count towards the limits.
    ADD COLUMN carried_principals BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN carried_key_versions BIGINT NOT NULL DEFAULT 0,
    ADD CONSTRAINT frozen_or_closing CHECK (frozen_at IS NULL OR erase_at IS NULL);
CREATE INDEX accounts_closing ON accounts (erase_at) WHERE erase_at IS NOT NULL;

-- Ended by a freeze or a deletion. Kept until it expires, so that its holder learns why.
ALTER TABLE sessions ADD COLUMN ended BOOLEAN NOT NULL DEFAULT FALSE;

-- Account keys that were replaced. None may come back.
CREATE TABLE used_account_keys (
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    sign_public TEXT NOT NULL,
    PRIMARY KEY (account, sign_public)
);

-- Principals that a key replacement removed. Their IDs and keys may not come back, and when they
-- sign in they learn that their access has ended.
CREATE TABLE retired_principals (
    id          TEXT PRIMARY KEY,
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    sign_public TEXT NOT NULL
);
CREATE INDEX retired_principals_account ON retired_principals (account);
