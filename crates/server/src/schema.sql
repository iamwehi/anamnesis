create table if not exists accounts (
    id bytea primary key,
    deleted boolean not null default false
);
create table if not exists account_log (
    account bytea not null references accounts on delete cascade,
    seq bigint not null,
    entry bytea not null,
    signer bytea not null,
    signature bytea not null,
    primary key (account, seq)
);
create table if not exists passkeys (
    credential_id bytea primary key,
    account bytea not null references accounts on delete cascade,
    user_id bytea not null,
    data text not null
);
create index if not exists passkeys_account on passkeys (account);
create table if not exists vaults (
    id bytea primary key,
    cursor bigint not null default 0
);
-- A lookup table made from the vault log. Former members stay with current = false.
create table if not exists vault_members (
    vault bytea not null references vaults on delete cascade,
    id bytea not null,
    app_key bytea,
    current boolean not null,
    -- Has or had a log in the vault. Until then it is only an invitation.
    accepted boolean not null,
    primary key (vault, id)
);
create index if not exists vault_members_id on vault_members (id);
create table if not exists vault_log (
    vault bytea not null references vaults on delete cascade,
    seq bigint not null,
    entry bytea not null,
    signer bytea not null,
    signature bytea not null,
    primary key (vault, seq)
);
create table if not exists entries (
    vault bytea not null references vaults on delete cascade,
    log bytea not null,
    seq bigint not null,
    cursor bigint not null,
    header bytea not null,
    signature bytea not null,
    body bytea,
    primary key (vault, log, seq)
);
create unique index if not exists entries_cursor on entries (vault, cursor);
-- How much the entries of each log take, for the limits. Adding it up every time would be slow.
create table if not exists log_bytes (
    vault bytea not null references vaults on delete cascade,
    log bytea not null,
    bytes bigint not null,
    primary key (vault, log)
);
-- Once, for entries that are older than this table.
insert into log_bytes (vault, log, bytes)
    select vault, log, sum(length(header) + length(signature) + coalesce(length(body), 0)) from entries
    where not exists (select 1 from log_bytes) group by vault, log;
create table if not exists blobs (
    vault bytea not null references vaults on delete cascade,
    id bytea not null,
    account bytea not null,
    size bigint not null,
    hash bytea not null,
    -- Its name in the object store. Every upload gets its own, so none can replace another.
    object text not null,
    primary key (vault, id)
);
create index if not exists blobs_account on blobs (account);
create table if not exists devices (
    account bytea not null references accounts on delete cascade,
    -- Anyone can name any public key as their device, so a key alone identifies nobody.
    key bytea not null,
    platform text not null,
    token text not null unique,
    primary key (account, key)
);
create table if not exists timers (
    id bytea not null,
    -- Every device has its own row, so that nobody ends the alerts of others by changing theirs.
    device bytea not null,
    vault bytea not null references vaults on delete cascade,
    fire bigint not null,
    cancel_hash bytea not null,
    accounts bytea[] not null,
    creator bytea not null,
    -- How often it was sent without success. Then `fire` is the time of the next try.
    tries bigint not null default 0,
    primary key (id, device)
);
create index if not exists timers_fire on timers (fire);
create index if not exists timers_vault on timers (vault, creator);
create table if not exists pairings (
    id bytea primary key,
    kem_pk bytea not null,
    reply bytea,
    expires bigint not null
);
-- SHA-256 of the IDs of deleted accounts and vaults, so that no old copy brings them back.
create table if not exists deleted (
    hash bytea primary key
);
-- Nonces of requests from clients whose clock is ahead: these would still be accepted after a restart.
create table if not exists nonces (
    key bytea not null,
    nonce bytea not null,
    until bigint not null,
    primary key (key, nonce)
);
create table if not exists usage (
    account bytea not null references accounts on delete cascade,
    month text not null,
    amount bigint not null,
    primary key (account, month)
);
