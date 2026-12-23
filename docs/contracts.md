# Build contracts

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

| Route | Auth | Body → reply |
| --- | --- | --- |
| `POST /passkey/register/start` | none | – → `PasskeyStart` |
| `POST /passkey/register/finish` | none | `PasskeyFinish` → `Session` (principal None) |
| `POST /passkey/login/start`, `/finish` | none | discoverable login; as above |
| `PUT /account` | passkey session | `AccountSetup` → `AccountState`; once only |
| `GET /account` | any | → `AccountState`. Agents get only certs, revocations and their own wrapped keys |
| `POST /account/update` | device or recovery | `AccountUpdate` → `AccountState` |
| `POST /auth/challenge` | none | → `Challenge`; one use, 2 minutes |
| `POST /auth/key` | none | `KeyLogin` → `Session` |
| `POST /versions` | device or agent | `PushRequest` (max 100) → `PushResponse` |
| `GET /versions?after=<seq>&limit=` | device or agent | → `PullResponse`. Agents get only granted collections |
| `POST /tombstones` | device | `Tombstone` → `LogEntry` |
| `PUT`, `GET`, `DELETE /blobs/{id}?collection=` | device; agents may only GET | sealed bytes, max 64 MiB |
| `POST /pairings` | none | `PairingRequest` → `PairingCreated`; 10 minutes |
| `GET /pairings/{id}` | `X-Poll-Secret` | → `PairingStatus` |
| `GET /pairings?prefix=` | device | → `[{pairing, request: PairingRequest}]`; rate-limited |
| `POST /pairings/{id}/approve`, `/decline` | device | `PairingApproval` → 204; stores the cert and keys too |
| `GET /account/status` | anyone signed in | `AccountStatus` |
| `POST`, `DELETE /account/freeze` | recovery | 204; safe to repeat. A freeze ends every other session and cancels a pending deletion |
| `POST /account/replace-key` | recovery, while frozen | `KeyReplacement` → 204 |
| `DELETE /account` | device, recovery, or passkey session under 5 minutes old | 200 `AccountStatus`: locked now, erased after 7 days. `?now=true` (recovery): 204, erased at once. 204 if never set up |
| `DELETE /account/deletion` | recovery | cancels the deletion |
| `GET /passkeys`, `DELETE /passkeys/{id}`, `POST /passkey/add/start`, `/finish` | device | list, remove and add passkeys |
| `/tinfoil/proxy/*` | device | sealed EHBP body, forwarded to an allowed enclave host with our API key |
| `GET /tinfoil/.well-known/tinfoil-attestation`, `/tinfoil/router-attestation` | none, rate-limited | relayed unchanged |
| `GET /healthz` | none | not under `/v1` |

The server verifies certs, revocations and signatures as well as the clients. It refuses expired, revoked or ungranted principals. An agent's push must be in a `read_and_propose` collection.

**Agent pulls:** the log is filtered, so an agent cannot check the hash chain. It checks signatures and that `seq` only grows. Devices check the whole chain.

**Passkey session without a principal** may call only `PUT /account`, `GET /account` and `POST /account/update`; the last must carry a new device cert signed by the account key. This is how a PRF or recovery unlock enrols a device.

**PRF salt:** the UTF-8 bytes `anamnesis/prf/v1`, sent as `prf.eval.first`. The client adds this extension to the options if the server library cannot.

**Account states.** 423 `account_frozen`; 423 `account_closing` with `erase_at`; 401 `unauthorized` (sign in again with the device key); 401 `principal_revoked` on that sign-in (access ended); 401 `sign_in_failed` (account erased). `replace-key` errors: 409 `stale_epoch`, `account_not_frozen`, `account_key_used`, `principal_exists`, `account_busy`; 400 `bad_authorization`, `bad_replacement`.

## Client behaviour

- **Fact:** see `rules::fact`. An agent's version is always treated as proposed. Rejecting or accepting a proposal writes a new device-signed version on top.
- **Accepting** a proposal keeps its source and documents. An agent-made edit of a confirmed record leaves the confirmed version as the fact until accepted.
- **Certificates:** accept versions only from a principal with a valid cert. Versions already received from a principal before revocation stay valid; later ones are refused.
- **Revoking** writes the revocation, makes new keys for every collection the principal could read, and wraps them for the remaining principals.
- **Local database:** encrypted at rest with a random key held in `SecureStore`. The CLI uses the OS keychain, or a 0600 file with a warning when there is none.
- **Offline:** every record call works offline; pushes wait in a queue.

