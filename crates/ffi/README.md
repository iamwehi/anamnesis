# anamnesis-ffi

The Kotlin and Swift API.

## Round 3

| Call | What it is for |
| --- | --- |
| `state()` → also `AccessEnded`, `Frozen`, `Closing`, `LogChanged` | `LogChanged`: the server no longer shows what this device saw before. Nothing new is accepted. Say so plainly and offer to scan the device again. `AccessEnded`: this device was removed, the keys were replaced or the account is gone; offer to scan it again. `Frozen`: someone with the recovery words froze the account. `Closing`: it is being deleted. A device with records can still read and write them in all four. Never erase by yourself: this is only what the server says. |
| `delete_account()` async → `Timestamp` | Closes the account for every device at once. Returns the date on which the server erases it, in 7 days. The device keeps its records. Say first that only the recovery words can cancel it. Also works in `SignedInLocked`, within 5 minutes after the passkey sign-in; later it is `Refused`, and the user signs in again first. |
| `closing_date()` → `Timestamp?` | The date, while the state is `Closing`. |
| `cancel_deletion(words)` async | Opens the account again. After a theft offer the key replacement instead: the thief still has the keys. |
| `delete_account_now(words)` async | Erases the account at once, and this device's copy. |
| `resolve_conflict(record, mine_version_id, theirs_version_id, keep_mine)` | **Changed.** Both ids are what the user saw; `Conflict` when either has changed: show the new pair. |

### A lost or stolen device

1. Say what cannot be undone: the thief may have copied everything they could read until now.
2. Ask for the recovery words and call `begin_key_replacement(old_words)` → `String`. The account is now frozen, for everyone. The result is the new recovery words.
3. Show them and have some typed back. "Keep both sets until this is done."
4. `finish_key_replacement()` → `Reconnect`. After `Offline`, call it again. `Refused` with nothing pending: another device was faster, and the new words are void.
5. "Done. Destroy the old words." List `Reconnect.devices` to scan again and `Reconnect.agents` to connect again. `to_reconnect()` gives the list again after a restart, until `reconnect_done()`.
6. Ask the user to remove the stolen device from their Apple, Google or password-manager account. Only then offer `begin_add_passkey()`: all old passkeys are gone.
7. Offer the review: `removed_devices()`, then `changes_by(principal, since)` → `[ReviewItem]`. `Wrote` with a `before` can be undone with `restore_version(record, version_id, base_version_id)`. `Deleted` cannot.

It works on a device in the account and on a fresh one. At start, check `pending_key_replacement()`: `sent` false → go to step 3 with its `new_words`; `sent` true → step 4. Until it was sent, `cancel_key_replacement()` lifts the freeze.

### Joining again

In `AccessEnded` and `LogChanged`: `begin_join()` as on a new device, while the records stay. When `wait_for_join()` returns, `join_to_confirm()` has the six words to compare. They differ from before after a key replacement. Yes: `confirm_join()`; changes that were not sent move over. No: `cancel_join()`; everything stays as it was. An approval from another account is `Refused`. `unlock_with_recovery(words)` works too. `join_to_confirm()` also works for a new device.

### New recovery words, when the old ones are lost

This makes a new account and copies everything to it. **Never say that it helps after a theft:** that is the key replacement.

1. `begin_move()` → passkey request, `finish_move_sign_up(ceremony, credential_json)` → `NewAccount`. Show its words and have some typed back.
2. `run_move(listener)` → `MoveResult`. Long; progress goes to `MoveListener`. After any error, call it again. The device uses the old account until the copy is complete and checked, then switches. Load everything again after it returns.
3. Show `missing_files` if there are any, then `reconnect`, as in step 5 above.
4. While `has_old_account()`: offer `delete_old_account()` → erase date (7 days), or `forget_old_account()`, which keeps it on the server.

At start, check `pending_move()`: `new_words` set → show them again; nil → call `run_move`. `abandon_move()` deletes the unfinished copy.

### Reminder about the recovery words

`words_check_due(now)` is true 7 days after the start and then every 6 months. `check_words(words)` → `Bool` needs **all 24 words**. A stored hash of three or four words could be guessed, so nothing is stored: the words are compared with the account's public recovery key. This also proves that the whole paper is right. `snooze_words_check(now)` waits 7 days. When they are lost, offer the move.

