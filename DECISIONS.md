# Decisions

One line for each place where `ARCHITECTURE.md` left a choice. The option that is safer for the user's data won.

## Repository

- `step-1.md` is an older brief for stage 1. Where it differs, `ARCHITECTURE.md` wins, as its first lines say.
- The earlier product (other formats, sqlx) moved unchanged to `legacy/`, a workspace of its own, so the apps keep building until they use the new core. Nothing reads its data. Its documents, skill and deployment files are there too.
- Rust packages are called `hl-…`; the directories have the names of section 3.
- `rusqlite` uses `bundled-sqlcipher` on Apple systems (CommonCrypto) and `bundled-sqlcipher-vendored-openssl` elsewhere. The file format is the same.

## Formats

- A decoder also refuses CBOR that is valid but not in the deterministic form, so every value has one encoding.
- When reading, an unknown value of a closed list (such as a new `severity`) is kept and shown; only a wrong type is an error. When writing, the lists are strict.
- `unpad` accepts only the smallest size that fits.
- An app ID is `H("hl/v1/app-id", sign_pk || kem_pk)`, so nobody can choose one that belongs to another app.
- In `closed`, -1 means that no entry of the log was accepted. The specification has no value for that.
- Backup files have one more field, `other_account_logs`: without the logs of the other members, their vault entries could not be checked.
- Correcting an entry may not change fields that a newer version wrote; it must repeat them.

## Account and vault logs

- Vault entries are signed by devices only, never by a passkey or recovery file: "device of that member" is taken literally.
- A device can add only its own log (`sign_pk` equals the signer), so a stolen key cannot speak for another device.
- A device counts as removed for a vault as soon as a vault entry names an account KEM key of the epoch that removed it. This needs no extra field and also works against a server that helps the removed device.
- A key that was removed from an account can never be added again.
- `set_role`, `leave`, `revoke_app` and `rotate` must close exactly the logs concerned, or they are refused. In a `rotate`, a member may also close their own logs, and an owner any log.
- An app with the right `read` cannot add a log.
- One key can belong to more than one identity (a device in two accounts). An entry is accepted if any of them may write it.
- A new epoch that cannot be opened is a gap, not an error: entries of other epochs stay readable. Sealed keys are kept for every epoch.
- Only an owner or the member closes a log. An owner may lower the position at which a log was closed, never raise it.
- The account epoch of a member in a vault never goes back, so a removed device cannot be brought back with an old one.
- Removing a member or a device also disconnects the apps it let in, with the next change of the key, and so do `leave` and the loss of the role owner or editor. Otherwise whoever was removed could go on reading through an app. An app that was connected with a phone that is then removed has to be connected again. If someone who may not disconnect apps changes the key, such an app gets no new key, and an owner changes it once more.

## Events and state

- A logger may add `DoseTaken`, `DoseSkipped`, `NoteAdded` and everything in `symptoms`, and may correct or retract their own entries. Resolving conflicts needs an editor.
- An entry whose `author` is not the owner of its log is ignored and reported.
- If two different events have the same ID, both count. The copy with fewer rights, or the later one, gets an ID derived from its place, and `verify` reports it. So a copied ID can neither hide nor replace an entry.
- An entry that is ignored cannot correct, retract or resolve anything.
- A retraction always wins over a correction, also over a concurrent one. Both stay in the history.
- `end` and `--until` name the last day, included. `RegimenStopped.effective` names the first day without the medicine.
- A stop also ends changes that were planned before it. Only a change written with knowledge of the stop starts the medicine again.
- Changes on the same day are merged field by field in causal order; a stop and a later change follow the same order.
- Two concurrent changes that are both kept by a resolution stay in conflict if they begin on the same day.
- Resolutions that contradict each other are both ignored: nothing is dropped and the conflict stays open.
- During a conflict the slots of every version are shown, with every dose. The planned dose is then never filled in.
- What was logged for a slot stays visible when the plan no longer has that slot.
- Concurrent moves of an appointment and concurrent personal details are also shown as conflicts.
- A resolution counts only if all its entries are about the same thing. Otherwise a wrong list of IDs could hide a dose.
- While two people changed a plan at the same time, each alternative shown is a plan one of them really saw, never a mix.
- Reading accepts a schedule that makes no sense (it plans nothing); only writing refuses it. Refusing it on reading would let one entry of a newer version stop a log.
- A medicine with a plan cannot be retracted, a change after the last day needs a new last day, and a dose must be of the medicine of its slot. Each of these would be saved and then mislead.
- After damage in a log, the device writes to a new log, because nothing after the damage counts.
- One record that cannot be opened does not lock the others, but it counts as a person: a command then needs `--person`.
- Restoring keeps everything up to the damage and ends with exit code 3. A damaged account or vault log is refused.