## Security rules (from the design review, 2026-12-23)

Assume an attacker controls the server. These override anything above that disagrees.

1. **Signed keys only.** Wrap keys for principals with `AccountKey::wrap_key` and open them with `unwrap_signed_key`. The two exceptions are symmetric and self-authenticating: the recovery copy of the account key (rule 2) and the account copy of each collection key (rule 12).
2. **Recovery.** The recovery principal's copy of the account key is made with `self_wrap_key` and opened only with `self_unwrap_key`. After any unlock, `AccountKey::sign_public()` must equal the served and the pinned key.
3. **Manifest.** Every `AccountSetup`, `AccountUpdate` and `PairingApproval` carries a new `SignedManifest` describing the state after the change.
   - The server refuses an epoch other than current + 1 with 409 `stale_epoch`. The client reloads and redoes the whole change with fresh keys; it never resends the old wraps.
   - Before signing epoch N+1, a client fully verifies epoch N and builds only on that, also after a reload.
   - Clients refuse: a lower epoch than they have seen; a different manifest with the same epoch; certs or revocations that do not match the hashes; a key whose `key_id` is not the one the manifest lists for that version; a manifest that drops or changes an earlier key id; when moving up one epoch, a wrong `previous` hash; and, after syncing, a log that does not contain the manifest's log head.
   - Certs of revoked principals stay in the manifest, so their old versions can still be verified.
   - Agents skip the log hash check and check key ids only for granted collections.
4. **Joining.** A new device shows the account fingerprint and stays unusable until the user confirms it matches the approving device (`confirm_join()`). The CLI never prints the fingerprint. It asks for the words shown on the approving device, and `anamnesis confirm "<six words>"` compares them. A joiner also checks that its cert holds exactly its own public keys and kind, for the manifest's account.
5. **Pairing keys.** Approval wraps to the exact keys checked in the preview, and never fetches the request again.
6. **Header match.** The decrypted envelope's id, collection, version, previous, version id and author must equal the signed header. An agent's version may not move a record to another collection or name a `previous` from another record.
7. **Author checks.** A version needs an author with a valid cert and suitable grant for that collection, at a log position before any revocation. `Revocation.log_hash` must match the chain. A tombstone needs a device.
8. **Purges.** A purged entry keeps its full signed header, ciphertext hash and signature. It counts only with a valid device-signed tombstone for the same account, collection and record, judged after the last page of a pull because the tombstone comes later.
9. **Seen state.** The encrypted plaintext of a version is `{"seen_epoch", "seen_manifest", "seen_seq", "seen_hash", "record"}`, where `seen_manifest` is the SHA-256 of the manifest text. In device-written versions, a head that disagrees with the reader's own chain is reported as tampering, `seen_seq` must be below the entry's own `seq`, and a higher `seen_epoch` forces an account reload; if the server still serves the older one, report it. A different `seen_manifest` for a known epoch is tampering. Ignore these fields in agent-written versions.
10. **Files.** Check `FileRef.sha256` after opening a blob. A blob has no key version: try the collection's keys, newest first.
11. **Pairing prefix.** Use `pairing_prefix`; it ignores hyphens. A prefix match is never acceptance.
12. **Account copies of collection keys.** Every version of every collection key is also stored encrypted under the account key, as a `WrappedKey` with principal `account`. Whoever unlocks the account key by passkey PRF or recovery can then read the collections. The server requires these copies at setup and at each rotation, and serves them to devices, recovery and passkey sessions, never to agents. After an unlock, a copy must exist for every version the manifest lists; report any that are missing.
13. **Stuck records.** If clients refuse the version the server holds as current, a device may write a new version whose `previous` is that refused version. Its content is based on the last good version. First reload the account and sync. Do this only for a definite failure (signature, author, grant or header), never for a missing key or cert. Keep the refused version visible to the user; a reader that accepts the skipped version shows a conflict.
14. **Queued writes.** Seal queued versions again under the current key before pushing. The server refuses a version whose `key_version` is not current with `Refused { reason: "stale_key" }`.
15. **Reserved id.** No cert, pairing or login may use the principal id `account`.

Known limits: revoking a device does not replace the account key it held (see `architecture.md`), and judging expiry on old entries relies on the server's `uploaded_at`.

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
