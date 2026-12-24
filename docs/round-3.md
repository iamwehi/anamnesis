# Round 3: recovering from a stolen device

> **Changed on 2026-12-24:** accounts use passkeys only. [accounts.md](accounts.md) wins where this document disagrees.

Status: design ready to build, 2026-12-23, except the two points marked **waiting for the user** in section 9. It adds to `contracts.md` and `round-2.md` and wins where they differ. Apart from the crypto functions in section 3, nothing here is built or tested yet.

**Goal:** after a device is stolen while unlocked, the user can lock the thief out of everything written from then on, without starting a new account.

**Method:** the user's recovery words freeze the account. A device the user holds then makes a new account key and new recovery words. Nothing else carries over: other devices are scanned again, agents reconnect, and passkeys are removed. The new account key signs the certs of all old authors again, so clients check the result with the rules they already have.

Terms: **AK1** and **AK2** are the old and new account keys. **R1** and **R2** are the old and new recovery keys.

## 1. Threat model

| The thief may have | The thief lacks |
| --- | --- |
| AK1 and every collection key so far | The recovery words, so R1 |
| The stolen device's own keys and sessions | The keys of the user's other devices |
| A synced passkey and its PRF output, and any passkey the stolen phone still receives | A device the user holds |
| Devices, agents and passkeys they added before the user acted | |
| Possibly the server's help | |

What the replacement gives:

- **Honest server:** the thief loses all access when the account is frozen, and nothing they hold works afterwards.
- **Server that helps the thief:** neither can read anything sealed under the new keys, and neither can add a device or a cert to the new state. The limits are in section 8.

Whoever has the recovery words has the account. Nothing here protects against stolen words.

## 2. Rules that always apply

These hold for every account, not only during a replacement.

1. **The recovery key is fixed.** After `PUT /account`, neither `/account/update` nor a pairing approval may add or revoke a `Recovery` principal. Only a key replacement changes it.
2. **Clients check that too.** They refuse a state without exactly one `Recovery` cert, one with that cert revoked, and one whose recovery key changed under the same account key.
3. **One bad version never stops sync.** When a device-written version has false `seen_*` values, keep it as refused, show a lasting warning, and go on.
4. **No backdated revocation.** The server refuses a revocation whose `log_seq` is below that principal's last log entry, with 409. An honest client reloads and tries again.
5. **Key versions are capped.** Normal rotation stops at 1,000 versions per collection. A key replacement may go one above, so a thief cannot use up the room first.

Rules 1, 3 and 4 fix problems in today's code. Do them now. Until the replacement flow exists, hide "new recovery words" in both apps.

## 3. Wire additions

```
KeyReplacement {
  account_sign_public: B64,            // AK2
  certs: Vec<SignedCert>,              // all signed by AK2
  revocations: Vec<SignedRevocation>,  // all signed by AK2
  wrapped_keys: Vec<WrappedKey>,
  manifest: SignedManifest,            // signed by AK2
  authorization: B64,                  // signed by R1
}
```

**`authorization`** is an Ed25519 signature over `enc("anamnesis/v1/sig/replace-key", ...)`, with these fields in this order:

1. account ID, as UTF-8
2. AK1 public key, 32 raw bytes
3. AK2 public key, 32 raw bytes
4. SHA-256 of the exact new manifest text, 32 raw bytes

The manifest covers the rest: epoch, hash of the old manifest, certs, revocations, key IDs and log head. The crypto crate has `PrincipalSecret::sign_key_replacement` and `verify_key_replacement`. No existing format changes.

| Route | Auth | Effect |
| --- | --- | --- |
| `POST /account/freeze` | recovery | Freezes the account; ends all other sessions; deletes its pairings and its open passkey ceremonies → 204. Safe to repeat |
| `DELETE /account/freeze` | recovery | Lifts the freeze → 204 |
| `POST /account/replace-key` | recovery, while frozen | `KeyReplacement` → 204 |
| `GET /versions` | also recovery | Unchanged reply, all collections |
| `GET /passkeys` | device | → id, name, created, last used |
| `DELETE /passkeys/{id}` | device | Removes the passkey, its PRF wrap and every session it created. The last one may go too, after a warning in the app |

