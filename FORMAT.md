# Formats

Every format in which Anamnesis stores or sends something, down to the byte. With this file, a backup and a recovery file, anyone can write a program that reads a health record. `tools/gocheck` is such a program for the parts with keys: it is written in Go from this text, and shares no code with the app.

**These formats are permanent.** The labels that begin with `hl/v1/` stay as they are, even if the product gets another name. What changes gets a new version number, and a program that finds a higher number than it knows stops with "written by a newer version".

[Notation](#1-notation) · [Keys](#2-keys) · [Entries](#3-entries) · [Events](#4-events) · [Files](#5-attached-files) · [Admin logs](#6-admin-logs) · [Links, codes and files](#7-links-codes-and-files) · [Server](#8-server) · [On a device](#9-on-a-device)

## 1. Notation

- **CBOR** is RFC 8949 in the core deterministic encoding: the shortest integers, definite lengths, map keys sorted by the bytes of their encoded form. A reader refuses anything else: duplicate keys, trailing bytes, longer forms, and more than 64 levels. So every value has exactly one encoding.
- `label(L, a, b, …)` is the ASCII bytes of `L`, one zero byte, then the parts one after the other. `"hl/v1/…"` written alone as an `info` has no zero byte.
- `H(L, x)` is `SHA-256(label(L, x))`.
- `KDF(ikm, salt, info)` is HKDF-SHA-256 with 32 bytes of output. `""` is empty.
- `encrypt(key, plaintext, aad)` is a random nonce of 24 bytes, then XChaCha20-Poly1305 (ciphertext and tag of 16 bytes).
- `u32be`, `u64be`: big-endian integers of 4 and 8 bytes. Hex is lowercase. Base64url has no padding.
- Signatures are Ed25519 (RFC 8032). A reader checks them strictly: no small-order keys, no `s` above the group order.
- The key encapsulation is X-Wing (ML-KEM-768 with X25519). A private key is a seed of 32 bytes, a public key has 1216.
- A map can have more fields than this file names. A reader keeps them. A known field with a wrong type is an error.

| Identifier | Bytes | What it is |
| --- | --- | --- |
| Account ID | 32 | `H("hl/v1/account-id", first entry of the account log)`; the entry only, without signer and signature |
| App ID | 32 | `SHA-256(label("hl/v1/app-id", sign_pk, kem_pk))` |
| Vault ID | 16 | random. A vault is the record of one person, so this is also the ID of the person |
| Log ID | 16 | random. Every device, and every app that writes, has its own log in each vault |
| Event ID | 16 | UUIDv7 |

## 2. Keys

| Key | How it is made |
| --- | --- |
| Unlocker secret | 32 random bytes for a device or recovery file; for a passkey, its PRF output for the input `SHA-256("hl/v1/prf")` |
| Unlocker KEM key | seed `KDF(unlocker secret, "", "hl/v1/unlocker/kem")` |
| Unlocker signing key | seed `KDF(unlocker secret, "", "hl/v1/unlocker/sign")` |
| Account key | 32 random bytes for each account epoch |
| Account KEM key | seed `KDF(account key, "", "hl/v1/account/kem")` |
| Account chain key | `KDF(account key, "", "hl/v1/account/chain")` |
| Vault key | 32 random bytes for each vault epoch |
| Vault chain key | `KDF(vault key, vault ID, "hl/v1/vault/chain")` |
| Collection key | `KDF(vault key, vault ID, label("hl/v1/collection", name, 0x00, u32be(epoch)))` |
| Key ID | `H("hl/v1/key-id", collection key)` |

An app has the two keys of an unlocker, and nothing above them. Epochs begin with 1.

**Collections:** `medicines`, `symptoms`, `care`, `background`, `private`, `notes`, `chat`, `audit`.

**Sealing a key.** HPKE (RFC 9180) in base mode with X-Wing, HKDF-SHA-256 and ChaCha20-Poly1305. The result has 1168 bytes: the encapsulated key (1120), then the ciphertext (32 and a tag of 16).

| What, to whom | `info` | `aad`: a CBOR array |
| --- | --- | --- |
| Account key to an unlocker | `hl/v1/seal/account-key` | `[epoch, SHA-256(KEM public key)]` |
| Vault key to an account | `hl/v1/seal/vault-key` | `[vault ID, epoch, SHA-256(KEM public key)]` |
| Collection key to an app | `hl/v1/seal/app-key` | `[vault ID, epoch, collection, SHA-256(KEM public key)]` |

The public key is that of the one who receives.

**Chain.** Each new epoch carries the key before it: `chain = encrypt(chain key of the new epoch, previous key, CBOR [account or vault ID, new epoch])`, 72 bytes. Whoever has the newest key can go back to the first.

## 3. Entries

Everything about health is an event (section 4) in an encrypted entry of a log. An entry is `[header, signature, body]`; the body is `null` after its content was deleted.

```
header     = CBOR [1, log ID, seq, prev, key ID, body hash]
prev       = H("hl/v1/header", the header before it in this log), or 32 zero bytes if seq = 0
body hash  = H("hl/v1/body-hash", body)
signature  = Ed25519 over label("hl/v1/entry", header), by the signing key of the log

padded     = CBOR of the event, 0x80, then zero bytes up to 512, 2048 or 8192 bytes
body       = encrypt(collection key, padded, label("hl/v1/body", CBOR [1, log ID, seq, prev, key ID]))
```

`seq` begins with 0 and rises by 1. The padding uses the smallest size that has room for the event and the `0x80`; another size is an error. The body has 40 bytes more.

**Reading.** In this order: shape and version of the header; `seq` and `prev` continue the log; the signature, with the key that the vault log names for this log; the log was not closed before this `seq`; the body hash; the key ID is known; decryption; padding; CBOR; `person` is the vault ID; the type belongs to the collection of the key. If a check fails, the log is damaged from here on: what came before counts, nothing after it does. Two cases are no damage: an unknown key ID ("no key for this entry") and a missing body ("deleted").

Then the rights decide whether the entry counts (section 6.2), and `author` must be the owner of the log.

## 4. Events

An event is a CBOR map.

| Field | Value |
| --- | --- |
| `id` | event ID |
| `schema` | 1 |
| `person` | vault ID |
| `at` | moment: when it happened |
| `recorded` | UTC time: when it was written down |
| `author` | account ID or app ID |
| `source` | `ui`, `cli`, `chat`, `mcp`, `import` or `app` |
| `clock` | `[milliseconds since 1970, counter]`, a hybrid logical clock: the larger of the time now and every clock seen; the counter rises if the milliseconds stay the same, otherwise it is 0 |
| `seen` | map from log ID to the highest `seq` that the author had processed, for every log of the vault |
| `type`, `data` | see below |
| `refs` | optional: event IDs, for example of the visit that this came from |
| `vault_head` | `[seq, hash]` of the newest entry of the vault log that the author knew. Optional; always there once the vault has a server |

**Values.** A UTC time is `2027-01-10T07:02:00Z`. A local time is `2027-01-10T08:02`, with seconds or without. A **moment** is `{instant: UTC time, zone: IANA name, local: local time}`, and both times are the same moment. A date is `2027-01-10`; a partial date can also be `2027-01` or `2027`. A decimal is text, `-?(0|[1-9][0-9]*)(\.[0-9]+)?`, and is kept as it was written. A slot is the ID of the `RegimenStarted` event in hex, `/`, and the planned local time: `a0a1a2a3a4a5a6a7a8a9aaabacadaeaf/2027-01-10T08:00`.

**Order.** Event A is *before* B if both are in one log and A has the lower `seq`, or if `B.seen[log of A] >= A.seq`. If neither is before the other, they are *concurrent*.

**JSON.** In an export, an event has these fields. The SDK and `hl … --json` show it as it counts now instead: `{id, type, at, recorded, author, source, collection, data, corrected, retracted}`, and only if they apply `refs`, `set_aside` (another entry was chosen instead, so this one does not count) and `versions` (all versions while corrections contradict each other; `data` is then only the first). In all of them IDs and bytes are hex, decimals stay text, and other numbers are JSON numbers.

### 4.1 Types

A field with `?` is optional. "One of" lists are closed when writing; when reading, an unknown value is kept. "Such as" lists are open. An unknown type is kept too, in any collection.

<!-- types: written by `HL_UPDATE=1 cargo test -p hl-schema --test format`; do not edit by hand -->

**Collection `medicines`**

| Type | Data |
| --- | --- |
| `MedicineDefined` | `name` text; `form`? text; `strength`? text; `supplement`? true or false; `code`? code |
| `RegimenStarted` | `medicine` ID of `MedicineDefined`; `dose` dose; `schedule` schedule; `start` date; `end`? date; `route`? text; `prescriber`? clinician; `reason`? text |
| `RegimenChanged` | `regimen` ID of `RegimenStarted`; `effective` date; `dose`? dose; `schedule`? schedule; `end`? date; `changed_by`? clinician; `reason`? text |
| `RegimenStopped` | `regimen` ID of `RegimenStarted`; `effective` date; `reason`? text |
| `DoseTaken` | `medicine` ID of `MedicineDefined`; `amount` decimal; `unit` text; `slot`? slot; `note`? text |
| `DoseSkipped` | `slot` slot; `reason`? text |
| `SupplyUpdated` | `medicine` ID of `MedicineDefined`; `left`? decimal; `unit`? text; `pack_expiry`? partial date; `prescription_until`? date |

**Collection `symptoms`**

| Type | Data |
| --- | --- |
| `SymptomObserved` | `name` text; `severity`? decimal; `scale_max`? decimal; `onset`? moment; `body_site`? text; `suspected`? list of ID or text; `note`? text |
| `SymptomResolved` | `symptom` ID of `SymptomObserved` |
| `MeasurementRecorded` | `kind` text; `values` list of `{name: text, value: decimal, unit: text, can be empty}`, at least 1; `code`? code; `note`? text |
| `DayContextRecorded` | `day` date; `sleep_hours`? decimal; `activity`? text; `food`? text; `alcohol`? text; `stress`? decimal |

**Collection `care`**

| Type | Data |
| --- | --- |
| `AppointmentPlanned` | `starts` moment; `clinician`? clinician; `purpose`? text; `questions`? list of text |
| `AppointmentMoved` | `appointment` ID of `AppointmentPlanned`; `starts` moment; `reason`? text |
| `AppointmentCancelled` | `appointment` ID of `AppointmentPlanned`; `reason`? text |
| `AppointmentCompleted` | `appointment` ID of `AppointmentPlanned` |
| `VisitResultRecorded` | `appointment`? ID of `AppointmentPlanned`; `clinician`? clinician; `summary` text; `findings`? text; `follow_up`? date |
| `DiagnosisRecorded` | `name` text; `status` one of `suspected`, `confirmed`; `clinician`? clinician; `since`? partial date; `code`? code |
| `DiagnosisClosed` | `diagnosis` ID of `DiagnosisRecorded`; `outcome` one of `resolved`, `ruled_out`, `other`; `note`? text |
| `TestOrdered` | `name` text; `clinician`? clinician; `due`? date |
| `TestResultRecorded` | `order`? ID of `TestOrdered`; `name` text; `taken` partial date; `laboratory`? text; `results` list of `{name: text, value: decimal or text, unit?: text, reference?: text, code?: code}`, at least 1 |
| `RecommendationRecorded` | `text` text; `clinician`? clinician; `due`? date |
| `RecommendationClosed` | `recommendation` ID of `RecommendationRecorded`; `outcome` one of `done`, `declined`, `replaced`; `note`? text |
| `ProcedureRecorded` | `name` text; `when` partial date; `place`? text; `reason`? text; `outcome`? text; `complications`? text |
| `HospitalStayRecorded` | `place` text; `admitted` partial date; `discharged`? partial date; `reason`? text; `outcome`? text |
| `VaccinationRecorded` | `vaccine` text; `when` partial date; `dose_number`? number; `batch`? text; `next_due`? partial date |

**Collection `background`**

| Type | Data |
| --- | --- |
| `AllergyRecorded` | `substance` text; `kind` one of `allergy`, `intolerance`, `unknown`; `reaction`? text; `severity`? one of `mild`, `moderate`, `severe`, `unknown`; `confirmed_by`? text |
| `AllergyEnded` | `allergy` ID of `AllergyRecorded`; `reason`? text |
| `NoKnownAllergies` | `confirmed_by`? text |
| `ImplantRecorded` | `device` text; `model`? text; `when`? partial date; `mri_info`? text |
| `ImplantRemoved` | `implant` ID of `ImplantRecorded`; `when` partial date |
| `FamilyHistoryRecorded` | `relation` text; `condition` text; `age_at_onset`? number |
| `LifestyleRecorded` | `topic` text, such as `smoking`, `alcohol`, `occupation`, `diet`; `text` text |
| `PersonDetailsUpdated` | `display_name`? text; `birth_date`? partial date; `sex`? text; `blood_type`? text; `blood_type_source`? text; `height_cm`? decimal; `languages`? list of text |
| `ContactRecorded` | `name` text; `role` text, such as `emergency`, `doctor`, `pharmacy`; `phone`? text; `note`? text |
| `CareWishRecorded` | `kind` text, such as `advance_directive`, `organ_donor`; `text` text |

**Collection `private`**

| Type | Data |
| --- | --- |
| `CycleRecorded` | `start` date; `end`? date; `note`? text |
| `PregnancyRecorded` | `status` text; `due`? date; `outcome`? text |
| `PrivateRecordAdded` | `title` text; `text` text |

**Collection `notes`**

| Type | Data |
| --- | --- |
| `NoteAdded` | `text` text |
| `AttachmentAdded` | `name` text; `media_type` text; `size` number; `blob` 16 bytes; `key` 32 bytes; `sha256` 32 bytes |

**Collection `chat`**

| Type | Data |
| --- | --- |
| `ChatMessageAdded` | `chat` 16 bytes; `from` one of `user`, `assistant`; `text` text |

**Collection `audit`**

| Type | Data |
| --- | --- |
| `AccessLogged` | `accessor` text; `collections` list of text, at least 1; `tool`? text |

**Collection of the target**

| Type | Data |
| --- | --- |
| `EventCorrected` | `target` ID; `data` map; `reason`? text |
| `EventRetracted` | `target` ID; `reason`? text; `places`? list of `{log: 16 bytes, seq: number}` |
| `ConflictResolved` | `conflict` list of ID, at least 2; `keep` list of ID; `reason`? text |

<!-- end of types -->

A **code** is `{system: such as "rxnorm", "atc", "loinc", "icd10", "icd11", "snomed", value: text}`. A **clinician** is `{name: text, specialty?: text, place?: text}`. A **dose** is `{amount: decimal, unit: text}`.

A **schedule** is `{rule, times, zone, follow}`:

- `rule` is one of `{kind: "daily"}`, `{kind: "weekdays", days: [1…7]}` (1 is Monday), `{kind: "every_n_days", n: number, anchor: date}` and `{kind: "as_needed", max_per_day?: decimal}`.
- `times` is a list of `{at: "08:00", amount?: decimal}`. It is empty for `as_needed` and never otherwise; no time is there twice.
- `zone` is an IANA name. `follow` is `zone` (the times are those of the zone) or `traveller` (those of the place where the device is).

`EventCorrected`, `EventRetracted` and `ConflictResolved` are in the collection of the event that they point to. `data` of a correction replaces all of the data of its target; a retraction always wins over a correction. `places` in a retraction says where the target is stored, `{log, seq}`, so that a deleted body can be told from a missing one.

**The same ID twice.** Honest devices never do this. If two different events in a vault have one ID, both count, and corrections, retractions and resolutions name the *place* of their target instead: the first 16 bytes of `SHA-256("hl/copy" ‖ event ID ‖ log ID ‖ u64be(seq))`, without a zero byte after the label.

**A connected app.** Before an app is connected, an owner or editor writes an `AccessLogged` event with `accessor` = the name of the app, `tool` = `"connect"`, `collections`, and three more fields: `app` (app ID), `write` (true or false) and `until` (UTC time at which the access ends). Of several for one app, the one with the highest clock counts. When `until` is over, the next device of an owner or editor disconnects the app.

The rules that make the state of a record out of its events (which doses are planned, what a conflict is, when allergies count as "not recorded") are in section 7 of `ARCHITECTURE.md`.

## 5. Attached files

A file has at most 25,000,000 bytes and a random key of its own. It is filled up with zero bytes to a multiple of 65,536, at least one, and split into chunks of that size.

```
blob  = prefix (19 random bytes), then every chunk
chunk = XChaCha20-Poly1305(key, nonce, 65,536 bytes), no aad; ciphertext and tag have 65,552 bytes
nonce = prefix ‖ u32be(number of the chunk, from 0) ‖ 0x01 for the last chunk, 0x00 for the others
```

The event `AttachmentAdded` has the key, the true size, the SHA-256 of the file and the ID of the blob.

## 6. Admin logs

Who can open an account, and who may read and write a vault, is in two kinds of append-only lists. The server decides the order.

```
entry     = CBOR [1, seq, prev, operation, payload]        payload = CBOR bytes of a map
prev      = H("hl/v1/admin", the entry before it), or 32 zero bytes for the first
signature = Ed25519 over label("hl/v1/admin-sig", entry)
stored as   CBOR [entry, signer public key, signature]
```

An operation or a closed value (role, kind, rights) that a program does not know stops it: it may have taken a right away. A log in which one entry breaks a rule is refused as a whole.

### 6.1 Account log

| Operation | Payload | Signed by |
| --- | --- | --- |
| `genesis` | `epoch` = 1, `kem_pk` of the account, `unlockers` | the first unlocker in the list |
| `add_unlocker` | `epoch` (the current one), `unlocker` | any current unlocker |
| `rotate` | `epoch` (the next one), a new `kem_pk`, `chain`, `remove`: list of `sign_pk`, `sealed`: list of `{sign_pk, sealed_account_key}` for everyone who stays | an unlocker who stays |

`unlocker = {kind, label, kem_pk, sign_pk, sealed_account_key, credential_id?}`. `kind` is `device`, `passkey` or `recovery`. `label` has 1 to 40 bytes and is readable by the server, so it is `device-1` and never a name that somebody chose. A `sign_pk` that was in the log once can never be added again.

### 6.2 Vault log

| Operation | Payload | Signed by a device of |
| --- | --- | --- |
| `genesis` | `vault`, `epoch` = 1, `commit`, `members` (one owner), `logs` | that owner |
| `add_log` | `log` | the member or the app that the log belongs to, by the key in it |
| `add_member` | `member` | an owner |
| `set_role` | `account`, `role`, `closed` | an owner |
| `rotate` | `epoch` (the next one), `commit`, `chain`, `members` (all who stay), `apps` (all that stay), `remove`: list of accounts, `closed` | an owner; any member if `remove` is empty |
| `leave` | `account`, `closed` | that member |
| `grant_app` | `app` | an owner or editor |
| `revoke_app` | `app_id`, `closed` | an owner or editor |

```
member = {account, role: "owner" / "editor" / "logger" / "viewer", kem_pk, sealed_vault_key}
log    = {log, account or app_id, sign_pk}
app    = {app_id, sign_pk, kem_pk, rights: "read" / "read_write",
          keys: [{epoch, collection, sealed_collection_key}]}
closed = {log ID: the last seq that counts, or -1 if none does}
```

- `kem_pk` of a member must be in the log of that account. Its account epoch never goes back. Devices that the account removed up to that epoch do not count in the vault any more.
- Only devices sign, never a passkey or recovery file.
- `closed` lists every open log of whoever loses a right, and no log that the signer may not close. The logs of devices that were removed from an account are closed by the `rotate` that names the newer `kem_pk`; for a member other than the signer, only an owner may do that.
- In a `rotate`, each app gets the keys of the same collections for the new epoch. An app that was connected by a device whose account is no longer owner or editor is *stale* and is left out. If an owner or editor signs, that ends its access, and `closed` lists its open logs too. If a logger or viewer signs, the app stays connected without the new key, its logs stay open, and an owner or editor has to `rotate` again.
- After `leave` and `revoke_app`, somebody has to `rotate`.
- `commit` = `SHA-256(label("hl/v1/vault/commit", vault ID, vault key))` of the key of this epoch. A key that somebody opens and that does not fit is not used. Logs from before `commit` existed have none; once one epoch has it, every later one must.
- A device key speaks only for the accounts for which it added a log in this vault. Anybody can list the public key of somebody else in their own account log. A key that added no log yet speaks for every account of the vault that lists it, and the one with the strongest role counts first.
- A vault always has an owner.

A log keeps the role that its owner had when it was added:

| May write | Owner, editor | Logger | Viewer | App with `read_write` |
| --- | --- | --- | --- | --- |
| `DoseTaken`, `DoseSkipped`, `SymptomObserved`, `SymptomResolved`, `MeasurementRecorded`, `DayContextRecorded`, `NoteAdded` | yes | yes | no | in its collections |
| `AccessLogged` | yes | yes | yes | no |
| Corrections and retractions of what the same account or app wrote | yes | yes | no | in its collections |
| Everything else | yes | no | no | in its collections, but no `ConflictResolved` and no change to what others wrote |

## 7. Links, codes and files

**Link of an app.** What an app shows to ask for access. It holds no secret.

`anamnesis://connect/` and then Base64url of CBOR `[1, name, server, sign_pk, kem_pk, collections, write]`

`name` has 1 to 60 characters, and nobody has checked it. `server` is the address of the server that the app uses. `collections` is a list of what it asks for, each once and in alphabetical order, never `chat` or `audit`. `write` is true if it also wants to add entries. The part after the last `/` has at most 2,200 characters. An example is in `tests-data/app-link.txt`.

**Code of a new device.** Shown as hex, also inside the QR code. It is secret, works once, and for five minutes.

`CBOR [1, pairing ID (16), secret (32), sign_pk (32), SHA-256(kem_pk)]`

The answer of the other device is `encrypt(KDF(secret, pairing ID, "hl/v1/pairing"), CBOR [account ID, seq, hash], CBOR [pairing ID])`, where `seq` and `hash` are those of the newest entry of the account log. The new device refuses an account log that does not contain that entry.

**Invitation.** The account ID as hex. It is not secret.

**Recovery file.** JSON. Whoever has it and a backup, or it and the server, can open everything.

```json
{
  "format": "hl-recovery-v1",
  "account": "64 characters of hex",
  "secret": "64 characters of hex: an unlocker secret"
}
```

**Backup file.** CBOR, without any key or readable health data.

| Field | Value |
| --- | --- |
| `format` | `"hl-backup-v1"` |
| `account_log` | list of admin entries |
| `other_account_logs` | list of the account logs of the other members, needed to check the vault logs |
| `vault_logs` | list of vault logs |
| `entries` | list of entries of all vaults, each log in the order of `seq`. The vault log says which vault a log ID belongs to |

Attached files are not in it.

To open a backup: check the account log; make the KEM key of the unlocker from the `secret`; open `sealed_account_key`; open each earlier account key with `chain`; make the account KEM keys; open `sealed_vault_key` of the own member in each vault; open the earlier vault keys; make the collection keys; read the entries.

**Readable copies.** `hl export` writes JSON (`{"format": "hl-export-v1", …}` with all events as in section 4) or FHIR R4. These files are not encrypted.

## 8. Server

Bodies are CBOR. IDs in paths are hex. An error has a status of 400 or more and a body `{error: a fixed word}`, with more where a client needs it to go on: `time` (Unix seconds), `seq` (the next free one in that log), `cursor`, `log`, `next` (the next `seq` of an entry log) or `vault`. A request without an answer in the table gives an empty map.

**Signature.** Every request carries it, also the WebSocket handshake, except those with a star below:

```
signature = Ed25519 over label("hl/v1/request", method, 0x00, path and query, 0x00,
                               SHA-256(body), u64be(Unix seconds), nonce (16 bytes))
```

| Header | Value |
| --- | --- |
| `hl-account` | account ID or app ID, hex |
| `hl-key` | public signing key, hex |
| `hl-time` | Unix seconds, decimal |
| `hl-nonce` | 16 random bytes, hex; never used twice |
| `hl-signature` | hex |
| `hl-body` | SHA-256 of the body, hex; only for `PUT` of a blob |

If the clock is wrong by more than five minutes, the answer is 401 `clock` with the time of the server; sign again with that. The signature of a request to `/v1/ai/` covers an empty body, because its real one is sealed for the enclave after signing.

| Request | Body | Answer |
| --- | --- | --- |
| `POST /v1/accounts` | `{seq: 0, entries: [admin entry]}` | |
| `DELETE /v1/account` | | |
| `GET /v1/accounts/{account}/log?from=SEQ` | | list of admin entries |
| `POST /v1/account/log` | `{seq: of the first entry, entries, ticket?}` | |
| `GET /v1/passkeys` | | list of credential IDs |
| `POST /v1/passkeys/options` * | | JSON `{ceremony, options}`. With a signature: for one more passkey of this account, so its others are excluded |
| `POST /v1/passkeys` | JSON `{ceremony, credential, proof}` | |
| `POST /v1/signin/options` * | | JSON `{ceremony, options}` |
| `POST /v1/signin` * | JSON `{ceremony, credential}` | `{account, log, proof, ticket}` |
| `POST /v1/pairings` * | `{id, kem_pk}` | |
| `GET /v1/pairings/{id}` * | | `{kem_pk, reply}`; `reply` is `null` until there is one |
| `PUT /v1/pairings/{id}` | `{reply}` | |
| `GET /v1/vaults` | | list of `{vault, seq, cursor}` |
| `POST /v1/vaults` | `{seq: 0, entries: [admin entry]}` | |
| `DELETE /v1/vaults/{vault}` | | |
| `GET /v1/vaults/{vault}/log?from=SEQ` | | list of admin entries |
| `POST /v1/vaults/{vault}/log` | `{seq: of the first entry, entries, cursor: the newest known}` | |
| `GET /v1/vaults/{vault}/entries?after=CURSOR` | | `{cursor, seq, more, used, entries: [[cursor, entry]]}`; `used`: how full the record is for whoever asks, in percent |
| `POST /v1/vaults/{vault}/entries` | `{seq: newest known of the vault log, entries: [entry]}`, up to 100 | `{cursor}`, or 403 `record_full` |
| `DELETE /v1/vaults/{vault}/entries/{log}/{seq}/body` | | |
| `PUT`, `GET`, `DELETE /v1/vaults/{vault}/blobs/{id}` | the blob itself | the blob itself; for apps 403 `not_for_apps` |
| `PUT /v1/devices/push` | `{platform: "apns" / "apns-sandbox" / "fcm" / "none", token}` | |
| `POST /v1/timers` | `{vault, timers: [{id, fire, cancel_hash, accounts}], cursor?}` | |
| `DELETE /v1/timers/{id}` | `{cancel}` | |
| `GET /v1/stream` | WebSocket | binary messages `{vault, cursor}` |
| `GET /v1/ai/{path}` * | | the attestation of the enclave, as it comes from there |
| `POST /v1/ai/{path}` | sealed for the enclave | sealed by the enclave |
| `POST /v1/billing/webhook` * | | always 503 `billing_not_configured` for now |

\* works without a signature.

`proof` (hex in JSON, bytes in CBOR) is the signature of the passkey's signing key over `label("hl/v1/passkey", account ID)`. A program that signs in must check it: otherwise the server could answer with an account of its own. `credential` is what WebAuthn gives, as JSON, without the PRF output; the server refuses a request that contains it.

**Alerts.** The server must not learn what an alert is about, so the ID of a timer and the word that ends it come from the vault key. `slot` is the text of section 4.

```
timer ID     = first 16 bytes of KDF(vault key, vault ID, label("hl/v1/timer", slot))
cancel       = KDF(vault key, vault ID, label("hl/v1/timer-cancel", slot))
cancel_hash  = SHA-256(cancel)
```

## 9. On a device

These are not for exchange, and a program that wants to read a record should use a backup.

- The database is SQLCipher 4 with a random raw key of 32 bytes. It holds the logs and entries as above, still encrypted by collection.
- The device secret is 64 bytes: the key of the database, then the unlocker secret of the device. It is in the key store of the system.
- A question of `hl mcp` to the desktop app lies in the database under `KDF(vault key, vault ID, label("hl/v1/local-ask", ID of the question))`.
