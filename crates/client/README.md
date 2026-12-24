# anamnesis-client

Encrypted local store, sync and account flows, shared by the CLI and the apps (through `anamnesis-ffi`).

## For the CLI

```rust
let client = Client::open(Config { data_dir, server_url: Some(url), name: Some(name) }, Arc::new(MyKeychain))?;
let code = client.begin_connect().await?;   // `anamnesis connect`: show the code to the user
client.wait_for_approval().await?;          // Err(Pairing(..)) when declined or expired
// Later runs: server_url and name may be None, they are stored.
client.confirm_connection("six words shown on the approving device").await?; // `anamnesis confirm`
client.sync().await?;
```

- **Confirming:** until `confirm_connection` succeeds, `state()` is `Unconfirmed` and every record call fails with `NotAllowed`. The API never gives an agent the right words. `Err(Input(..))` is a typing slip (a wrong number of words, or a word that is not in the list), so ask again. `Err(Pairing(..))` means that the words do not match: the connection has been erased.
- **Secrets:** implement `SecureStore` (keychain, or a 0600 file). Return `Err` when the keychain fails and `Ok(None)` only when the value was never set. All values are binary and under 2 KiB.
- **Reading:** `list`, `get`, `history`, `search`, `proposals`, `conflicts`, `problems`. All work offline.
- **Views:** `client.view()` implements `anamnesis_core::rules::RecordView`, so pass `&client.view()` to `doses_for_day`, `symptom_stats`, `clinician_summary` and so on. `view_of(&[Collection::General])` limits what is seen; `View::all()` lists every fact.
- **Proposing:** `propose_all(drafts)` creates records, all or none; `"@0"` in an ID field means the first draft. `propose_edit(id, base_version_id, draft)` proposes a change; `base_version_id` is `envelope.version_id` of the record you read. Both only write locally: call `sync` to upload. `Draft` implements `Deserialize`.
- **Status:** `status()` returns a serialisable `Status`.
- **Leaving:** `disconnect()` erases local data and keys. The user ends the access of the agent in the app.

Exit codes: `Input` 2, `NotAllowed`, `SignedOut` and the three errors about passkeys 3, `Rules` 4, `Offline` 5, others 1. `Integrity` means that the server's data was tampered with: show it.
- **Lost local data:** `Err(Unreadable(..))` means that the database key is gone; only then offer `Client::erase_files`. `Err(Storage(..))` is temporary.
- **Error texts** are always our own words. The server's text is never repeated, because an agent could follow it.
- **Ended access:** `agents()` keeps those that expired or were ended, with `ended`. A device revokes an expired agent at its next sync, which replaces the keys it held.
- **False claims:** each version says which log and account state its author had seen. A claim that does not fit is refused and shown in `sync_status()` and `problems()`, but does not stop sync: one stolen device could otherwise stop all others. Proof that the server itself changed or shortened the log is still an error.
- **Restarting while waiting:** the pending request is kept in the secure store with the server address and name. Open with `server_url: None, name: None`, show `pending_join()` (the code) again and call `wait_for_approval()`.

## Accounts

Spec: `docs/accounts.md`. A passkey is the only key to an account.

