-- All times are UTC milliseconds since the Unix epoch, set by the server process.
--
-- Nothing here may tell what devices someone has: no name, model, platform, address, user agent or
-- time of last use. A device is a random ID with its public keys. Agents have a name, in their certificate.
CREATE TABLE accounts (
    id           TEXT PRIMARY KEY,
    created_at   BIGINT NOT NULL,
    -- NULL until PUT /account.
    sign_public  TEXT,
    -- The current signed manifest, exactly as received.
    manifest           TEXT,
    manifest_signature TEXT,
    log_seq      BIGINT NOT NULL DEFAULT 0,
    log_hash     TEXT,
    stored_bytes BIGINT NOT NULL DEFAULT 0,
    -- The account was deleted and is erased then.
    erase_at     BIGINT,
    -- The token hash of the passkey session that is signing out everyone else. While that session
    -- lasts, everyone else waits. It may be gone already.
    held_by      BYTEA,
    -- Old authors, and versions of the longest collection key, that the last sign-out of everyone
    -- else kept. They do not count towards the limits.
    carried_principals   BIGINT NOT NULL DEFAULT 0,
    carried_key_versions BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX accounts_not_set_up ON accounts (created_at) WHERE sign_public IS NULL;
CREATE INDEX accounts_closing ON accounts (erase_at) WHERE erase_at IS NOT NULL;

CREATE TABLE passkeys (
    credential_id BYTEA PRIMARY KEY,
    account       TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    passkey       JSONB NOT NULL,
    -- The account key under this passkey's PRF output. NULL only until the account is set up.
    prf_wrap      TEXT
);
CREATE INDEX passkeys_account ON passkeys (account);

-- One use: finishing deletes the row first.
CREATE TABLE ceremonies (
    id         TEXT PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('register', 'login', 'add')),
    account    TEXT,
    state      JSONB NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE INDEX ceremonies_expiry ON ceremonies (expires_at);

CREATE TABLE challenges (
    id         TEXT PRIMARY KEY,
    challenge  TEXT NOT NULL,
    expires_at BIGINT NOT NULL
);
CREATE INDEX challenges_expiry ON challenges (expires_at);

-- Devices and agents.
CREATE TABLE principals (
    -- Random and unique across accounts, because KeyLogin names no account.
    id                   TEXT PRIMARY KEY,
    account              TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    position             BIGINT GENERATED ALWAYS AS IDENTITY,
    kind                 TEXT NOT NULL CHECK (kind IN ('device', 'agent')),
    sign_public          TEXT NOT NULL,
    grants               JSONB NOT NULL,
    expires_at           BIGINT,
    cert                 TEXT NOT NULL,
    cert_signature       TEXT NOT NULL,
    revoked_at           BIGINT,
    revocation           TEXT,
    revocation_signature TEXT
);
CREATE INDEX principals_account ON principals (account, position);

-- Principals that wrote nothing before everyone was signed out. Their IDs and keys may not come
-- back, and when they sign in they learn that their access has ended.
CREATE TABLE retired_principals (
    id          TEXT PRIMARY KEY,
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    sign_public TEXT NOT NULL
);
CREATE INDEX retired_principals_account ON retired_principals (account);

-- Of a device or agent, or of a passkey.
CREATE TABLE sessions (
    token_hash BYTEA PRIMARY KEY,
    account    TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    principal  TEXT REFERENCES principals ON DELETE CASCADE,
    passkey    BYTEA REFERENCES passkeys ON DELETE CASCADE,
    began_at   BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    CHECK (num_nulls(principal, passkey) = 1)
);
CREATE INDEX sessions_account ON sessions (account);
-- Deleting a principal looks for its rows here, and a sign-out deletes up to thousands.
CREATE INDEX sessions_principal ON sessions (principal) WHERE principal IS NOT NULL;
CREATE INDEX sessions_passkey ON sessions (passkey) WHERE passkey IS NOT NULL;
CREATE INDEX sessions_expiry ON sessions (expires_at);

CREATE TABLE wrapped_keys (
    account   TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    principal TEXT NOT NULL REFERENCES principals ON DELETE CASCADE,
    purpose   TEXT NOT NULL,
    sealed    TEXT NOT NULL,
    PRIMARY KEY (account, principal, purpose)
);
CREATE INDEX wrapped_keys_principal ON wrapped_keys (principal);

-- Every version of every collection key, encrypted under the account key. Old versions stay.
-- On the wire these are wrapped keys whose principal is "account".
CREATE TABLE account_keys (
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    collection  TEXT NOT NULL,
    key_version BIGINT NOT NULL,
    sealed      TEXT NOT NULL,
    PRIMARY KEY (account, collection, key_version)
);

-- A device that finds the copy above to be false adds its own. It can only replace its own, so a
-- thief cannot destroy a good copy. They stay when the device signs out.
CREATE TABLE account_key_copies (
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    device      TEXT NOT NULL REFERENCES principals ON DELETE CASCADE,
    collection  TEXT NOT NULL,
    key_version BIGINT NOT NULL,
    sealed      TEXT NOT NULL,
    PRIMARY KEY (account, collection, key_version, device)
);
CREATE INDEX account_key_copies_device ON account_key_copies (device);

CREATE TABLE records (
    account    TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    record     TEXT NOT NULL,
    collection TEXT NOT NULL,
    version    BIGINT NOT NULL,
    version_id TEXT NOT NULL,
    deleted    BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account, record)
);