## Command line

- If the system does not tell its time zone, commands ask for `--zone`. UTC is never assumed.
- Times are shown on the clock of the device; the time of the plan is added if it differs. `med change` keeps the zone of the plan.
- `take --slot` means the nearest such time. If that is on another day, it asks, or needs `--date`.
- `resolve` needs `--keep` or `--keep-none`.

- `--json -` means JSON in and JSON out. A number in JSON must be text ("2.5"), because a JSON number loses how it was written.
- Without a terminal, a second entry for a slot is refused. A script that means it uses `hl add DoseTaken --json -`.
- IDs are shown with at least 8 characters, and more if entries were written together: a UUIDv7 begins with the time.
- Every database has its own keyring item. A new record never overwrites the key of an old one.
- `hl appt list` and `--with` on `visit add` are additions, needed to find an ID and to name the clinician.

## Server

- Any signed-in account that knows an account ID may read that account's log. An invite begins this way, the ID is a hash that only its owner gives away, and the log holds public keys and ciphertext.
- `POST /v1/accounts` and `POST /v1/vaults` take the whole log, so a device can register what it made offline. Sending it again is fine.
- Uploads name the last vault entry the client knows (409 `log_moved`). Otherwise a device could go on using a key that a removed member has.
- Whoever closes a log also names the cursor they have seen (409 `entries_moved`), and a log cannot be closed beyond its stored entries. So nobody cuts off entries they never saw.
- Someone who was removed may read the vault log up to that entry. It proves that the server hides nothing.
- Deleting a body gives the entry a new cursor, so other devices hear of it. They drop their copy only if the entry was retracted; the server's word is not enough.
- A vault cannot be deleted while it has another owner.
- The log of a deleted account stays while a vault refers to it, because the vault log could not be checked without it.
- Requests signed before the server started are refused with its time, because earlier nonces are not known. The client signs again.
- One server process: nonces, rate limits and hints live in its memory.
- An account that was invited but never opened a log in the vault costs its owner nothing: it does not count towards the 20 vaults and does not stop them from deleting their account. At most 100 invitations wait.
- IDs of deleted accounts and vaults are kept as SHA-256 in a table `deleted`, so an old copy of a device cannot bring them back.
- A table `nonces` keeps the nonces of requests from clocks that are ahead. Without it such a request could be repeated after a restart.
- Two more tables than section 8.4 lists: `deleted` and `nonces`.
- One member can have 40 logs in a vault, and all together 200, because every entry names them all and must fit into 8 KiB. For an owner only the 200 count. One member can have 1,000 timers and 40 open streams. An account log ends at 10,000 entries or 8 MiB. Otherwise one member could make the vault unusable for the others.
- One entry of an account log has at most 64 KiB, and one of a vault log 256 KiB, except `grant_app`, which holds the keys of every epoch. One member can write 4 MiB into a vault log and an owner 64 MiB, because everybody has to read all of it. Leaving is always possible.
- Account and vault logs are sent in parts of about 4 MiB, and the client asks for the rest.
- An answer that nobody takes is given up after 20 seconds, or below 1 KiB a second. Files are passed on as they are read and are never held in memory as a whole.
- A request signed with the key of a passkey needs a ticket on every route, and reaches nothing but adding a device.
- All entries of one record can take 1 GiB on the server, and those of one member or app that is not an owner 100 MiB. Small entries, such as doses and deletions, get a tenth more. From 80 percent on the client warns. What does not fit stays on the device, and the client says that nobody else sees it. Only clearing chats makes room: other deleted entries keep their content on the server.
- The warning about room does not make a client download everything again, as other problems do: such a record is large.
- Signed requests that are refused are counted by address. Devices that are known are not held up by a neighbour.
- Every upload of a blob gets its own name in the object store, so two uploads at once cannot replace each other.
- Requests that stand in each other's way in the database are answered with 409 `busy`; the client looks again.
- Timers are dropped when the vault key changes. The device that changed it sets new ones.
- A blob is stored before its row, and a sweep removes objects without a row after an hour. So a listed blob is always there.

