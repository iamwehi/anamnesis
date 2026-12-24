# Build contracts

Accounts use passkeys only: [accounts.md](accounts.md) says what the user sees and why, and wins where this document disagrees.

Read `architecture.md` and `../Personal health record schema.md` first. The code signatures in `crates/core/src/{model,rules}.rs`, `crates/protocol`, `crates/crypto/src/lib.rs` and `crates/ffi/src/lib.rs` are the shared contract.

## Working rules for parallel builders

- Edit only the paths you own. To change someone else's contract, make no edit: report it, or if you are blocked, work around it in your own code and report that.
- Keep your crate compiling: others build against it. Make edits complete before you save a `Cargo.toml`. If another crate is briefly broken, wait a minute and retry; do not fix it.
- Run Cargo as `CARGO_TARGET_DIR=target-<your name> CARGO_BUILD_JOBS=2 cargo gc ...` with `-p <your crate>`. The Mac has 16 GB of RAM, about 25 GB of free disk and several builders. Stop and report if free disk falls below 8 GB.
- Do not use git, install system software, or contact outside services with user data. Package downloads for the project are fine. There is no Tinfoil API key.
- Use current stable dependency versions and official docs. No `unsafe` in our Rust.
- No secrets or record contents in logs or error messages.
- Tests must check behaviour. Never weaken or skip a test to get a pass. Report what you could not run.

## HTTP routes

JSON under `/v1`; types in `crates/protocol`. Errors are `ApiError` with a suitable status. Authenticated routes use `Authorization: Bearer <session token>`. The server stores only a hash of each token.

There are three kinds of session. A **passkey session** lasts 5 minutes, so every protected action has a fresh passkey. Only a hold makes it longer, and then only for signing the others out. A **device** or **agent** session comes from `/auth/key` and lasts 24 hours.

| Route | Auth | Body → reply |
| --- | --- | --- |
| `POST /passkey/register/start` | none | – → `PasskeyStart` |
| `POST /passkey/register/finish` | none | `PasskeyFinish` → `Session` (principal None). The account counts only after `PUT /account`; until then it holds nothing and goes after 7 days |
| `POST /passkey/login/start`, `/finish` | none | discoverable login; as above. Also works while the account is closing or held |
| `POST /passkey/add/start` | passkey | – → `PasskeyStart` |
| `POST /passkey/add/finish` | passkey | `AddPasskey` → 204. No passkey is stored without its PRF wrap. At most 20 |
| `PUT /account` | passkey | `AccountSetup` → `AccountState`; once only. Exactly one device cert, and the PRF wrap of this session's passkey |
| `GET /account` | any | → `AccountState`. A passkey session gets the PRF wrap of its own passkey. Agents get only certs, revocations and their own wrapped keys |
| `POST /account/update` | passkey or device | `AccountUpdate` → `AccountState`. A passkey session adds exactly one device and the wrapped keys for it, otherwise 400 `one_device_required`. A device adds and revokes agents, rotates keys and revokes itself (signing out); for more it gets 403 `passkey_needed` |
| `POST /account/key-copies` | device | `KeyCopies` → 204. This device's own account copies of existing keys, beside the first ones (rule 12). Sending again replaces only its own. 400 `bad_key_version` |
| `POST /account/hold`, `DELETE /account/hold` | passkey | 204; see "Sign out everywhere else" |
| `POST /account/sign-out-others` | passkey, with the hold | `SignOutOthers` → `AccountState` |
| `DELETE /account` | passkey | 200 `AccountClosing`: closed now, erased after 7 days. Repeating it does not move the date. 204 if never set up |
| `DELETE /account/deletion` | passkey | 204; keeps the account, and everything goes on as before |
| `POST /auth/challenge` | none | → `Challenge`; one use, 2 minutes |
| `POST /auth/key` | none | `KeyLogin` → `Session` |
| `POST /versions` | device or agent | `PushRequest` (max 100) → `PushResponse`. `Refused` with `daily_limit`: see below |
| `GET /versions?after=<seq>&limit=` | any | → `PullResponse`. Agents get only granted collections |
| `POST /tombstones` | device | `Tombstone` → `LogEntry`. Also erases every blob of that record, live or kept |
| `GET /blobs/{id}?collection=` | any | sealed bytes |
| `PUT /blobs/{id}?collection=&record=&key_version=` | device | sealed bytes, max 64 MiB → 204. `key_version` is required and must exist (400 `bad_key_version`); it is only the uploader's word. `record` is the document; the first upload fixes it. 409 `blob_exists`, `record_deleted`. The same bytes under a kept ID bring that blob back. A blob whose stored `key_version` is lost is replaced by any new content |
| `DELETE /blobs/{id}?collection=` | device | 204. Hidden now, erased after 30 days. 409 `too_many_deleted`: nothing changed |
| `GET /blobs?after=<id>&limit=` | passkey or device | → `{blobs: [{id, collection, size, record or null, key_version}], has_more}`, by ID, live ones only |
| `GET /blobs/deleted?after=<id>&limit=` | passkey or device | as above, each with `erase_at` |
| `POST /blobs/{id}/restore` | passkey or device | 204, also if it is live; 404 if erased. Ignores the quota |
| `POST /pairings` | none | `PairingRequest` → `PairingCreated`; 10 minutes. Only agents pair |
| `GET /pairings/{id}` | `X-Poll-Secret` | → `PairingStatus` |
| `GET /pairings?prefix=` | device | → `[{pairing, request: PairingRequest}]`; rate-limited |
| `POST /pairings/{id}/approve`, `/decline` | device | `PairingApproval` → 204; stores the cert and keys too |
| `/tinfoil/proxy/*` | device | sealed EHBP body, forwarded to an allowed enclave host with our API key |
| `GET /tinfoil/.well-known/tinfoil-attestation`, `/tinfoil/router-attestation` | none, rate-limited | relayed unchanged |
| `GET /healthz` | none | not under `/v1` |

