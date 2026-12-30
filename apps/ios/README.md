# Anamnesis for iPhone and iPad

SwiftUI, iOS and iPadOS 18.4 and later: before that, a passkey used from another phone gives a different key. Everything about data, keys and the network is in the Rust core (`crates/mobile`).

| Path | What it is |
|---|---|
| `App/`, `Config/` | The app target: entry point, icon, settings |
| `AnamnesisKit/Sources/AnamnesisKit` | Screens and model |
| `AnamnesisKit/Sources/AnamnesisShared` | Opens the core; used by the app and the notification extension |
| `AnamnesisKit/Sources/AnamnesisGlance`, `Widgets/` | The emergency card as a widget. No core: it reads only the lines that the user picked |
| `Notifications/` | The extension that turns a neutral push into the reminder text |
| `AnamnesisKit/Sources/AnamnesisCore` | Generated Swift bindings, not checked in |
| `AnamnesisKit/Sources/AnamnesisDemo` | Invented people for the Demo configuration and the tests |

## Build

Once, with full Xcode opened and its licence accepted:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/build-core.sh --ios          # again after every change in crates/
open Anamnesis.xcodeproj
```

- **Anamnesis Demo**: runs in a simulator with invented people and the real core. No server or signing needed.
- **Anamnesis**: needs a server. Create `Config/Local.xcconfig`:

```
DEVELOPMENT_TEAM = ABCDE12345
ANAMNESIS_DOMAIN = health.example.com
```

The server must have `HL_APPLE_APPS=ABCDE12345.app.anamnesis`, or passkeys do not work. The team needs the App Group `group.app.anamnesis` (records, card, and the key shared with the extension) and push notifications.

## Rules that the code depends on

- The core returns JSON, and `Data/Models.swift` reads it. A new field in the core is harmless; a removed one fails `RecordTests`.
- Forms are not written by hand: `Forms/` draws what the core's type table describes. So a new event type needs no new screen.
- Every screen of one record starts with the person. With more than one person, the quick log asks every time for whom it is.
- Reminders are planned again after every change, at most 64 (the limit of iOS), and name no medicine unless the user asks for it.
- The lock is a window above all others. While it covers the app, the windows below are hidden from VoiceOver too.
- Names that the user gives to devices and members stay on this phone.

## Tests

```sh
scripts/build-core.sh --macos --debug && scripts/test.sh   # the package, with the real core, on this Mac
scripts/screens.sh                                         # the Demo app: light, dark, largest text; pictures in screens/
scripts/e2e.sh                                             # the real app with a real server on this Mac
```

The last two make their own simulators and delete them. `e2e.sh` uses a passkey made in software that is only in Debug builds; `scripts/check-release.sh` proves that. System passkeys, Face ID, the camera, pushes and a locked phone need a real device.

After changing a text, run `scripts/update-strings.sh`. It keeps translations.
