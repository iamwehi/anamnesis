# Round 2: fixes and gaps (2026-12-23)

This adds to `contracts.md` and wins where they differ. The proofs of the review findings are in `docs/reviews/security-1-proofs.rs`; turn each into a regression test that asserts.

**Build directory:** disk is short, so all Rust builders share one: `CARGO_TARGET_DIR=target-client CARGO_BUILD_JOBS=3 cargo gc ...`. Waiting for its lock is normal. Do not create other target directories, and do not run `--unused` or delete anything in it.

## Contract changes

**Core**
- `Envelope.first_recorded_at: Timestamp`: when version 1 of the record was written. Every later version repeats it; `validate` checks that. Planning from vague dates uses it, not `recorded_at`.
- `Certainty::Unknown` is added.
- A number without a unit, such as INR, has the unit `"1"`. Doses may not use it. Screens and summaries show no unit for it.
- `rules::check_ins_for_day(day, time_zone, now, view) -> Vec<CheckIn>` with `CheckIn { symptom, name, planned_for, approximate, logged: bool }`, using the same schedule rules as doses.

**FFI**
- `Reviewed { id, version_id, edited: Option<Body> }`.
- `accept(reviewed)`, `accept_all(Vec<Reviewed>)`, `reject(id, version_id)`, `mark_error(id, version_id)`. A version that is no longer the newest gives `Conflict` and changes nothing.
- `SecureStore.get` returns `Result<Option<Vec<u8>>, SecureStoreError>`: None only when the item is truly absent. The same holds for `set` and `remove` failures. A temporary failure never leads to an offer to erase.
- `check_ins_for_day(day, time_zone, now)`.
- `begin_add_passkey() -> PasskeyRequest`, `finish_add_passkey(ceremony, credential_json) -> bool`; true when the new passkey can also unlock by PRF.
- `delete_account()` also works when signed in with only a passkey.
- `Principal.ended: bool`, for expired and revoked agents.

**Server**
- `POST /passkey/add/start` and `/finish`: device session. The PRF wrap then follows through `/account/update`.
- `DELETE /account` also accepts a passkey-only session less than 5 minutes old.

## Security fixes

| # | Problem | Owner |
| --- | --- | --- |
| 1 | An agent's `blob_id` can become `DELETE /v1/account` | client; core also requires UUID blob ids |
| 2 | Deleting a junk document destroys another document's file | client |
| 3 | Accept can confirm a version the user never saw | client, then apps |
| 4 | Large parallel account updates stall the server | server |
| 5 | Expired agents keep working keys and vanish from the list: revoke and rotate at the next device sync | client |
| 6 | Server error text reaches the agent as trusted output: map known codes to fixed local texts | client, ai (CLI) |
| 7 | A device can sign a stale manifest for a known epoch | client |
| 8 | The rate limiter can lock out new visitors | server |
| 9a | Panic on malformed passkey options | client |
| 9b | Secure store failures look like missing keys | client, apps |
| 9c | Apps say the agent shows the six words; it should say "Give these six words to the agent" | apps |
| 9d | Blob quota is checked after the upload, with no cap on parallel uploads | server |
| 9e | Names can hide bidirectional and zero-width characters | client, server |
| 9f | Purged rows are saved before their tombstone is seen | client |
| 10 | Hostile tests pass without `may_write`, `header_fits` or the expiry check. Fix them, assert the problem text, then remove each check in `judge()` and each manifest check in turn to prove a test fails | client |

## Android launch crash (confirmed on the emulator, 2026-12-23)

The real app dies with SIGILL while loading `libanamnesis_ffi.so`. OpenSSL 4.1 (vendored for SQLCipher) sees `sve2` in the CPU features and runs an SVE instruction without checking for `sve`. The emulator on Apple M5 reports `sve2` and no `sve`. Starting the process with `OPENSSL_armcap=0x7d` avoids it, which confirms the cause.

Fix (android): before the library loads, when the CPU reports `sve2` but not `sve`, set `OPENSSL_armcap` with `Os.setenv`, using only features the CPU reports. Leave every other device alone. Remove it when OpenSSL fixes the check.