## Sync

- Each device remembers its own log. A copy or a restored device that finds foreign entries in "its" log opens a new one and writes its unsent entries there, with the same event IDs.
- When one unsent entry has to be written again (new key, closed log), all of them are: the others may say that they saw it at its old place.
- Entries that the role no longer allows stay on the device, encrypted, and are reported. They are sent if the role comes back.
- Before the client says "The server is holding back data", it reads everything once more from the start.
- If the server took an entry and later shows another one in its place, this is reported, and the entry is written again in another log.
- Someone who was removed can go on reading what is on their device. The specification only requires that they read nothing later.
- TLS uses the built-in list of authorities, not that of the system, so a certificate installed on a device cannot read along.
- The first sync needs an address. No default is built in until the domain is decided.

- Nothing is sent while the vault key still has to change, also if the server prevents the change. Removing a device fails with a message as long as one record still uses the old key.
- What one member claims to have seen, and nobody else has, is reported with the name of the member, but the sync goes on. Otherwise a member could stop the others by lying.
- If a member changes the vault key to something that does not open, the others send nothing until an owner syncs. The owner's device then changes the key again. An older key is never used for new entries.
- A body that the server says was deleted, although nobody retracted the entry, is reported as held back.
- A device that finds that entries it had sent were cut off writes them again in a new log. Another entry with the same ID does not count as the same one: anybody can copy an ID.
- A device key speaks only for the account that it named when it added a log. Otherwise a member could list the public key of an owner as their own device and act, or be judged, as that owner.
- `genesis` and `rotate` of a vault name a hash of the new vault key (`commit`). Otherwise a member could seal different keys to different people and split the record in two without anybody seeing it. Records from before have none until their next change of the key.
- An entry must leave 512 bytes free when it is written, because it may have to be written again and then names more places. If it does not fit all the same, it stays on the device and is reported, and the others go out.

## Conflicts, found by the simulator

- A resolution may list corrections: two corrections that contradict each other are a conflict, and there is no other way to end it. Corrections, retractions and resolutions still cannot be corrected or retracted.
- A resolution still holds after one of its entries was retracted, so what it put aside does not come back.
- A planned pause does not undo a stop that somebody wrote later: a change starts a medicine again only if it was written after every stop before it.
- If corrections contradict each other about which allergy, diagnosis or appointment ended, none has ended.
- Of a plan with very many contradicting corrections, at most 64 combinations are worked out. Every version is still in one of them.
- A resolution that no longer holds brings back only entries that no later resolution decided. Otherwise some conflicts could never be ended.

## Devices and sharing on the command line

- The code of a new device is shown as hexadecimal text, also inside the QR code: cameras on phones return text, not bytes.
- `hl device approve` and `hl share accept` are additions; the specification describes both steps but no command.
- Approving, removing, sharing and leaving ask first. Without a terminal they need `--yes`.
- Making someone an owner asks first: an owner can remove everybody else.
- Suggested commands name a record by its ID. Whoever shares it chose the name, which could hold shell commands.
- `hl sync` ends with exit code 3 if the server hides, changes or damages data.

## Passkeys