**While frozen**, only recovery sessions work. Everything else gets 423 `account_frozen`, including new passkey sign-ins, device and agent logins, and the Tinfoil relay. Check this inside the account lock, so requests that are already running are caught. A freeze never expires, because the thief would wait for that.

## 4. Replacing the account key

### 4.1 Who does it

Any device the user holds: one that is already in the account, or a fresh one. Both act as a new principal with new keys, and use the recovery session for every call until the end. So there is one code path.

### 4.2 Order on screen

1. Say what cannot be undone (section 8).
2. Ask for the recovery words, then freeze.
3. Show the new words and have some of them typed back. Say: "Keep both sets until this is done."
4. Replace.
5. "Done. Destroy the old words."
6. List the devices to scan again and the agents to reconnect.
7. Ask the user to remove the stolen device from their Apple, Google or password-manager account, and to delete the old passkeys there.
8. Only after they confirm that, offer to add a passkey.
9. Offer the review in section 6.

If the user stops after step 2, the account stays frozen. The app says so, and offers to continue or to lift the freeze with the words.

### 4.3 Client steps

1. Derive R1 from the words, log in with it, and freeze.
2. `GET /account`. Open AK1 with `self_unwrap_key` only; its public key must equal the served one. Verify the manifest, certs and revocations under it. A device already in the account also compares with its last known manifest and recovery key. If they do not follow, stop and report tampering.
3. Pull the whole log. Check the hash chain, that it contains the old manifest's log head, and every signature. Collect the head and the set of authors. Do not judge content here.
4. Open the account copies of the three known collections. Where a listed version is missing, does not open, or has the wrong key ID, use a new random key in its place. Versions sealed under the lost key stay unreadable. Leave out unknown collections.
5. Make AK2, R2, a device principal with new keys, and one more key version for each collection.
6. Build the request, all of it under AK2:
   - **Certs:** one for each author in the log, with every field unchanged; one for the new device; one for R2. Leave out old principals that wrote nothing, and R1.
   - **Revocations:** one for each author in the log. If it was already revoked, keep its `revoked_at`, `log_seq` and `log_hash`. Otherwise use the current log head.
   - **Wraps:** an account copy of every key version (`wrap_collection_key`); AK2 and every key version for the new device (`wrap_key`); AK2 for R2 (`self_wrap_key`).
   - **Manifest:** epoch + 1, `previous` = hash of the old manifest, log head = the current head.
7. Save the exact request, AK2 and the new device's keys in the secure store. Then send.
8. Settle the result:
   - **204:** done.
   - **No answer:** log in with the new device's key. If that works and the served account key is AK2, it is done. If not, log in with R1 and send the same bytes again.
   - **409:** go back to step 2 with new keys. Keep R2 if the user has already written it down.
   - **R1 refused and the new device unknown:** another device was faster (section 7).
9. Adopt the new state. Clear the local copy except unsent versions, then sync from the start with the normal checks.
10. Write the unsent versions again as this device, on top of the current ones. If the record changed meanwhile, show a conflict.
11. Remove the saved request.

### 4.4 Server checks

In one transaction, under the account lock:

1. The session belongs to the current recovery principal, and the account is frozen.
2. `authorization` verifies with the **stored** recovery public key and the **stored** AK1.
3. AK2 was never used by this account.
4. The manifest verifies under AK2: same account, epoch exactly + 1, `previous` = hash of the stored manifest, log head = the server's head.
5. Certs are exactly: every distinct author in the log (versions, purges and deletions), one new device, and one recovery principal with a new key. Old authors' certs equal the stored ones in every field; an expired one is allowed here. New principal IDs were never used.
6. Revocations are exactly one for each old author, at its stored position if it was already revoked, otherwise at the current head.
7. The manifest lists the three known collections, each with exactly one more version than before, and there is an account copy for each version. The wraps are exactly those in 4.3 step 6.
8. The manifest's cert and revocation hashes match the request.

A manifest that no longer fits (check 4) gets 409 `stale_epoch`. Any other failure changes nothing.

`verify_next_manifest` checks both manifests with one key, so it does not fit here. Leave it as it is, and use `verify_signed_manifest` with AK1 for the stored manifest and AK2 for the new one, plus the checks above.