The server verifies certs, revocations and signatures as well as the clients. It refuses expired, revoked or ungranted principals. An agent's push must be in a `read_and_propose` collection.

**Agent pulls:** the log is filtered, so an agent cannot check the hash chain. It checks signatures and that `seq` only grows. Devices check the whole chain.

**Nothing about devices.** A device is a random ID with its public keys and its cert, in which `name` must be empty. No table or log holds a name, model, platform, last use, address or user agent; the maker's data in a passkey registration is dropped. Rate limits by address live in memory only.

**PRF salt:** the UTF-8 bytes `anamnesis/prf/v1`, sent as `prf.eval.first`. The client adds this extension to the options if the server library cannot.

**Sign out everywhere else.**

1. `POST /account/hold`, right after the passkey. Without it: 409 `hold_needed`. From then on device and agent sessions and `/auth/key` get 503 `busy`, also uploads that are under way. Other passkey sessions can read, but not write.
2. Every request of the holding session moves the end of the hold and of the session to 5 minutes later, at most 60 minutes after the sign-in. `POST /account/hold` again does so too. Nobody else's requests do. When the session is older than 5 minutes, it may only read, hold and release, restore files and sign the others out; the rest is 403 `passkey_needed`. `Session.expires_at` is only the first end.
3. The hold ends on success, with `DELETE /account/hold`, when the account is deleted, or with its session. A later passkey session takes it over at once with `POST /account/hold`; an earlier one gets `busy`.
4. Read `GET /account` and the rest of the log, build the request and send it. It fits only the current epoch and the exact end of the log, else 409 `stale_epoch`. It holds every author of the log with an unchanged cert, one revocation for each (where it was cut off already, otherwise normally at the end of the log), one new device, one more key version for each collection, and exactly the wrapped keys that are needed. Otherwise 400 `bad_sign_out`.
5. `files` lists the files that records name. In the same transaction exactly these are live, also those that were deleted; unknown IDs are ignored. All others are kept for 30 days from then, outside the quota and the limit for kept files, and a device can still restore them. The listed files may exceed the quota; then uploads get `storage_full` until something is deleted.
6. Afterwards the server knows no other session, passkey, agent, pairing, wrapped key or account copy. The session that asked stays valid.

**Lost keys.** Whoever has the account key can list a key version and hand out another key, so that nobody can open it. The new manifest then has `null` in place of its key ID, and the request holds no wrapped key for it. Which versions are lost is only for the phone to say. The current version is never lost, and nothing new is accepted under a lost one. Under one account key, no version becomes lost and none comes back.

