# Anamnesis architecture

> **Changed on 2026-12-24:** accounts use passkeys only. [accounts.md](accounts.md) wins where this document disagrees.

Status: draft for review, 2026-12-23. Record types and rules live in `../Personal health record schema.md`.

## Decisions made

| Topic | Decision |
| --- | --- |
| Encryption | End to end. The server stores ciphertext and never holds keys. |
| Accounts | One person per account. Sign-up and sign-in with passkeys. |
| Recovery | Printed recovery key; new devices are added by QR code from an existing one. |
| Agents | Any AI agent may use the CLI after explicit user consent. |
| Audience | Public product. US and Southeast Asia are likely first markets, not settled. |
| First AI features | Scan to proposals, questions answered with record links, pre-visit summary. No interpretation of results and no interaction warnings. |
| Server | One Rust binary, Postgres, S3-compatible storage, self-hostable. |
| Build order | Core and CLI, server and sync, Android, iOS. |

## Components

```
Android (Compose)   iOS (SwiftUI)   CLI
        \  UniFFI  /                 |
         Rust core: schema, rules, crypto, sync, Tinfoil client
                         |
              Server: passkeys, ciphertext, Tinfoil relay
                 |                          |
          Postgres + S3             Tinfoil enclaves
```

Planned crates: `core` (records and rules, no I/O), `crypto`, `store` (encrypted local database), `sync`, `ai` (Tinfoil), `ffi` (UniFFI), `protocol` (types shared with the server), `cli`, `server`.

## Keys

- **Account key:** random, made on the first device. It is never sent unwrapped.
- **Collection keys:** one random key per collection, versioned so it can be rotated. Each is wrapped for every principal that may read it, and once under the account key so that a passkey or recovery unlock can open it.
- **Wrapped copies of the account key**, stored on the server:
  - one per device, for a key protected by Android Keystore or the Secure Enclave
  - one for the recovery key
  - one per passkey, when it supports the PRF extension
- **PRF is a convenience, not a requirement.** A passkey without it can sign in, but unlocking then needs another device or the recovery key.
- **Signing keys:** each device and each agent has its own. Every record version is signed.

Losing every device, the recovery key and every PRF passkey means the data is gone. Sign-up must say so and check that the recovery key was saved.

## Sync

The server keeps an append-only log of encrypted record versions per account.

- **Visible to the server:** account, random record ID, collection ID, version, author key, padded size, upload time. Record type and all dates of care are encrypted.
- **Conflicts:** an upload names the version it replaces. If that is no longer current, the server refuses it, the client keeps both versions and the user picks (rules 3 and 4).
- **Tampering:** encryption binds each version to its account, collection, record and version number, so the server cannot swap them. Clients remember the last log position and hash to detect a rollback. A brand-new device cannot detect one alone; the QR handover passes it the current position.
- **Deletion:** permanent deletion removes the ciphertext of every version and leaves a tombstone. Backups expire on a published schedule.

## AI agents

An agent runs on the user's computer with shell access. It can bypass anything enforced only by the CLI, so the important limits are cryptographic.

1. `anamnesis connect` creates an agent key and shows a pairing code.
2. The phone shows the agent's name, the collections, read or read-and-propose, and the expiry. It warns that the agent's own AI provider will see what it reads, outside Tinfoil.
3. On approval, the phone wraps only those collection keys to the agent key.

- **Never in the CLI:** the account key, or keys to collections that were not granted.
- **Agents can only propose.** Every client treats a version signed by an agent key as `proposed`, whatever it claims. Only a device signature can confirm.
- **Collections are the real boundary.** A limit by record type within a collection would be enforced only by the CLI. Sensitive records and raw wearable chunks therefore need their own collections, both off by default.
- **Revoking** stops access and rotates the collection keys. It cannot recall what the agent already read, and the consent screen says so.
- Records can contain text from scans, so CLI output marks record content as data, not instructions.

## Known security limits

- **Stolen device.** Revoking a device stops its access and rotates collection keys, but it still held the account key. Someone who extracts that key could keep reading new records or enrol a new device, with help from the server or a synced passkey. Rotating collection keys does not stop them. The fix is replacing the account key, authorised by the recovery key. It is not built yet and must be before launch. Until then the app must say that a stolen, unlocked device may need a new account.
- **Revoked agents** keep the old keys. With the server's help they could open old records they were allowed to read but never fetched.
- **A malicious server** can still withhold recent changes, delete data or refuse service. Devices detect conflicting histories only once they receive each other's records.

## Tinfoil

- The core uses the Rust SDK (`tinfoil-rs`, pinned to a tag) in EHBP mode, through our server.
- The server checks the user's session, applies quotas, adds the API key and forwards the sealed body. It also relays attestation documents, which the client verifies itself.
- **The server sees** who made a request, when, its size, the URL and the headers. It does not see the content.
- If verification fails, the request is not sent. There is no fallback to another provider.
- EHBP does not authenticate the end of a response, so the client checks that every answer is complete before using it.
- AI output is validated against the schema and saved as `proposed`. An unreadable dose stays empty (rule 5).

## Tested on 2026-12-23

| Check | Result |
| --- | --- |
| `tinfoil-rs` v0.3.1 builds for Android arm64 and x86_64, API 29, NDK 30 | Passed; 7.4 MB and 8.9 MB libraries |
| Live router attestation in EHBP mode, from macOS | Passed |
| Running on an Android device | Not tested |
| iOS build | Not tested: needs full Xcode, only the command line tools are installed |
| Inference and document conversion, directly or through a relay | Not tested: needs a Tinfoil API key |

## Suggested schema changes

- Remove `profile` from the envelope and drop the family item from the open decisions: accounts are individual.
- Add default collections: `general`, `sensitive`, `wearable_raw`.
- Allow both RxNorm and ATC codes. `Term.codes` is already a list, so version 1 need not choose.
- Rule 10 names only medicines, doses and allergies for user confirmation. Extend it to every AI proposal, since only `confirmed` records count as fact.

## Before launch

- Legal review: FTC Health Breach Notification Rule, Washington My Health My Data Act, whether HIPAA applies, and privacy law in each Southeast Asian market.
- Google Play health apps declaration, and Apple's health data and AI disclosure rules.
- Tinfoil: Enterprise terms, BAA if needed, and hosting regions, which its docs did not state.
- Independent review of the key design and sync protocol.