Then, still in the same transaction: replace all principals, wraps and account copies; delete all passkeys, PRF wraps, sessions, pairings and ceremonies; store AK2 and `authorization`; keep AK1's public key in the list of used ones; lift the freeze and any pending deletion.

This route needs its own size limits: the account may hold 2,000 certs and 1,001 versions of each collection key.

### 4.5 Other devices and agents

- A device whose access ended gets a sign-in error. It shows "Access ended. Scan this device again", keeps its records and unsent versions, and never erases by itself.
- It rejoins by normal pairing as a new principal, so the client must allow pairing while the old membership is still stored. Only after the user confirms the six words, and only if the account ID is the same, does it do steps 9 and 10.
- The six words change, because they come from the account key. A server's claim that keys were replaced is only a message; trust comes from the six words.
- Agents run `anamnesis connect` again.

New and rejoined devices use `verify_state`, `judge` and `verify_next_manifest` unchanged, apart from rule 3 in section 2. Every cert they see is signed by AK2, and every old author is cut off at the old head. So certs and versions the thief makes later, and forks signed by AK1, are refused.

## 5. Account deletion

**Waiting for the user: the 7 days, and that deletion locks at once.**

- Deletion by a device, or by a passkey session under 5 minutes old, freezes the account at once and erases it after 7 days. Meanwhile other callers get 423 `account_closing` with the date.
- Only the recovery words can cancel it, or make it immediate.
- It cannot be started while the account is frozen by the recovery key.
- The recovery key can take over a pending deletion and replace the keys. The deletion is then cancelled.
- The erase job takes the account lock and checks the state again before it erases.
- Other devices keep their local copy and show the date. They do not erase it.
- Someone without the words cannot cancel. The screen says so before they confirm.

## 6. Review after a theft

List every record that the removed devices wrote or deleted since a date the user picks, and let them restore an earlier version of an edited record. Refuse nothing automatically: the upload times are the server's word, and the user may have written some of it. This needs no wire change.

## 7. Special cases

- **Only a synced passkey, no words.** The user cannot be told apart from the thief, so offer no replacement. They can sign in, revoke the stolen device, start a new account, copy their records over and delete the old one.
- **Two devices replace the keys at once.** The first to commit wins. The second one's words stop working, and it shows "Keys were already replaced. Scan this device again". The new words shown on the second device are void, and it must say so.

## 8. Limits the app must state

- The thief keeps whatever they could read before the freeze.
- Deleting single records takes effect at once and cannot be undone. The 7 days cover only the whole account.
- If the server helps the thief:
  - A device that was not scanned again still writes where the thief can read.
  - Using the old words or an old passkey later can lead back to the old account state. That is why the user destroys and deletes them.
  - The server can still withhold or leave out records, as `architecture.md` says.

## 9. Not in version 1

- **Waiting for the user: changing lost recovery words.** Without the old words there is no safe way, because a thief with an unlocked phone could do the same. Someone who loses their words needs a new account. An alternative with a waiting period needs its own design.
- Devices or agents that stay without a new scan. The stored `authorization` leaves room for this later.
- A passkey made during the replacement.
- Undo for deleted records.

## 10. Flaws in the first draft

Do not bring these back.

| Draft | Attack | Now |
| --- | --- | --- |
| The server checks "the recovery cert it holds" | The thief uses AK1 to replace the recovery key first | Rules 1 and 2 in section 2 |
| The same recovery words stay | A hostile server replays the old recovery copy, and the next recovery ends under AK1 | Every replacement makes new words |
| Changing only the recovery key | The old words still open the old copy of the account key | Not offered; replace all keys |
| A new passkey in the same flow | It syncs to the stolen phone, and its PRF output opens AK2 | No passkey until the user has removed the stolen device from their account |
| Every device that stays gets AK2 | The thief added a device named like the user's | Nothing stays; scan again |
| One atomic request, no freeze | The thief keeps changing the account, so the request is always stale | Freeze first |
| All sessions end | A pairing or passkey ceremony that is already open finishes afterwards | The freeze and the replacement delete both |
| Other devices judge a succession | Two account keys to verify, and forks for devices that were offline | AK2 signs the old certs again; devices rejoin with the six words |
| Old certs count if the old manifest lists them | Every client needs a second set of checks for old authors | Old authors get AK2 certs, revoked at the old head |
| Old keys must all open | The thief signs a rotation whose copies do not open, and blocks recovery | Missing keys get a random stand-in |
| 72-hour wait to change the recovery key | The thief starts it, cancels the user's, or revokes the devices that would show it | Dropped |
| The last passkey must stay | Pointless: devices and words work without one | It may be removed after a warning |
| No plan for an interruption | AK2 is lost after the server has already switched | The request and keys are saved before sending |