- When a passkey is added, its key signs the account ID once (label `hl/v1/passkey`), and signing in returns that signature. Without it a hostile server could answer a new phone with an account it made itself, because it knows the public keys of the passkey.
- A request signed with the key of a passkey counts only with a ticket, and only for adding one device. Whoever learns the PRF output alone cannot use the server.
- The server registers only a passkey that already is an unlocker, and the client adds it only after a real PRF value was returned. So there is no credential to delete on the server when the PRF value is missing. A passkey the server refuses is removed from the account again.
- The client sets the PRF input itself and removes every PRF output from the answer before sending. The server refuses requests that contain one.
- Two passkeys count as two only if both name their password manager and the names differ. This is known only on the device that added them; other devices show "Not backed up".
- Two devices without a passkey or a recovery file are "Not backed up": section 9.1 does not list them.
- Ceremonies and tickets live in the memory of the server. After a restart, people start the prompt again.
- What a passkey says about its maker or model is not stored.
- `aws-lc-rs` is used directly only by the test authenticator, for ES256.

## Reminders

- Notifications are planned 30 days ahead. "Open the app to keep reminders on" comes at the first slot that has no notification, however far away, not only when fewer than 24 hours are covered. So a plan never goes quiet without a word.
- Which caregivers an alert goes to, and after how long, is kept on the device that sets the timers. It is not part of the record.
- A correction of a time stays in the zone in which the time was entered, and the form names that zone if the phone is in another one.
- If two caregivers want an alert for the same slot, it is one timer for both. The first one decides the time.
- A timer that is due is not cancelled by a sync that only finds the slot in the past. Only logging or skipping the dose cancels it.
- For a plan that follows the traveller, an alert uses the zone of the device that sets it, because it does not know where the patient is.

## Files and readable copies

- Files are sent after the entries and keys of all records, and one that fails is only reported. A slow connection or a full storage then never holds back a dose, a note or a new key. Until the file has arrived, others see the entry and are told that the file was not sent yet.
- If something else is stored under the ID of a file, the device sends the file under a new ID and corrects the entry. A member could read the ID in the entry and be faster.
- A file may take a minute and one second for every 32 KiB. Every other request ends after two minutes.
- One broken record or account in a backup does not stop the others. The restore says that part of it is damaged.
- A backup file has no place for attached files (section 9.4 fixes its format). `hl backup` warns if a file is only on this computer.
- `hl save ID PATH` is an addition: without it an attached file could not be opened again.
- `hl export` asks first, never replaces a file, and leaves out private entries unless `--include-private` is given.
- FHIR: contradictions are exported with all versions and the status "unknown" or "proposed"; nothing is chosen. If allergies were never recorded, the file says "Not recorded" in a `List`, so nobody reads the missing entries as "none".
- FHIR: single doses are `MedicationAdministration`, plans are `MedicationStatement`, and symptoms are `Observation`. Amounts keep their digits (`12.50`).

## AI relay and payments

- The signature of a question covers an empty body. The SDK of Tinfoil seals the body after the headers are made, so its hash is not known in time. The enclave checks the body itself, and the nonce makes each signature good for one question.
- Attestation documents are fetched without a signature, because the SDK cannot add one. They are limited by address and lead only to Tinfoil.
- Only `inference.tinfoil.sh` and `router-*.tinfoil.sh` are allowed, not every name under `tinfoil.sh`: our API key goes there, and Tinfoil's customers can get names of their own.
- Tokens are counted even if the client hangs up. If the enclave reports no count, the most that it can have been is counted.
- Without a merchant of record, `POST /v1/billing/webhook` always answers `billing_not_configured`, and every account has the plan from the settings (`HL_AI_TOKENS`).
- `hyper`, `hyper-util`, `hyper-rustls` and `http-body-util` are used directly in the server, because `reqwest` drops the trailers that hold the token counts.

## Changes after the review of sections 9 to 11