**After a restore of the server,** the next sign-in is a "Sign out everywhere else", because someone whose access had ended may have written again. In this request only:

- The revocation of an author who was not ended yet may be at any position from 0 to the head, with the hash of the log there. One who was ended keeps the old position, time and hash.
- A tombstone after its author's position is void. Its record's ID is free again: the next version is number 1 without `previous`, and its files can be uploaded again. A record with any tombstone that counts stays deleted. The log itself does not change.

**It must always succeed.** Nothing that the old state contains may make the server refuse a correct request, since a thief can produce any state that the server accepts. Whoever adds a check here must show that no accepted state fails it. The body may have 64 MiB; the largest that one thief can cause takes about 9 MiB.

**Limits.** An installation adds at most 10,000 entries and 64 MiB of ciphertext to the log in a day (UTC); all agents of an account share one such allowance. Whatever no longer fits is `Refused` with `daily_limit`, and there is room again at 00:00 UTC. Permanent deletions do not count. A first import is about 120 records, and 40 scans with 40 results each, all corrected once, about 3,300. An account has at most 50,000 live files, then `storage_full`.

**Account states and errors.** 423 `account_closing` with `erase_at`: deleted, and only `DELETE /account/deletion` works. 401 `unauthorized`: sign in again. 401 `principal_revoked` from `/auth/key`: access ended, so ask for the passkey. 401 `sign_in_failed`: account or passkey unknown. 403 `passkey_needed`: only a passkey session may do this. 409 `too_many_installations`: no room for another device or agent; offer "Sign out everywhere else". 409 `stale_epoch`, `principal_exists`, `account_busy`.

**Kept blobs** do not count towards the quota. They have a limit of the same size, and at most 10,000; what a sign-out set aside does not count. When it is reached, deletions are refused and nothing kept is erased early.

**Busy.** 503 `busy` with `Retry-After` in seconds: the database is overloaded or the account is held, and nothing was committed. `/auth/key` and the passkey `/finish` routes use up their challenge first, so start those again from the beginning.

## Client behaviour

- **Fact:** see `rules::fact`. An agent's version is always treated as proposed. Rejecting or accepting a proposal writes a new device-signed version on top.
- **Accepting** a proposal keeps its source and documents. An agent-made edit of a confirmed record leaves the confirmed version as the fact until accepted.
- **Certificates:** accept versions only from a principal with a valid cert. Versions already received from a principal before revocation stay valid; later ones are refused.
- **Revoking** writes the revocation, makes new keys for every collection the principal could read, and wraps them for the remaining principals.
- **Local database:** encrypted at rest with a random key held in `SecureStore`. The CLI uses the OS keychain, or a 0600 file with a warning when there is none.
- **Offline:** every record call works offline; pushes wait in a queue.

## Security rules (from the design review, 2026-12-23)

Assume an attacker controls the server. These override anything above that disagrees.

1. **Signed keys only.** Wrap keys for principals with `AccountKey::wrap_key` and open them with `unwrap_signed_key`. The two exceptions are symmetric and self-authenticating: the account key under a passkey's PRF output (rule 2) and the account copy of each collection key (rule 12).
2. **Passkey unlock.** `prf_unwrap` gives the account key and its **generation**. That starts at 1 and rises by one only at "Sign out everywhere else". The wrap for an added passkey takes it from the wrap that was just opened with a passkey, never from a served state. `AccountKey::sign_public()` must equal the served key. A phone stores the highest generation it has opened and accepts another key only with a higher one, for the same account id. It then forgets the epochs seen under the old key.
3. **Manifest.** Every `AccountSetup`, `AccountUpdate`, `SignOutOthers` and `PairingApproval` carries a new `SignedManifest` describing the state after the change.
   - The server refuses an epoch other than current + 1 with 409 `stale_epoch`. The client reloads and redoes the whole change with fresh keys; it never resends the old wraps.
   - Before signing epoch N+1, a client fully verifies epoch N and builds only on that, also after a reload.
   - Clients refuse: a lower epoch than they have seen; a different manifest with the same epoch; certs or revocations that do not match the hashes; a key whose `key_id` is not the one the manifest lists for that version; a manifest that drops or changes an earlier key id, or turns one into `null` or back, under the same account key; when moving up one epoch, a wrong `previous` hash; and, after syncing, a log that does not contain the manifest's log head.
   - A phone that was offline sees an epoch more than one higher. It accepts that: whoever could sign it could sign the steps between as well. Epochs never decide between two account keys. An epoch, log position or generation above 2^53 is refused, so counting on never overflows.
   - Certs of revoked principals stay in the manifest, so their old versions can still be verified.
   - Agents skip the log hash check and check key ids only for granted collections.
