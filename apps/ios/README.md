# Anamnesis for iPhone and iPad

SwiftUI, iOS and iPadOS 18.4 and later: before that, a passkey used from another phone gives a different key. The screens follow `docs/simple-app.md`. All data, keys and network calls are in the Rust core (`crates/ffi`).

| Path | What it is |
|---|---|
| `App/`, `Config/` | The thin app target: entry point, texts, icon, settings |
| `AnamnesisKit/Sources/AnamnesisKit` | Screens and logic |
| `Widgets/`, `Intents/` | The widget and its three buttons |
| `AnamnesisKit/Sources/AnamnesisGlance` | What the app and the widget share: the snapshot and the views. No Rust core. |
| `AnamnesisKit/Sources/AnamnesisCore` | Generated Swift bindings, not checked in |
| `AnamnesisKit/Sources/AnamnesisDemo` | A fake core with invented data, for tests, previews and the Demo configuration |

## Build

Once, with full Xcode opened and its licence accepted:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/build-core.sh --ios          # again after every change in crates/
open Anamnesis.xcodeproj
```

- **Anamnesis Demo** scheme: runs in a simulator with invented data. No server or signing needed.
- **Anamnesis** scheme: needs a server. Create `Config/Local.xcconfig`:

```
DEVELOPMENT_TEAM = ABCDE12345
ANAMNESIS_DOMAIN = health.example.com
```

The server must have `ANAMNESIS_APPLE_APP_IDS=ABCDE12345.app.anamnesis`, or passkeys do not work.
The team also needs the App Group `group.app.anamnesis`, for the widgets.

## Widget

The app writes `glance.json` into the App Group: the next appointments, with names only if the user wants that. It is readable only while the phone is unlocked, and too old after a week. The widget never sees the record or its keys. Its buttons only open the app at the scan or the question.

## Add a record

"Add a record" on the Home screen and "Add" in Records open the same list, `AddSheet`. Inside a group the form opens at once, or a short list when there are several kinds. `AddKind` decides what is in the list and in which order.

- One field is enough. `NeededField` puts it on top, opens the keyboard and says that the rest is optional.
- `SavedPage` shows the new record with "Undo", also after a scan. A medicine offers reminders, an appointment offers the calendar. "Undo" marks the record as made by mistake and takes its reminders away.

## After the server went back to an older copy

The core throws `ServerRestored` at the next sign-in, and `SignOutElsewhereScreen` has one way on: "Sign out everywhere else". Nothing starts by itself.

- `LateScreens.swift` shows what others wrote although their access had ended. Nothing of it counts until the user keeps it, one entry at a time. The list is read again after each decision, because an older version may take the place of the one that went.
- The author is the agent's name or "Another phone: one of yours, or a stolen one". Never show the entry's own source: a thief can choose it.
- The pages of a late document come from `lateEntryFile`. `documentFile` would show the user's real pages under someone else's text; `PageSource` keeps the two apart.
- After any "Sign out everywhere else", files that only older versions of a document name are offered for deletion once.

## Symptoms

`FeelingNote` saves when a strength is chosen. "Undo" marks that entry as made by mistake, because deleting forever needs the network. `SymptomSeries` prepares every chart: days without a note stay empty and are never joined. "Remind me to note this" adds one daily reminder that says only "How do you feel?".

## Medicines in the Reminders app

The app sends no notifications of its own. An old reminder is dangerous, so:

- `MedicinePlan` turns a medicine into repeating reminders, or says why that is not possible. It never rounds a plan. Tapers become one series per step.
- `MedicineSync` compares that with the list "Anamnesis" at every opening, after every change and in the background. A changed dose or time is rewritten at once, a stopped medicine is removed, and the user is told.
- Each reminder has a mark in its notes: hashes, and the time of the last change to the medicine. So phones that share the list through iCloud recognise each other's reminders. A phone where the user did not add a medicine corrects and removes, but never adds. A phone whose records are older than the reminder leaves it alone and says so.
- What the user deleted stays deleted until they add it again.
- The background refresh is best effort. It does nothing while the phone is locked, because the key to the records is locked too.
- An unticked repeating reminder may not ring the next day. Each check moves it on, and the user reads "Tick the reminder each time" before adding one.

`CalendarSync` does the same for appointments, one way, in a calendar of its own. `EventKitStore` is the only code that talks to EventKit.

## Apple Health

`HealthImport` copies finished days of steps, sleep, resting pulse and weight into the records while the app is open. `HealthKitStore` is the only code that talks to HealthKit. The rules are in `docs/health-connect.md`. The Demo app has invented values and no HealthKit entitlement; the team of the real app needs the HealthKit capability.

## AI chat

`Core/ChatCore.swift`, `Model/ChatSession.swift` and `Screens/ChatScreens.swift`, as in `docs/chat.md`.

- Off until the user allows it. `AIConsent` names the data, the company (Tinfoil) and who cannot read it, as App Review 5.1.2(i) asks. Keep it true when the service changes. One permission covers scans and questions.
- The approval sheet shows only what the core sends: title, kind, date, earlier version. Its three buttons look the same and stay visible.
- The demo has scripted answers and says so. Its approval gate is real.

## Test on a Mac, without Xcode

```sh
scripts/build-core.sh --macos --debug
scripts/test.sh
```

After changing a text, run `scripts/update-strings.sh`. It keeps translations.

## Test in a simulator

```sh
scripts/screens.sh                   # the Demo app and every widget: light, dark and the largest text, saved in screens/
scripts/e2e.sh                       # the real app with a real server; how to build the host is in the script
```

Both make their own simulators and delete them. `e2e.sh` uses a software passkey that is only in Debug builds; `scripts/check-release.sh` proves that. System passkeys, Face ID, the camera, the background refresh and a locked phone need a real device.
