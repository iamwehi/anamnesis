-- All times are UTC milliseconds since the Unix epoch, set by the server process.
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
    stored_bytes BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX accounts_not_set_up ON accounts (created_at) WHERE sign_public IS NULL;

CREATE TABLE passkeys (
    credential_id BYTEA PRIMARY KEY,
    account       TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    passkey       JSONB NOT NULL,
    created_at    BIGINT NOT NULL
);
CREATE INDEX passkeys_account ON passkeys (account);

-- One use: finishing deletes the row first.
CREATE TABLE ceremonies (
    id         TEXT PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('register', 'login')),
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

CREATE TABLE principals (
    -- Random and unique across accounts, because KeyLogin names no account.
    id                   TEXT PRIMARY KEY,
    account              TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    position             BIGINT GENERATED ALWAYS AS IDENTITY,
    kind                 TEXT NOT NULL CHECK (kind IN ('device', 'agent', 'recovery')),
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

CREATE TABLE sessions (
    token_hash BYTEA PRIMARY KEY,
    account    TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    principal  TEXT REFERENCES principals ON DELETE CASCADE,
    expires_at BIGINT NOT NULL
);
CREATE INDEX sessions_account ON sessions (account);
CREATE INDEX sessions_expiry ON sessions (expires_at);

CREATE TABLE wrapped_keys (
    account   TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    principal TEXT NOT NULL REFERENCES principals ON DELETE CASCADE,
    purpose   TEXT NOT NULL,
    sealed    TEXT NOT NULL,
    PRIMARY KEY (account, principal, purpose)
);

-- Every version of every collection key, encrypted under the account key. Old versions stay.
-- On the wire these are wrapped keys whose principal is "account".
CREATE TABLE account_keys (
    account     TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    collection  TEXT NOT NULL,
    key_version BIGINT NOT NULL,
    sealed      TEXT NOT NULL,
    PRIMARY KEY (account, collection, key_version)
);

CREATE TABLE prf_wraps (
    credential_id BYTEA PRIMARY KEY REFERENCES passkeys ON DELETE CASCADE,
    account       TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    sealed        TEXT NOT NULL
);
CREATE INDEX prf_wraps_account ON prf_wraps (account);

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

CREATE TABLE blobs (
    account    TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    id         TEXT NOT NULL,
    collection TEXT NOT NULL,
    size       BIGINT NOT NULL,
    sha256     BYTEA NOT NULL,
    object_key TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    PRIMARY KEY (account, id)
);

-- Objects to delete. A key is listed before its upload starts and taken off when the blob row
-- commits, so a crash never leaves an unknown object behind. No foreign key: it outlives accounts.
CREATE TABLE blob_garbage (
    object_key   TEXT PRIMARY KEY,
    delete_after BIGINT NOT NULL
);
CREATE INDEX blob_garbage_due ON blob_garbage (delete_after);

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
CREATE INDEX pairings_expiry ON pairings (expires_at);

CREATE TABLE usage (
    account      TEXT NOT NULL REFERENCES accounts ON DELETE CASCADE,
    kind         TEXT NOT NULL,
    window_start BIGINT NOT NULL,
    count        BIGINT NOT NULL,
    PRIMARY KEY (account, kind, window_start)
);
