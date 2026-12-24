# Round 4: fixes from the second security review (2026-12-24)

> **Changed on 2026-12-24:** accounts use passkeys only. [accounts.md](accounts.md) wins where this document disagrees.

Reproducing tests: `docs/reviews/security-2-proofs.rs`. They pass while a bug is present; the regression tests must assert the opposite.

| # | Severity | Problem | Owner | Required result |
| --- | --- | --- | --- | --- |
| 1 | high | Key replacement destroys records this phone can read, when a thief stored a false account copy of a key | client | Use this device's own keys too. Never delete a local version that did not arrive in the new state. If anything still cannot be read, say so before the final step. `absorb_state` checks the account copies and warns |
| 2 | high | Key replacement deletes the last copy of a scan that a thief removed from the server | client, server | Keep local files, check them against the server, upload the missing ones. The server keeps deleted blobs for 30 days; the recovery key can list and restore them. Purging for good still erases as promised |
| 3 | medium | A chat search shows which records have a hidden sensitive link | client | Search only the stripped record |
| 4 | medium | Sensitive words from an earlier answer outlive approval and deletion | client | An answer inherits the sources and the sensitive mark of every past message that was sent with it |
| 5 | medium | A stolen device makes the phone withdraw its own imported days | client | Automatic withdrawals are marked, listed in the review and restorable; they never block a new import |
| 6 | medium | A move leaves refused changes behind without a word | client | `MoveResult` lists them, and the old account cannot be deleted from the app before the user has seen them |
| 7 | low | An import overwrites an accepted correction | client | Overwrite only what the importer itself wrote last |
| 8 | low | A scan can call an active disease ruled out | ai | `ruled_out`, `resolved` and `in_remission` need supporting words near the name; otherwise leave it unknown, with a note |
| 9 | low | After a move, an agent's proposal looks like the user's own | client | The original author's name and kind stay visible |

Also to settle: the three unconfirmed points of the review (missing account copies from a hostile server during a replacement; a waiting agent edit that blocks imports of that day; refused logins after a replacement was sent). Reproduce each, then fix it or show why it cannot happen.

**Busy database.** A wait of more than 10 seconds for a database connection is reported as 500 `internal`. It should be 503 `busy` with `Retry-After`, and the client should treat it as temporary.