- **PRF** (`account.rs`): the output is taken out of the platform's answer before anything is sent. Some passkeys give it only when they are used, so `finish_sign_up` and `finish_add_passkey` can return `Confirm` with a sign-in request for exactly that passkey. The server hears of a passkey only after its output exists.
- **A sign-up that stopped halfway** is finished by the next sign-in with that passkey.
- **A fresh passkey** (`Fresh`): its session and output stay in memory for 5 minutes and are never stored. Every protected call needs it, else `PasskeyNeeded`.
- **An old wrap:** the wrap carries the *generation* of the account key. It rises by one with each "Sign out everywhere else", above the highest that this phone has opened or stored. A phone that knows the account takes another key only with a higher generation (`unlock`), else `ServerRestored`. Epochs decide nothing between keys, and a jump of the epoch is accepted, but certificates, revocations and keys can only be added. A new phone has no memory and cannot tell.
- **Signing in** (`enter`): a phone that is still in the account stays the same phone. Otherwise it gets a new random ID (`enrol`). `OthersMustSignOut` means that there is no room, or that the account copies of the collection keys are missing or damaged. `ServerRestored` means that the server shows less than this phone has seen. In both cases the sign-in still counts for `sign_out_everywhere_else`.
- **Signing out everywhere else** (`replace.rs`): the hold comes first, already with the check, and everything is read under it (`look`). Its session lasts while it is used, at most 5 minutes after the last request and 60 in total. Reading the log goes on from the position that this phone has checked, or where a lost connection stopped it. Then one request brings a new account key, new collection keys, one new phone and the list of files that stay. A lost answer is asked for with `GET /account`. If that fails too, nothing is remembered: the next sign-in finds the new key through the passkey. Going back releases the hold (`cancel_…`).
- **Nothing readable is deleted before the server is proven to hold it.** Becoming another member copies every trusted version that this phone can read to `carried`; an agent copies only its unsent ones. After the next full pull, `bring_over` compares: what arrived identically is dropped from `carried`, what did not arrive is written again, and what arrived but cannot be read here is restored locally and written again for the others. If the record changed meanwhile, it becomes a conflict. Files stay too. When two phones write the same again, there is nothing to pick.
- **Keys** come from three places: the account copies, this phone's own set, and what was sealed to it since its last sync. Only a key that the signed manifest names counts. A thief can store a false account copy, so every phone that has the right key adds a good one at its next sync (`repair_copies`, one slot per phone and key version). If it cannot, `sync_status()` warns and `sign_out(false)` refuses. Whatever still cannot be read is listed by `check_sign_out_everywhere_else`, and signing the others out refuses until the user has seen that list.
- **Written again after unreadable versions:** a phone that can read none of the earlier versions judges the new one by itself (`db::base_for`). This holds for versions by devices only, never by agents.
- **A lost key** keeps its number, and the signed list of a new account key names it as lost (`None`). Nobody holds a key for it. Nothing else of the old list of keys is copied, so no state that a thief signs can make a sign-out invalid.
- **Files** (`look_for_files`): right after signing in, then daily, and at every sync while one is missing, a phone compares its files with the server's lists. It restores what was deleted or set aside there, uploads what is missing, and treats a file under a lost key as missing: the server lets a phone replace exactly those. The server keeps deleted files for 30 days. Every upload names its record and key version; both are only the uploader's word. If something else has the name of a file, the user is told and the file stays on the phone.
- **Files of older versions** stay at every sign-out, also those that only a refused version names. `older_files` lists them and the user decides.
- **`sign_out`** sends what waits, ends the phone's own access and erases it. If the first two are not possible, it erases only with `lose_unsent`.
- **A restored server** (`Phase::LogChanged`, an older account state or an older account key): nothing is accepted or uploaded. A sync that finds everything as it was ends this. Otherwise signing in gives `ServerRestored`, and only the user starts "Sign out everywhere else", which is the one way on.
- **Where access ends** (`replace::ends`): at the end of the log. Only when this phone itself has seen that the server changed its log, it ends at the last position where that log is the one it had checked, because what follows may be a thief's. Everything this phone had checked stays a fact, whoever wrote it, and is written again if the server lost it. What it had seen deleted stays deleted (`deleted_before`).
- **Entries after such an end** come from a thief, or from a phone of the user that knew nothing of it. They never count by themselves. `late_entries` shows each with its author and time, and the user keeps or discards one at a time. Discarding removes one version, and an older late version of the same record is offered next; only when none is left and nothing of the record ever counted is it deleted for good. The phone that wrote them writes its own again after its next sign-in.
- **A deletion after such an end** has erased the record on the server but does not count, and the sign-out frees its ID. Whoever still has the record writes it again under the same ID. Phones see all this from the signed ends of access, not from the server's word. A phone that had obeyed such a deletion forgets it (`deleted_before.author`), but never one that it made itself or knew of before. If nobody has the record, `problems()` says so.
- **The daily limit** of the server is no refusal: the changes wait, and `sync_status()` says so.
- **`made`** also travels inside the encrypted text: whether an import wrote a version or took it back. What an agent claims there is ignored.
- **A busy server** (`503 busy`, `account_busy`) did nothing. Requests are repeated up to four times, with at most 4 s between them, then `Offline`. A sign-in starts again with a new challenge.
- **The local database** has one schema (`db.rs`). One of any other version gives `Unreadable`.

## The chat with the private AI

Behind the feature `ai`, which only `anamnesis-ffi` turns on. Spec: `docs/chat.md`.

- **The gate** (`gate.rs`): `Gate::pass` is the only way a record gets to the AI, also for `records_for_ai`, which `ask` and `visit_summary` use. Anything outside the general collection needs an approval of that exact version. Ids of records that the AI may not know are taken out, with the whole field where the rest would still show that there was one.
- **Records about a closed one:** a general regimen, intake or symptom entry whose medicine or symptom is sensitive is treated like it.
- **Searching** happens on the phone, in the record as it would be sent. A general record that matches only through the name of a hidden one is not returned: that would answer the search. The hidden one is asked for instead. Pages and "there is more" are counted after the gate.
- **Before every request** all of it is checked again, with the records behind the earlier answers that go along.
- **Earlier messages** (`chat.rs`): an answer inherits the sources and the sensitive mark of all earlier messages that were sent with it. an answer made from something that may not be sent now stays out, and its question too. An answer without anything from the records is sent as one fixed sentence, because the real one can say that something was not shared.
- **Approvals** are in memory only. They end after an hour on either of two clocks, so setting the phone's clock back does not help.
- **Stored chats** are tables in the encrypted database. `chat_seen` lists every version the AI read for an answer, and `db::purge` deletes the answers with the record. They never sync.
- **What the gate cannot see:** a sensitive fact that someone wrote into the note or text of a general record.

## Tests

`cargo test -p anamnesis-client` runs against the real server with its own PostgreSQL, downloaded on the first run. In `tests/it`, every device has its own proxy, which can fail, wait or lie:

- `flows.rs`: what users do on several devices, offline and through crashes.
- `stolen.rs`: what a stolen device can do to the others.
- `accounts.rs`: three kinds of software passkeys (output at creation, only at sign-in, never), false and old wraps, a thief without the passkey, deleting, signing out.
- `sign_out.rs`: signing out everywhere else with a thief, the hold and a lying server; the user's other phones; a changed log.
- `chat.rs`: the chat and `ask` with a scripted model. The main test compares every request with one from an account where the sensitive records do not exist.
- `import.rs`: daily values from a health store, one importing device at a time.
- `review.rs`, `review2.rs`, `round5.rs`, `round6.rs`: the findings of the security reviews, and attacks on their fixes. They also restore the server's database, let a thief act before every single request, and sign everyone out from generated hostile states (`SEEDS=200` for more of them).
- `hostile.rs`: a server, an agent or a device that lies; tests are named after the security rules in `docs/contracts.md`.
