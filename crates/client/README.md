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
- **Leaving:** `disconnect()` erases local data and keys. The user revokes the agent in the app.

Exit codes: `Input` 2, `NotAllowed` and `SignedOut` 3, `Rules` 4, `Offline` 5, others 1. `Integrity` means that the server's data was tampered with: show it.
- **Lost local data:** `Err(Unreadable(..))` means that the database key is gone; only then offer `Client::erase_files`. `Err(Storage(..))` is temporary.
- **Error texts** are always our own words. The server's text is never repeated, because an agent could follow it.
- **Ended access:** `principals()` keeps expired and revoked agents, with `ended`. A device revokes an expired agent at its next sync, which replaces the keys it held.
- **False claims:** each version says which log and account state its author had seen. A claim that does not fit is refused and named in `sync_status()` and `problems()`, but does not stop sync: one stolen device could otherwise stop all others. Proof that the server itself changed or shortened the log is still an error.
- **Recovery key:** fixed when the account is made. A state with another one, or not exactly one, is refused.
- **Restarting while waiting:** the pending request is kept in the secure store with the server address and name. Open with `server_url: None, name: None`, show `pending_join()` (the code) again and call `wait_for_approval()`.

## After a theft, a fork or lost words

- **Replacing the keys** (`replace.rs`): the old recovery words freeze the account, then this device makes a new account key, new words and new collection keys. The request and its keys are stored before it is sent, and the same bytes are sent again after a failure. If this device loses the new keys, the new words still open the account.
- **Joining again:** allowed in `Phase::AccessEnded` and `Phase::LogChanged`, for the same account only. Nothing changes before the user confirms the six words. Then unsent versions and files are written again as the new device; if the record changed meanwhile, they become a conflict.
- **`Phase::LogChanged`:** the server no longer shows the log that this device saw. Nothing is accepted. After joining again, this device also writes back versions that the server lost. It cannot restore a lost deletion: a record deleted for good may come back if the server returns an older log.
- **Moving** (`moving.rs`): the new account is built in `data_dir/second` and used only when its contents equal the old ones and every file was downloaded again and compared. Copied versions carry `copy_total` next to `seen_*` inside the encrypted text, so that every other device can warn about half a copy.
- **Words check** (`words.rs`): needs all 24 words, because a stored hash of a few could be guessed. Nothing is stored.

## Tests

`cargo test -p anamnesis-client` runs against the real server with its own PostgreSQL, downloaded on the first run. In `tests/it`, every device has its own proxy, which can fail, wait or lie:

- `flows.rs`: what users do on several devices, offline and through crashes.
- `stolen.rs`: what a stolen device can do to the others.
- `replace.rs`: replacing the keys with a thief and a lying server, joining again, a changed log, review.
- `moving.rs`: moving to a new account, interrupted and complete.
- `review.rs`: the findings of the security reviews.
- `hostile.rs`: a server, an agent or a device that lies; tests are named after the security rules in `docs/contracts.md`.