4. **Pairing.** Only agents pair. The CLI never prints the account fingerprint. It asks for the words shown on the approving phone, and `anamnesis confirm "<six words>"` compares them. An agent also checks that its cert holds exactly its own public keys and kind, for the manifest's account.
5. **Pairing keys.** Approval wraps to the exact keys checked in the preview, and never fetches the request again.
6. **Header match.** The decrypted envelope's id, collection, version, previous, version id and author must equal the signed header. An agent's version may not move a record to another collection or name a `previous` from another record.
7. **Author checks.** A version needs an author with a valid cert and suitable grant for that collection, at a log position before any revocation. `Revocation.log_hash` must match the chain. A tombstone needs a device.
8. **Purges.** A purged entry keeps its full signed header, ciphertext hash and signature. It counts only with a valid device-signed tombstone for the same account, collection and record, judged after the last page of a pull because the tombstone comes later.
9. **Seen state.** The encrypted plaintext of a version is `{"seen_epoch", "seen_manifest", "seen_seq", "seen_hash", "record"}`, where `seen_manifest` is the SHA-256 of the manifest text. In device-written versions, a head that disagrees with the reader's own chain is reported as tampering, `seen_seq` must be below the entry's own `seq`, and a higher `seen_epoch` forces an account reload; if the server still serves the older one, report it. A different `seen_manifest` for a known epoch is tampering. Ignore these fields in agent-written versions.
10. **Files.** Check `FileRef.sha256` after opening a blob. The `key_version` in the file lists is unsigned, so it is only a hint: try the collection's keys, newest first.
11. **Pairing prefix.** Use `pairing_prefix`; it ignores hyphens. A prefix match is never acceptance.
12. **Account copies of collection keys.** Every version of every collection key is also stored encrypted under the account key, as a `WrappedKey` with principal `account`. Whoever unlocks the account key by passkey can then read the collections. The server requires these copies at setup and at each rotation, and serves them to device and passkey sessions, never to agents. After an unlock, a right copy must exist for every version that is not lost. The server cannot check them, and there can be several for one version: the one whose key ID the manifest lists is right. A device that has the right key and finds no right copy adds its own with `POST /account/key-copies`. No copy is ever overwritten by another device, so a thief cannot destroy a good one.
13. **Stuck records.** If clients refuse the version the server holds as current, a device may write a new version whose `previous` is that refused version. Its content is based on the last good version. First reload the account and sync. Do this only for a definite failure (signature, author, grant or header), never for a missing key or cert. Keep the refused version visible to the user; a reader that accepts the skipped version shows a conflict.
14. **Queued writes.** Seal queued versions again under the current key before pushing. The server refuses a version whose `key_version` is not current with `Refused { reason: "stale_key" }`.
15. **Reserved id.** No cert, pairing or login may use the principal id `account`.

Known limits: a phone that signs out has held the account key, which only "Sign out everywhere else" replaces, and judging expiry on old entries relies on the server's `uploaded_at`.

## CLI

`anamnesis connect --server URL --name NAME`, `confirm WORDS`, `status`, `list KIND`, `get ID`, `history ID`, `search TEXT`, `summary`, `doses [--day]`, `symptom-stats ID --from --to`, `propose --file JSON|-`, `schema [KIND]`, `sync`, `disconnect`. All take `--json`. Exit codes: 0 fine, 2 bad usage, 3 not allowed, 4 rule broken, 5 offline, 1 other. Record content is printed inside a clearly marked data block with a random boundary. The CLI holds only an agent key.

## Owners

| Name | Paths |
| --- | --- |
| core | `crates/core` |
| crypto | `crates/crypto` |
| server | `crates/server`, `deploy/` |
| client | `crates/client`, `crates/ffi` |
| ai | `crates/ai`, `crates/cli`, `skills/` |
| android | `apps/android` |
| ios | `apps/ios` |

The lead owns `docs/`, the root `Cargo.toml` and `crates/protocol`.
