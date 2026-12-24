# anamnesis-ffi

The Kotlin and Swift API.

## Accounts

Spec: `docs/accounts.md`. A passkey is the only key: no words, no approval by another phone, no device list.

| Call | What it is for |
| --- | --- |
| `begin_sign_up()` → request, `finish_sign_up(ceremony, credential_json)` → `PasskeyStep` | `Done`, or `Confirm(request)`. |
| `begin_sign_in()` → request, `finish_sign_in(ceremony, credential_json)` → `SessionState` | One flow for a new phone, for a phone in `AccessEnded` or `LogChanged`, and to confirm a protected action. |
| `begin_add_passkey()` → request, `finish_add_passkey(ceremony, credential_json)` → `PasskeyStep` | Protected. For another kind of phone. |
| `check_sign_out_everywhere_else()` → `[UnreadableRecord]` | Protected. What nobody can read any more after the next call. Usually empty. |
| `sign_out_everywhere_else()` | Protected. Ends the access of all other phones, agents and passkeys. |
| `cancel_sign_out_everywhere_else()` | Call it when the user goes back after the check. |
| `unreadable_records()` → `[UnreadableRecord]` | Records that this phone cannot read. For the one offer to delete them. |
| `late_entries()` → `[LateEntry]`, `keep_late_entry(version_id)`, `discard_late_entry(version_id)`, `late_entry_file(version_id, index)` → bytes | What others wrote after their access had ended. Only after a restored backup. See below. |
| `older_files()` → `[OlderFiles]`, `delete_older_files(document)` | Files that only older or refused versions of a document name. For one offer after a sign-out. |
| `delete_account()` → `Timestamp`, `keep_account()`, `closing_date()` | The first two are protected. |
| `sign_out(lose_unsent)` | Ends the access of this phone and erases it. |
| `state()` | `NoAccount`, `Ready`, `AccessEnded`, `Closing`, `LogChanged`. |

**`Confirm(request)`:** some passkeys show only when they are used whether they can protect the records. Say "One more confirmation", show the platform's **sign-in** sheet (not the one that makes a passkey) with `request.options_json` at once, and call the same `finish_...` again with `request.ceremony` and the answer. If the user cancels, start over with `begin_...`: nothing was stored.

**Protected calls** work for 5 minutes after `finish_sign_in`, also after a sign-up. Otherwise they throw `PasskeyNeeded`: run the sign-in and call the same again.

| Error | What to do |
| --- | --- |
| `PasskeyNeeded` | See above. |
| `PasskeyUnsuitable` | "This passkey cannot protect your records. Choose another password manager or phone." No account was made, and nothing was added. |
| `OthersMustSignOut(message)` from `finish_sign_in` | Too many phones, or damaged keys. The sign-in counts: offer "Sign out everywhere else" right there. It lets this phone in. For damaged keys say first: "If you have another phone with the app, open the app there once, and then try again." That phone repairs them, and nothing is lost. |
| `ServerRestored` from `finish_sign_in` and `finish_add_passkey` | The server went back to an older copy. Phones and agents whose access had ended have it again. The sign-in counts. Show a screen of its own with one button, "Sign out everywhere else", and never start it without the user. Until then nothing is uploaded, and the records on this phone stay. |

**States:** in `AccessEnded` and `LogChanged` the records on the phone stay readable and writable. Show "Sign in again"; changes that were not sent move over by themselves. In `Closing` show the date and "Keep my account": sign in, then `keep_account()`. Never erase by yourself: a state is only what the server says.

**Sign out everywhere else:** say first that all other phones, agents and passkeys lose access. Then sign in, `check_sign_out_everywhere_else()`, and if the list is not empty: "Another of your phones may still be able to read these. If so, do this there." Then `sign_out_everywhere_else()`, and offer to add a passkey. `Refused` when the list was not fetched. After `Offline` it may have happened: sign in and call it again.

