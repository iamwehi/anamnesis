# Round 5: fixes from the third security review (2026-12-24)

Reproducing tests: `docs/reviews/security-3-proofs.rs`. They pass while a bug is present; the regression tests assert the opposite. docs/accounts.md stays the design; this only makes it hold. Prefer the fix that removes a case over the one that adds a check. The user sees no new steps.

## Key generation (findings 1 and 9)

- The PRF wrap holds a **generation** instead of the epoch. It starts at 1 and rises by one only at "Sign out everywhere else".
- A new wrap copies the generation from the wrap that was just opened with a passkey, never from a served state.
- A phone stores the highest generation it has opened. A different account key counts only with a higher generation. Epochs no longer decide between keys. An epoch may jump: certificates, revocations and keys may only be added, whatever the number, and numbers above 2^53 are refused.
- After a restore the new generation is one above the highest that the phone has stored or opened.

## Sign out everywhere else (findings 2, 3 and 4)

Order: passkey, **hold**, then everything else, so that nothing can change under the user's hands.

1. The hold comes first. It and its passkey session last as long as the phone keeps making progress: at most 5 minutes after the last request and 60 minutes in total. While it holds, nobody else writes, uploads or deletes.
2. The phone continues from the log position it has already checked and does not read the log twice.
3. The list of what cannot be read any more is made and confirmed during the hold.
4. The request names the files that stay. The server restores those and sets all others aside for 30 days, in the same transaction.
5. Log growth has a daily limit per installation and agent, high enough for a first import and scans, so that one phone cannot make the log endless in an hour. An honest phone that reaches it waits and says so.

## Nothing lost, nothing stuck (findings 5, 6 and 7)

- A phone that has the right collection keys **repairs damaged account copies** by itself, as soon as it sees them: one copy per installation and key version, next to the others and never over them. If it cannot, signing out normally is refused with a warning.
- The server's list says under which key version each file is. A lost key is replaced by one that everybody can compute, so every phone knows its number. A phone that has a file from under a lost key uploads it again under a new ID. Files under a lost key are listed next to the unreadable records.
- Files that no record names are set aside by the sign-out itself, for 30 days. A phone that knows a record for one restores it. The app offers once to delete records that nobody can read (`unreadable_records`). The space must be free again for the owner.

## Restored server (finding 8)

After `LogChanged` and a new sign-in, the phone keeps its own revocations and tombstones, and applies them again **before** it uploads anything: ended agents and phones are ended again with new keys, and deleted records are deleted again. The app then says which accesses were ended again (`ended_again`).

If the backup is older than the last "Sign out everywhere else", the old key counts again on the server. The sign-in then gives `ServerRestored`. Nothing is uploaded, and "Sign out everywhere else" starts only when the user chooses it on a screen that says what happened. It ends everybody at the last position that the phone and the server share.

What was written after that position never counts by itself, and is never dropped silently. Phones of the user write their own entries again after their next sign-in; until then the other phones show them as proposals, like those of a thief. If a thief deleted a record after the restore, a phone that still has it writes it again under a new ID.

## Scan (finding 10)

A state such as "ruled out" counts only if every mention of the disease outside family history supports it.

## Also

Epochs near the largest number must not overflow. A forged certificate for the phone's newer identity must not avoid the second sign-in; it cannot, because certificates, revocations and keys that a phone knows must stay in every later state, and the log must contain what it has seen (test `a_forged_certificate_does_not_hide_a_restore`).