CREATE TABLE log (
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    seq         BIGINT NOT NULL,
    hash        TEXT NOT NULL,
    digest      TEXT NOT NULL,
    uploaded_at BIGINT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('version', 'deleted', 'purged')),
    collection  TEXT NOT NULL,
    record      TEXT NOT NULL,
    version_id  TEXT,
    -- The signed header and the ciphertext's hash stay after a purge; only the ciphertext goes.
    version     BIGINT,
    previous    TEXT,
    key_version BIGINT,
    author      TEXT,
    ciphertext  BYTEA,
    ciphertext_sha256 BYTEA,
    signature   TEXT,
    PRIMARY KEY (account, seq),
    UNIQUE (account, version_id),
    CHECK ((kind = 'version') = (ciphertext IS NOT NULL))
);
-- Ciphertext does not compress; skip the attempt.
ALTER TABLE log ALTER COLUMN ciphertext SET STORAGE EXTERNAL;
CREATE INDEX log_record ON log (account, record);
CREATE INDEX log_collection ON log (account, collection, seq);
-- To find a principal's last entry when it is revoked.
CREATE INDEX log_author ON log (account, author, seq);

CREATE TABLE blobs (
    account    TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    id         TEXT NOT NULL,
    collection TEXT NOT NULL,
    size       BIGINT NOT NULL,
    sha256     BYTEA NOT NULL,
    object_key TEXT NOT NULL,
    -- Of the collection key it is sealed with, as its uploader said.
    key_version BIGINT NOT NULL,
    -- The document that the file belongs to, as its first upload said. Goes with it for good.
    record     TEXT,
    -- Deleted by a device, but kept until then: a thief could otherwise destroy the last copy
    -- without a trace.
    erase_at   BIGINT,
    -- Left over when everyone else was signed out: no record named it. Does not count towards the
    -- limit of what is kept.
    set_aside  BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account, id),
    CHECK (NOT set_aside OR erase_at IS NOT NULL)
);
CREATE INDEX blobs_deleted ON blobs (account, id) WHERE erase_at IS NOT NULL;
CREATE INDEX blobs_due ON blobs (erase_at) WHERE erase_at IS NOT NULL;
CREATE INDEX blobs_record ON blobs (account, record) WHERE record IS NOT NULL;

-- Objects to delete. A key is listed before its upload starts and taken off when the blob row
-- commits, so a crash never leaves an unknown object behind. No foreign key: it outlives accounts.
CREATE TABLE blob_garbage (
    object_key   TEXT PRIMARY KEY,
    delete_after BIGINT NOT NULL,
    -- An upload that is under way reserves its size, so that parallel uploads cannot pass the
    -- limit together.
    account      TEXT,
    size         BIGINT
);
CREATE INDEX blob_garbage_due ON blob_garbage (delete_after);
CREATE INDEX blob_garbage_reserved ON blob_garbage (account) WHERE account IS NOT NULL;

-- Of agents.
CREATE TABLE pairings (
    id          TEXT PRIMARY KEY,
    code_prefix TEXT NOT NULL,
    request     JSONB NOT NULL,
    poll_hash   BYTEA NOT NULL,
    expires_at  BIGINT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'approved', 'declined')),
    account     TEXT REFERENCES accounts ON DELETE CASCADE,
    approval    JSONB
);
CREATE INDEX pairings_prefix ON pairings (code_prefix) WHERE status = 'waiting';
CREATE INDEX pairings_account ON pairings (account) WHERE account IS NOT NULL;
CREATE INDEX pairings_expiry ON pairings (expires_at);

CREATE TABLE usage (
    account      TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    window_start BIGINT NOT NULL,
    count        BIGINT NOT NULL,
    PRIMARY KEY (account, kind, window_start)
);