- **The other phones wait from the check on:** they cannot send anything until the sign-out is done, or until 5 minutes after the last request. So when the user goes back, call `cancel_sign_out_everywhere_else()`.
- **In the background, or without a connection:** call the same function again when the app is back. It continues where it was, or throws `PasskeyNeeded` when too much time has passed. Then sign in and start again with the check.
- **Unreadable records:** after a sign-out for which the user confirmed a list, show `unreadable_records()` once: "Nobody can read these any more. Delete them?" Say that another phone of the user may still have them and that deleting is final there too. Delete with `delete_forever(record)`.
- **`UnreadableRecord.versions == 0`** in the list: the record itself can be read, but a file of it is lost. Say "a file of ..." there. These are not in `unreadable_records()`. Another phone that still has the file uploads it again.
- **A restored server** (`LogChanged`, or `ServerRestored` from any state) has only one way on: "Sign in again", then the `ServerRestored` screen, then "Sign out everywhere else". Say: "The server went back to an older copy. Everyone whose access you ended has it again. Sign out everywhere else to end that. Nothing on this phone is lost. Your other phones sign in again with your passkey, and you connect AI agents again."
- **After that sign-out**, and whenever `late_entries()` is not empty, show the list "Added while the server was out of date". For each: the content, who (`agent_name`, or "one of your phones, or a stolen one"), when (`at`), and what counts now (`current`). It can be opened; get the pages of a document with `late_entry_file`, never with `document_file`, which gives the pages of the version that counts. Two actions, each for one entry: "Keep" and "Delete" (ask first). After "Delete", read the list again: an older late version of the same record can appear in its place. No "keep all". Say that the user's other phones bring back their own entries when they sign in again, so it is best to do that first. They are not in `proposals()`.
- **After any sign-out of everyone else** offer `older_files()` once: "Older versions of 'Scan' have 20 files (3 MB) that you no longer see. Delete them?" Without an answer they stay.
- **`state()` goes back to `Ready` by itself** when the server shows the right log again at a later sync.

**Daily limit:** after very many entries on one day, `sync_status()` has a `problem` that says that the rest goes out tomorrow. Nothing is lost and nothing is to be done.

**Sign out:** call `sign_out(false)`. `Refused` or `Offline`: some changes, or the only good copy of an encryption key, are only on this phone, and nothing was erased. The message says which. Ask, then `sign_out(true)`.

### Agents

`preview_pairing(code)` → `PairingPreview`, `approve_pairing(pairing, grants, expires_at)`, `decline_pairing(pairing)`, `agents()` → `[Agent]`, `end_agent_access(id)`. After the approval show `fingerprint()`: six words that the user types into the agent. Agents with `ended` stay in the list; offer no button for them.

### Removed and changed

- **Removed:** recovery words (`NewAccount`, `unlock_with_recovery`, `replace_recovery_key`, `words_check_due`, `check_words`, `snooze_words_check`), `SignedInLocked`, `Frozen`, the key replacement (`..._key_replacement`, `to_reconnect`, `reconnect_done`, `restored_files`), the review (`removed_devices`, `changes_by`, `restore_version`), the move (`..._move`, `left_behind`, `left_behind_seen`, `..._old_account`), pairing of phones (`begin_join`, `pending_join`, `cancel_join`, `join_to_confirm`, `wait_for_join`, `confirm_join`), `passkeys`, `remove_passkey`, `delete_account_now`, and all their types.
- `AppCore(data_dir, server_url, secure)`: no device name.
- `principals()` → `agents()`, `revoke(id)` → `end_agent_access(id)`, `cancel_deletion(words)` → `keep_account()`, `sign_out_and_erase()` → `sign_out(lose_unsent)`.
- `Proposal.agent_name`: nil when it came from a phone of the user, such as a scan. It replaces `author_name` and `author_is_agent`.
- `importer()` → `Importer(id, is_this_device)?`. Nil also when the phone that imported has lost its access.
- `PairingPreview` has no `is_agent`. `UnreadableRecord` has no author.

## Chat

Spec: `docs/chat.md`. What may be sent is decided in `crates/client/src/gate.rs`.