- `POST /v1/timers` takes all timers that one device wants in one record and replaces those it had. So a lost answer does no harm, and nobody ends the alerts of others by changing theirs. The timer IDs stay as specified, and two devices that ask for the same alert cause one push.
- A change of the vault key does not delete the timers on the server, although section 11 says so: only the phone that set an alert can set it again, and until its next sync the alert would be lost without a word. A dose that is logged is cancelled under the last five keys.
- Alerts are set for 28 days. If a plan goes on after that, a last timer asks the caregiver to open the app.
- A push that failed is tried again up to 7 times within about four hours.
- `GET /v1/passkeys` is an addition: a passkey counts as a backup only once the server knows it. A paired device counts once it has signed something.
- A log sent to `POST /v1/accounts` cannot add entries signed by a passkey. These need the ticket of a sign-in.
- A code of a new device can be approved twice by the same account, because the first answer may have been lost. For anyone else it works once.
- With a server, `hl recovery export` writes the file first and then adds it to the account. If that fails, it says that the file does not work.
- Any member can change the vault key, so a viewer could give each member another one. A key that was sealed to us counts only if its chain leads back to a key that we already have. Otherwise the record is locked, everyone is told, and the next sync of an owner repairs it.
- Public KEM keys in account logs, members and apps must be valid X-Wing keys. Otherwise one member could make every change of the key impossible.
- A log is closed after the last entry that the server confirmed, not after entries that are only on this device.
- A retraction also holds `places` (`[{log, seq}]`), which section 6.1 allows. If the content of the entry is deleted later, a new device sees that this was announced. Content that is missing without such a word is reported, but does not stop anything.
- While two entries share an ID, corrections, retractions and resolutions name the place of their target: the first 16 bytes of SHA-256 over `hl/copy`, the ID, the log ID and `seq` as `u64be`. This name stays valid when the other entry is deleted.
- Uploading a file needs a sixth header, `hl-body`, with the SHA-256 of the body, so that the server checks the signature before it reads 27 MB. The server takes memory only for data that arrived, at most 64 MB for each address or account.

## Mobile apps

