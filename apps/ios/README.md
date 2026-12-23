# Anamnesis for iPhone and iPad

SwiftUI, iOS 18 and later. All data, keys and network calls are in the Rust core (`crates/ffi`).

| Path | What it is |
|---|---|
| `App/`, `Config/` | The thin app target: entry point, texts, icon, settings |
| `AnamnesisKit/Sources/AnamnesisKit` | Screens and logic |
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

## Test on a Mac, without Xcode

```sh
scripts/build-core.sh --macos --debug
scripts/test.sh
```

After changing a text, run `scripts/update-strings.sh`. It keeps translations.
