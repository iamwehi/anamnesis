# Before launch

Known and accepted for a first test with a few people. Each needs a decision or a fix before the public launch.

## Security and data (fifth review, `docs/reviews/security-5-proofs.rs`)

- **Hidden change after a restore (a1):** if the user edits a record while another phone's late change to it is waiting, that change leaves the list. It stays only in the history.
- **Swapped page (a3):** a thief makes a document name another file and deletes the real one. The sign-out does not bring the real file back; the app only says that a file is missing. Saving the old version from the history restores it on a phone that still has the file.
- **Entry not offered after a restore:** if a thief's newest version is a rejection, or marks a record that never counted as an error, the real version under it is missing from the list of late entries. It stays in the history and in the list of problems, and comes back when the phone that wrote it signs in. Found by reading, not tested.
- **Dropped entries:** until the last decision about a record, other phones still show a version that was dropped on one phone.
- **Deletion after a restore:** if a phone deletes something after a restore and is then lost, the record comes back.
- **Older files:** a phone that is new to the account and signs everyone out brings back deleted older files that the server still keeps. If the server loses an older file, phones do not upload it again.
- **"Ruled out" (c1):** a page that corrects itself in another sentence can still be misread. Every such result carries a note, and the user checks it before saving.
- A hostile server working together with a thief was tested only in part.

## Never tested

- Real passkeys on real phones, and the providers' support for PRF: Google Password Manager, Samsung Pass and KeePassDX first ([accounts.md](accounts.md), Password managers).
- The Health Connect import on a real phone with a real watch, and on Android 13 with the separate app. On an Android 15 emulator it works. Also with Samsung Health and Google Health themselves: whether the menu names in our help are right, and whether past days arrive.
- The Apple Health import on an iPhone with a Watch: the day totals against the Health app, and where that app shows what Anamnesis may read. The App ID needs the HealthKit capability, and App Store Connect asks how health data is used.
- The live Tinfoil service and a real model, in scans and chat.
- Docker, S3 storage, a real domain, and a restore of a real backup.

## Decisions and work outside the code

- The address is `anamnesis.powehi.dev` (2026-12-25), the default in both apps. Passkeys are tied to it, so keep it or change it before the first real user.
- Legal review, and the markets to start in; emergency words and numbers in their languages.
- App signing and store accounts; a higher Tinfoil tier.
- Google Play's health apps form and data safety section, and a privacy policy that matches the page `HealthPrivacyActivity` shows.