- `hl-mobile` is a crate of its own for the interface to Swift and Kotlin. The code that UniFFI generates needs `unsafe`, and all other crates keep `forbid(unsafe_code)`.
- The core describes the forms from its type table, and both apps draw them. So all event types can be entered, and a new one needs no new screen.
- An account made with a passkey keeps the address of the server from the start, and the app syncs at once: until the server has the passkey, it cannot sign in. The number of things that wait counts it, and a passkey that the server refuses stays visible as a problem.
- Units are shown in words (`IU`, `mmHg`, `°C`) and stored as UCUM codes.
- The names that a user gives to devices and members are kept only on that device.
- iOS: the notification extension opens the record itself, with the device secret (64 bytes) in a Keychain group of the App Group. A push only says that a timer ended, and the text is made on the phone. Without the extension the user sees "You have a reminder".
- iOS: the emergency card is a widget for the lock screen and the home screen. Android has no widgets on the lock screen of most phones, so there it is a widget and, if the user turns it on, a silent notification.
- The card holds copies of the lines that the user picked, not a key. It is readable on a locked phone, and the app says so first.
- Android: `SCHEDULE_EXACT_ALARM` instead of `USE_EXACT_ALARM`, which Google Play allows only for alarm clocks and calendars. The user can say no; then reminders can be late, and the app says so.
- Android: pushes have only a receiver for tests until there are keys for Firebase.
- A phone that is locked for the app hides its pages from screen readers too.
- A recovery key counts only after the app has read the file back from the place that the user chose. The file is never written into the app's own storage.
- A correction names the data that the user began with, and a dose the planned dose that they saw. If either changed in the meantime, nothing is saved and the page shows the new state.
- Amounts such as `1.000` or `1,000` are refused, because they are one for some people and a thousand for others. The same goes for "400 mg or 600 mg".
- The reminder queue also lists the slots of the last 24 hours that are still open, so that the phone can take away a reminder for a dose that is logged by now.
- An alert to someone who left the record is dropped when it is read.
- `ChatMessageAdded` (collection `chat`) is a 45th event type, for the optional history of the chat. Like `private`, it is left out of lists, search, the card and exports unless the user asks for it.
- iOS: the notification extension also fills the queue of reminders again, for people who do not open the app for a long time.
- iOS: a scan of several pages becomes one PDF.
- A document can be added from Today without an entry that it belongs to. Then it is an entry of its own in the timeline.
- The chat can suggest entries from a document. The device reads the text itself (Vision on iOS, the bundled model of ML Kit on Android, PP-OCRv6 on the desktop), shows all of it, and sends it only after a tap. The file is not sent to the chat, and a kept chat holds the name of the document and not its text.
- The pages of a PDF are read as pictures, because a PDF can hold text that nobody sees. At most 20 pages and 100 kB of text; the app says what it left out.
- Cards from a document say which one, and that it can be misread. If no date was read, the card says so. A dose can never be proposed from a document: what is prescribed was not taken by that.
- ML Kit reports its use to Google. The manifest removes the entry through which it would send that, and a test checks it.
- The desktop app reads documents with a model that is part of the program, run by `pure-onnx-ocr`, and draws PDFs with `hayro`. Both are written in Rust, so it is the same on macOS, Windows and Linux, and this workspace still has no `unsafe`. Of the models, the smallest is used (6 MB). On 60 invented pages, partly blurred and crooked, it read numbers as well as the next one, which has 31 MB, and never took µg for mg. Both often misread the last letter of `mmol/l`, and the smallest once took µg/dl for pg/dl. So the text is shown before it is sent, and each card says to compare it with the document.
- Text recognition gives the cells of a table one by one. `page_text` works out how crooked the page is and puts the cells of a row beside each other. A value must never stand beside another name.
- Chats have a section of their own. It shows the first message of the newest kept chats, because whoever opens it asks for them. Lists, search, the card and exports still leave them out.
- The chat's answers are not streamed: an answer is shown only when it is complete and was checked, so a half sentence about a medicine is never on the screen.
- After an error or "Stop", the whole message is forgotten with its cards. The question goes back into the text field.
- One message of the user leads to at most 8 requests, 8 tool calls for each, 40 cards and 150 kB read from the record. The oldest messages of a long chat are left out.
- The history of the chat is switched on per person and per device, and is off at first. It holds the texts only, not what the tools read.
- The chat's system prompt, evaluation prompts and checker are in `crates/chat`. The checker looks for amounts and phrases that are in neither the record nor the question; a person still reads the answers before a change of the model.
- `aes-gcm` 0.10 and `hpke` 0.14 (AES) are used in tests only: the enclave's side of Tinfoil's protocol. `tinfoil` comes from its Git tag, because it is not on crates.io.
- The demo apps and the tests use `rehearse_chat`, a chat whose answers are given. It has no network, and its cards need a yes like all others.
- `cargo audit` skips RUSTSEC-2023-0071 (`rsa` 0.9) and RUSTSEC-2026-0387 (`crypto-bigint` 0.5): secrets that leak through timing. Only Tinfoil's verifier uses these versions, to check signatures with public keys. CI fails if anything else brings them in.
- Two copies of one device can store the same entry in two places. Lists always counted it once; the export does now too.
- An entry that was made without a time gets the time of the proposal, not the time at which the card was saved.
- Deleting a kept chat also deletes its encrypted content on the server and on all devices. A device believes a missing content only if the author's signed retraction is there too.
- Every chat message has a number. "Stop" names the number, so it also stops a message that has not arrived yet.
- Only owners and editors can switch on kept chats, because loggers cannot write them.
- `hl mcp` and the desktop app talk through the shared encrypted database, sealed with a key made from the person's vault key, and not through a socket. The app does not trust the question: it checks the access and makes the proposals itself. A file lock shows whether the app runs.
- `hl mcp --ai NAME` names the program; without it, the name counts that the program gives itself. Names are for the user's overview. Programs of the same user are not kept apart by them.
- `hl mcp grant` works only in a terminal and has no `--yes`, so an AI that can run commands cannot simply let itself in.
- A tool call waits up to 50 seconds for the user, because AI programs give up after about a minute. Then it says "waiting", and the very same call within ten minutes asks for the answer again and adds no second entry. Later, the same words are a new entry. If a call read nothing, the log names the collection that the tool looks in.
- The desktop app uses the folder and the keyring item of `hl`, so both show the same record.
- The desktop app reuses the interface of the phone apps (`hl-mobile`) as a Rust library. All apps act the same, and there is no second set of rules.
- The desktop app needs three more widely used crates: `rfd` (file dialogs), `notify-rust` (notifications) and `image` (pictures, drawn again without place and time).
- The desktop app brings its own letters (Hanken Grotesk) and icons (a part of Lucide), so it looks the same on every system. All digits of Hanken Grotesk have the same width, and it has the `µ` of µg. A test checks the contrast of all colours.
- The desktop app draws measurements, results, the strength of symptoms, sleep and four weeks of planned doses. It only draws what was written down: no normal range, no trend and no score. Units are not converted, so each has its own chart. A value that is not a plain number (`<5`), has no full date or has contradicting corrections is not drawn, and the page says how many there are. The same values can be shown as a list, which also works with the keyboard.
- The desktop app makes no passkeys: that needs a browser or an app that the system knows. It has no lock of its own, because the lock of the computer protects it. The lock-screen card is on phones only; the desktop shows the card.
- iced 0.14 has no keyboard focus for buttons, so the app has its own: Tab, Enter and Escape reach everything. Lists of choices are dialogs for the same reason.
- An AI program gets the person's ID in its settings, not the name. Before the settings of Claude Desktop are changed, a copy is kept beside them. Claude Code and Grok's CLI are set up with their own `mcp add` command.
- Lists show what AI programs read only if the user picks that kind. Otherwise 100 calls of a program would hide what people wrote.
- `hl mcp` tells a program the person's name only once it may read the record. That alone is not noted as an access.
- The desktop app saves files such as PDFs, and shows only pictures: iced draws no PDF.