| Call | What it is for |
| --- | --- |
| `chats()` → `[ChatInfo]`, `start_chat()` → id, `rename_chat(chat, name)`, `delete_chat(chat)`, `delete_all_chats()` | `ChatInfo.name` is nil until the user gives one: show a general title with the date. |
| `chat_messages(chat)` → `[ChatMessage]` | Oldest first. When the last one is from the user, it has no answer: call `pending_approval`, and if that is nil, offer `retry_message`. |
| `send_message(chat, text, listener)` async → `ChatTurn` | `Answer(message)`, `NeedsApproval(request)` or `Stopped`. The message is stored before anything is sent. |
| `retry_message(chat, listener)` async → `ChatTurn` | Answers the last message when it has no answer: after an error, a stop or a restart. |
| `answer_approval(request, allowed, scope)` async → `ChatTurn` | `allowed` holds **version ids**, the ones left ticked. Empty means "Don't share". `scope`: `ThisAnswer` or `ThisChat`. It can return `NeedsApproval` again, for other records. |
| `pending_approval(chat)` → `ApprovalRequest?` | The question that still waits, when a screen is made again. Nil after a restart. |
| `stop_message(chat)`, `close_chat(chat)` | `close_chat` also ends all approvals of the chat. Call it when the user leaves the chat. |
| `emergency_note(message)` → `String?` | Top-level. A fixed sentence for words of an emergency. Show it at once, also when there is no network. |
| `ChatListener.on_progress(progress)` | For fixed sentences in the app's own words. |

- **Errors:** `Offline`; `Refused` (daily limit, or this device may not); `Attestation` (the AI service could not be verified, and nothing was sent); `Conflict` (the records or the approval changed meanwhile: offer to try again).
- **What is asked for:** the exact version of every sensitive or raw wearable record that a search would return, also when a general record is about one (an entry of a sensitive symptom) or is found only through one (a medicine by its sensitive reason). An approval ends after an hour without a message, on `close_chat`, and on a restart. After "Don't share", nothing more is asked for the same message.
- **Approval screen:** show every item: `title`, `kind`, `date` ("2026", "2026-03", "2026-03-21"...) and `earlier` ("earlier version"). There can be up to 100, so offer "all" and "none". If the app lock is on, unlock before `answer_approval` with a non-empty list.
- **`withheld`:** say that the answer may be incomplete because some records were kept private. The AI is not told.
- **Deleting a record** deletes the answers that used it, so an answer can disappear. `on_change` is called.

## Records

| Call | What it is for |
| --- | --- |
| `accept(reviewed)`, `accept_all([Reviewed])`, `reject(id, version_id)`, `mark_error(id, version_id)` | Pass the `version_id` that was **on the screen** when the user decided, not one read again at the tap. `Conflict`: nothing was changed; show the newer version and ask again. For `mark_error` it is the version that `get` returned. |
| `accept_all` → `[Record]` | Accepts proposals in dependency order, all or nothing. |
| `missing_references(id)` → `[String]` | Records that must be accepted first. `accept` answers `Refused` while there are any. |
| `resolve_conflict(record, mine_version_id, theirs_version_id, keep_mine)` | Both ids are what the user saw; `Conflict` when either has changed: show the new pair. |
| `problems()` → `[RecordProblem]`, `SyncStatus.problem` | Versions that are kept but not trusted. A new version by the user settles one. |
| `check_ins_for_day(day, time_zone, now)` → `[CheckIn]` | Symptom check-ins planned for a day, with `logged`. |
| `export_ips_for(now, patient)` | `IpsPatient` holds a name and birth date, typed at export and never stored. |
| `Answer.supported` | False when the records do not answer the question; `text` then says so. |
| `needs_exact_start(regimen)`, `has_low_coverage(summary)` | Top-level functions from the core. |

## Storage errors

- `SecureStore` functions throw `SecureStoreError`. Return nil from `get` only when the item is truly absent. A locked keystore or any other failure is an error.
- `StorageUnavailable`: temporary. Offer to try again; **never offer to erase**.
- `LocalDataLost`: the local data can never be opened again. Only now offer `erase_local_data(data_dir, secure)`, and ask the user first. A database from before this version gives it too.

## Good to know

- **`ChangeListener.on_change`** comes only after a real change. A sync that brings nothing new, or fails again in the same way, does not call it, although `last_synced` moves.
- **Passkeys:** pass the platform's full answer JSON, with `clientExtensionResults.prf.results.first` as base64url when there is one. It is removed before anything is sent.
- **Collections:** a record cannot move to another one. Turn that field off when editing.
- **Scan:** the first proposal is a new version of the document itself, with its title, date and text.
- **Editing a record while a proposal waits on it** settles the proposal; it stays in the history.
- **Blocking:** calls that are not `async` read or write the local database. They are quick, but keep them off the main thread.
- **Backups:** leave the data folder out of cloud and device backups. The database key does not leave the device, so a restored database cannot be opened.
- **Server address:** `https://` only, except for this machine, and `http://10.0.2.2` in debug builds.