## Changed in round 2

| Change | What to do |
| --- | --- |
| `accept(reviewed)`, `accept_all([Reviewed])`, `reject(id, version_id)`, `mark_error(id, version_id)` | Pass the `version_id` that was **on the screen** when the user decided, not one read again at the tap. `Conflict`: nothing was changed; show the newer version and ask again. For `mark_error` it is the version that `get` returned. |
| `SecureStore` functions throw `SecureStoreError` | Return nil from `get` only when the item is truly absent. A locked keystore or any other failure is an error. |
| `AppError.StorageUnavailable` (new) | Temporary. Offer to try again; **never offer to erase**. |
| `AppError.LocalDataLost` (new) | The database key is gone. Only now offer `erase_local_data`. |
| `pending_join()` throws | A failing store no longer looks like "nothing pending". |
| `Principal.ended` (new) | True for expired and revoked agents, which now stay in the list. Offer no revoke button for them. |
| `begin_add_passkey()`, `finish_add_passkey(ceremony, credential_json)` → `Bool` | Adds a passkey. False: it can sign in, and learns to unlock at its first sign-in on this device that gives a PRF result. |
| `passkeys()` async → `[PasskeyInfo]`, `remove_passkey(id)` async | Lists (oldest first) and removes passkeys. `unlocks`: it can open the account on a new device, not only sign in. Removing one signs out whoever used it. The last one can go too: warn that then only the devices and the recovery words open the account. |
| `replace_recovery_key()` | **Deprecated**, always `Refused`: a thief could use it to lock the user out. Remove the button. |
| `SyncStatus.problem`, `problems()` | Can now name a device whose records do not fit the log. Sync goes on. Show the text with a way to `revoke` that device; the warning stays until it is removed. |
| `check_ins_for_day(day, time_zone, now)` → `[CheckIn]` | Symptom check-ins planned for a day, with `logged`. |

## Added in round 1


| Call | What it is for |
| --- | --- |
| `confirm_join()` async | After `wait_for_join`, `join_to_confirm()` is not nil: show the six words and ask the user to compare them with the approving device. Yes: `confirm_join()`, and the state becomes `Ready`. No: `cancel_join()`. When `SignedInLocked` and `join_to_confirm()` is nil, the device needs the recovery key or another device instead. |
| `pending_join()` → `String?` | The code of a request that still waits, also after the app was killed. When it is not nil at start: show it again and call `wait_for_join()`. |
| `cancel_join()` | Forgets the pending request. A running `wait_for_join()` returns an error at once: ignore it when you cancelled. |
| `Answer.supported` | False when the records do not answer the question; `text` then says so. |
| `accept_all` → `[Record]` | Accepts proposals in dependency order, all or nothing. |
| `missing_references(id)` → `[String]` | Records that must be accepted first. `accept` answers `Refused` while there are any. |
| `problems()` → `[RecordProblem]` | Versions that are kept but not trusted. A new version by the user settles one. |
| `export_ips_for(now, patient)` | `IpsPatient` holds a name and birth date, typed at export and never stored. |
| `needs_exact_start(regimen)`, `has_low_coverage(summary)` | Top-level functions from the core. |
| `erase_local_data(data_dir, secure)` | Top-level. Only after `LocalDataLost`. Ask the user first. |

## Good to know

- **`ChangeListener.on_change`** comes only after a real change. A sync that brings nothing new, or fails again in the same way, does not call it, although `last_synced` moves.
- **QR text** from `begin_join` is the plain code, `XXXX-XXXX-XXXX-XXXX`. Show it as text too, for typing.
- **Passkeys:** pass the platform's full answer JSON, with `clientExtensionResults.prf.results.first` as base64url when there is one. It is removed before anything is sent.
- **Collections:** a record cannot move to another one. Turn that field off when editing.
- **Scan:** the first proposal is a new version of the document itself, with its title, date and text.
- **Editing a record while a proposal waits on it** settles the proposal; it stays in the history.
- **Blocking:** calls that are not `async` read or write the local database. They are quick, but keep them off the main thread.
- **Backups:** leave the data folder out of cloud and device backups. The database key does not leave the device, so a restored database cannot be opened.
- **Server address:** `https://` only, except for this machine, and `http://10.0.2.2` in debug builds.
