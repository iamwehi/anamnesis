# Round 6: fixes from the fourth security review (2026-12-24)

Tests: `docs/reviews/security-4-proofs.rs` (a1 to d1 pass while a bug is present; e1 to e4 are regression tests to take over) and `security-3-proofs-adapted.rs`. This wins over round-5.md. **Remove mechanisms where possible.** Each round so far found its worst bugs in what the round before had added.

## 1. Lost keys (critical, d1)

No key that anyone can compute. The signed manifest lists lost versions explicitly, and nothing is encrypted under them. "Sign out everywhere else" must succeed from **every** state that someone with the old keys can produce, in every collection: it never copies something from the old state that can make the new state invalid. Test it with generated hostile states, not only with the one from the review.

## 2. A restored server (b1, b2, b3, b4)

Proposal, to be checked by the client builder: after `LogChanged`, the new sign-in **is** a "Sign out everywhere else". The account gets new keys; other phones sign in again with the passkey, and AI agents are connected again. Then these can go: revocations at an earlier position, the search for the last common position, new ids computed from the account key, applying old revocations again, and entries after a cut-off as proposals.

What must hold: whatever an honest phone wrote and still has comes back when it signs in again, as after every sign-out. Records that the user deleted stay deleted. Nothing that an ended phone or agent wrote is taken over silently. If a record exists only on the server, and was written by someone whose access has ended, it is listed for the user with its origin.

## 3. Files named only by older versions (a1)

At the sign-out, files of the current version and of waiting proposals stay. Files that only older versions name are shown with their document and size, and the user decides; without an answer they stay. A document version that was refused for a rule never makes a file vanish without a word.

## 4. "Ruled out" (c1)

Accept only a plain sentence that ends after the state. Anything after it (a time, "but", "since", "at") gives Unknown with the note. No longer word lists. Look at "no known allergies" and stopped medicines in the same way.

## 5. Time

A new phone that signs others out continues reading the log where it stopped, also in a new session.

## Decided while building

- A lost key version is `null` in the signed list of keys. Only "Sign out everywhere else" can add one.
- After a restore, that request may end access at an earlier position: the last one that the phone doing it had checked in both logs. An ordinary sign-out always ends it at the end of the log, also after months offline.
- A deletion after that position does not count, and the server frees the record's ID in the same request. So a record comes back under its own ID, with nothing to move or rename. Deletions up to that position stay, and so do those that the phone knew.
- What others wrote after that position is listed with author and time (`late_entries`). The user keeps or deletes one at a time.
- `LogChanged` and an older account state now both lead to `ServerRestored`. The list of who was ended again (`ended_again`) is gone: everyone is.
- Known limit: a deletion that another phone made after the restore counts only when that phone signs in again. If it is lost, the record is back and can be deleted again.
- Known limit: a file that only an older version names and that the user deleted comes back if a phone that is new to the account signs everyone else out within the 30 days that the server keeps it. It is offered again then.
- Known limit: such a file is not uploaded again by a phone if the server lost it. It stays on that phone.
