# Accounts: passkeys only (2026-12-24)

Decided by the user: no recovery words, and no metadata about connected devices. "It was overengineering." **This document wins** over docs/architecture.md, docs/contracts.md, docs/round-3.md and docs/round-4.md where they disagree. Nothing is released, so nothing needs to stay compatible: delete old code, routes, tables and tests rather than hiding them.

> [round-5.md](round-5.md) makes two parts more exact: the key generation, and the order of "Sign out everywhere else".


When in doubt, choose what an older person can do alone.

## What the user sees

| Action | Steps |
| --- | --- |
| Sign up | One button, Face ID or fingerprint, done |
| New phone | "Sign in", Face ID or fingerprint, done. No words, codes or approval from another phone |
| Other kind of phone (iPhone to Android) | The system's own "use another device" sheet, then one offer: "Add a passkey to this phone" |
| Lost or stolen phone | On any other phone: sign in, then "Sign out everywhere else" |
| Delete account | Passkey, then a date 7 days away. Signing in before that date offers "Keep my account" |

Settings, Account has four items: Add a passkey, Sign out everywhere else, Sign out, Delete account.

One plain sentence at sign-up, without a checkbox or a test: "Your passkey is the only key to your records. It is saved in your Apple or Google account. If you lose that account and all your phones, nobody can open your records, not even us." On iPhone, say "your Apple account or password manager"; on Android, "your Google account or password manager".

## Keys

- **PRF is required.** The random account key is stored only wrapped under each passkey's PRF output. If a passkey gives no PRF result, sign-up stops before an account exists, with a clear message. An added passkey without it is refused too.
- The wrap also holds, authenticated, a **generation** that rises by one only at "Sign out everywhere else". A new wrap copies it from the wrap that was just opened, never from a served state. A phone stores the highest generation it has opened, and accepts another account key only with a higher one. So a dishonest server cannot lead it back to a key that a thief has.
- Limit: a brand-new phone has no memory, so a dishonest server that works with the thief can still show it the old account.
- A sign-in proves the account by itself: only the PRF secret opens the wrap, which is bound to the account id. So phones compare no words, and the account key is pinned after the first unlock, as before.
- Each installation still makes its own signing key with a **random id**, because every record version is signed. The server stores that id, its public keys and its cert: no name, model, platform, last use, address or user agent, in tables or logs. `recorded_by` stays that random id.
- Passkeys have no names, dates or list. The app may show how many there are.
- Agents are different: the user gives them access, so their name, collections, rights and expiry stay, as does ending their access. Their pairing (code and six words) stays unchanged.

### Password managers

The Android app offers whatever password managers the user has turned on (Android 14 and later), and names none of them. What we know, from their issues and others' tests on 2026-12-25, **not from a phone of ours**:

- **Google Password Manager:** gives a PRF result.
- **Samsung Pass:** gives it only when the passkey is used, not when it is made. The app then asks to confirm once more ("Confirm" in `finish_sign_up`). It may also send a maker's certificate nobody asked for, sometimes a broken one; the server ignores it.
- **KeePassDX:** needs a version with PRF; ask testers for 4.6.0 or later. Version 4.5.9 fixed the result, so a passkey used with us before that may no longer open the records.
- **KeePassXC** may compute another PRF result than KeePassDX for the same passkey. So a passkey in a shared KeePass file may not open the records from the other program. This does no harm, but the user needs the first program or a second passkey.

## Sign out everywhere else

One request, all or nothing, from a passkey session under 5 minutes old. It replaces `replace-key`; no freeze, no second set of words.

1. New account key and new collection keys. The account key is wrapped only for the passkey just used.
2. Every other installation, agent and passkey loses access. The screen says so before the tap, and offers to add a passkey afterwards.
3. Old versions stay verifiable: their authors' certs are signed again by the new key, as `replace-key` does now.
4. Another phone of the user finds its access ended, asks for the passkey, and goes on with its unsent changes. It opens the new account key through PRF; no signature by the old key is needed. The account id must be the same.
5. **Nothing readable on this phone is deleted before the server is proven to hold it** (findings 1 and 2 in round-4.md). Use the phone's own keys as well as the account copies. Files missing on the server are restored from its kept copies or uploaded again, without asking. If something cannot be read any more, say so before the last step.

**The hold.** It comes first, right after the passkey, so that a stolen phone cannot get in the way. While it holds, every other session and sign-in key gets `busy`; nobody else can write, upload, delete, enrol or add a passkey. It ends on success, on cancel, 5 minutes after the holder's last request, or 60 minutes after the sign-in. A new passkey sign-in can take it over at once. After its first 5 minutes, the holder's session may only read, restore files, hold or release, and sign the others out.

If the passkey itself may be known to a thief (they know the phone's passcode), the app says: change your Apple or Google password too.

## What needs a fresh passkey

Signed-in phones can read and write records alone. These need a passkey session under 5 minutes old, so a thief with an unlocked phone cannot do them: enrolling an installation, adding a passkey, signing out everywhere else, deleting the account, keeping it.

Agents are approved and ended by a signed-in phone, after its own unlock. A phone may end its own access when signing out. An installation limit must never lock the user out: at the limit, offer "Sign out everywhere else".

## Removed

Recovery words, principal and login; the words reminder; freeze; deleting at once; moving to a new account and everything about left-behind changes and chats; the review of a removed device, restored files and automatic withdrawals; phone-to-phone QR and the six words between phones; device names and list; passkey names and list; the routes, tables, FFI calls, screens, texts and tests for all of these.

## Kept

Encryption, signatures, manifest and log checks; agents and their consent; 7-day deletion; files kept for 30 days after a deletion on the server; `busy`; local database encryption; app lock; history of every record. Findings 3, 4 and 7 of round 4 still need their fixes. From finding 5 only this stays: a withdrawn day never blocks a new import.

## Tests that must exist

- Sign-up, a second phone and a third by passkey alone; unsent changes survive "Sign out everywhere else" on both sides.
- A hostile server: wrong wrap, another account's wrap, older account state, false certs, missing account copies, a lie about success.
- A thief with an unlocked phone but no passkey can do none of the protected actions; after "Sign out everywhere else" they read and write nothing new.
- A passkey without PRF never leaves an account that cannot be opened.
- The database and logs of a used server hold no device name, model, address or user agent.