## 11. Tests that must exist

Server, with a real database:

- AK1 cannot add or revoke a recovery principal, through an update or a pairing.
- While frozen, each kind of session except recovery gets 423, including a request that started before the freeze.
- A pairing or passkey ceremony opened before the freeze cannot finish after it.
- For each check in 4.4, a request that breaks only that check is refused and changes nothing.
- After a replacement, R1, old device keys, agents, passkeys and session tokens all fail.
- The erase job does nothing when the deletion was cancelled a moment before.

Client:

- A member and a fresh device can each replace the keys, and both read all old records afterwards.
- The same works after the thief revoked every other device, added devices, signed a rotation that does not open, and wrote a version with false `seen_*` values.
- The connection is lost before and after the server commits, and the app is killed at both points. The account is never lost.
- Unsent versions survive on the replacing device and on a rejoined one.
- A state signed by AK1 is refused after the replacement.
- A device that rejoins a different account does not move its unsent versions there.

## Decisions (2026-12-23)

The user asked the lead to choose the best experience. These settle everything marked "waiting for the user" above.

1. **Lost recovery words: move to a new account, automated.** Settings offers "Get new recovery words" on any unlocked device. It never changes the old account's recovery key (that rule stands). Instead the app:
   - registers a new passkey and account, and shows and checks the new words;
   - copies every record with its full history, dates, sources and files, written by this device; proposals and conflicts are kept as they are;
   - can be interrupted and resumed, and compares counts and file hashes before it calls the copy complete;
   - then lists the devices to scan again and agents to reconnect;
   - only after that offers to delete the old account, which follows rule 2. Until then the old account keeps working.

   A thief who does this gets only a copy of what the phone could already read, and cannot lock the owner out. Screens must not promise that it helps after a theft: that is the key replacement, which needs the old words.
2. **Deletion** locks the account at once and erases it after 7 days. The recovery words can cancel it or make it immediate.
3. **Preventing lost words:** the app asks for a few of the words again after 7 days, then every 6 months. It can be snoozed, and it leads to 1 if they are lost.

Build order: urgent fixes, final round 2 tests, passkey list, key replacement, deletion delay, move to a new account.

## App-facing API (FFI) for round 3

The client builder publishes these first, compiling. Long steps report progress and resume after the app is killed.

- **State:** `SessionState` gains `AccessEnded`, `Frozen`, `Closing`. `closing_date() -> Option<Timestamp>`. A device in any of these keeps its data readable and never erases by itself.
- **Stolen device:** `begin_key_replacement(old_words)` freezes and returns the new words; `finish_key_replacement()` runs after the user has typed some of them back; `pending_key_replacement()` says where to resume; `cancel_key_replacement()` works only before the request is sent, and lifts the freeze. The result lists the devices to scan again and the agents to reconnect.
- **After a theft:** `changes_by(principal, since) -> Vec<ReviewItem>` lists what a removed device wrote or deleted, with restore for edits.
- **Rejoin:** `begin_join` works while an ended membership is stored. Unsent changes move over only after the six words are confirmed, and only for the same account id.
- **Deletion:** `delete_account() -> Timestamp` (the erase date) keeps local data. `delete_account_now(words)`, `cancel_deletion(words)`. After a theft the apps offer the key replacement, never "cancel deletion".
- **New account for lost words:** `begin_move() -> PasskeyRequest`, `finish_move_sign_up(..) -> NewAccount`, `run_move(listener)`, `pending_move()`, `abandon_move()`. The old account stays active until the user deletes it.
- **Words reminder:** `words_check_due(now) -> bool`, `check_words(positions, words) -> bool`, `snooze_words_check(now)`. The words are never stored: keep only what is needed to check typed words slowly and safely, or require all 24 if a partial check cannot be made safe.