## Deleting and restoring

- **Deleting a record is for its only owner.** With a second owner the server refuses, so one of them leaves. The record goes from the server first; if that fails, nothing changes on the device.
- **A deleted record disappears from the device that deleted it only.** The other devices say that the server does not have it any more, because a server that hides a record looks the same. They keep it until the user deletes it there too.
- **Deleting the account needs every shared record left or deleted first.** Otherwise others would lose what they still use. The device is cleared after the server has confirmed.
- **A backup opens with the recovery file or a passkey of the account**, on phones. `hl` and the desktop app have no passkeys, so they take the recovery file.
- **Connecting again after a restore with a passkey uses a sign-in**, because the server takes a passkey's signature only together with a fresh ticket. Without the server the backup still opens.

## Third-party apps

- **Connecting an app syncs first and fails without a server**, before anything is written. If somebody else connects the same app in that moment, their rights and end stay.
- **Whoever sees the link of an app can connect their own record to it.** The link has no secret, so an app cannot tell. The SDK says so, and the examples stop when more than one person has connected, or remember whom they found.
- **On Android, a link that arrives while something is being typed waits** until the form or chat is closed.
- The access of an app always has an end, and a client offers 7, 30, 90 or 365 days. Read only, "from now on" and no private entries are the defaults; the user has to turn on more.
- An app asks with a link `anamnesis://connect/…` that holds its name, server, public keys and wishes, and nothing secret. The link can only open a page that asks. No person is chosen in advance on a phone, and the app lock comes first.
- Nobody checks the name of an app, and every client says so. Names lose invisible characters and those that turn the direction of the text.
- The name and the end of the access are written into the record (`AccessLogged` with `tool` "connect") before the access is given. So every device of an owner or editor can end it on time, and there is no access without an end. `grant_app` has no field for either.
- "From now on" changes the key of the record first, so the app cannot open what was written before.
- An app never gets `chat` or `audit`, and no attached files. The server refuses them. An app that may read notes sees the names of files and also has their keys, so only the server stands in between; the permission is called "Notes, and the names of files". A collection for files would need a change of the format. It cannot resolve conflicts or change what others wrote.
- An app whose access ended can still read the vault log up to that point, and what it has already downloaded. Its makers may have kept that; the page says that they can see what it reads.
- If an entry uses a key that no member knows, the client warns that data may be held back.
- The SDK is a crate of its own (`hl-sdk`) with few calls, and gives no access to accounts, sharing or keys. Its examples and `tools/gocheck` run in CI.
- `FORMAT.md` describes what the code does, including the additions listed here. A test keeps its list of types the same as that of the code.
