# Anamnesis for Android

Kotlin, Jetpack Compose and Material 3. Android 10 (API 29) or newer. Everything about data, keys and the network is in the Rust core (`crates/mobile`).

| Flavour | Data | Network |
| --- | --- | --- |
| `real` | The user's records | `INTERNET`, used by the core |
| `demo` | Invented people in the real core, in a new folder at every start | No `INTERNET` permission |

## Build

Needs JDK 21, the Android SDK (platform 37.2, NDK 30.0.16248370), Rust with the `aarch64-linux-android` and `x86_64-linux-android` targets, `cargo-ndk` and `cargo-gc`. Put `sdk.dir=…` in `local.properties`.

```sh
./gradlew assembleDemoDebug
./gradlew assembleRealDebug -Panamnesis.abis=arm64-v8a -Panamnesis.serverUrl=https://your.server
./gradlew testRealDebugUnitTest lintRealDebug
./gradlew testRealDebugUnitTest -Pscreenshots=/some/folder   # also keeps a picture of every page
```

Gradle builds the core and generates the Kotlin bindings; neither is checked in. Leave `anamnesis.abis` out to build for phones and emulators.

## Where things are

- `data/`: reads the JSON of the core, keeps the device secret (wrapped by a key in the Android Keystore), settings, and the lines of the emergency card.
- `system/Outside.kt`: alarms, notifications, the card, the daily work and pushes. `system/AppLock.kt`: the lock of the app.
- `ui/`: the pages. `Forms.kt` draws the forms that the core's type table describes, so a new event type needs no new page.
- `src/sample`: the invented people, compiled into the demo app and the tests only.
- `system/OpenSslCpu.kt`: a workaround for an OpenSSL crash on CPUs that have `sve2` without `sve`. Remove it when OpenSSL fixes its check.

## Rules that the code depends on

- Reminders are `AlarmManager` alarms, set again after every change, after a restart, after a change of the clock or the zone, and once a day. At most 64. Android lets the user forbid exact alarms; then they can be late, and Today says so.
- The text of a reminder waits only in the memory of the system. It names no medicine unless the user asks for it.
- What was typed is never in the saved state of Android. The activity handles changes of the screen itself, and the routes hold only IDs.
- The list of recent apps shows a blank page. Up to Android 12 this needs `FLAG_SECURE`, which also stops screenshots; on newer versions screenshots work.

## Try it with a real server

Real passkeys need a server with a domain. The debug build of `real` can use passkeys made in software instead:

```sh
cargo run -p hl-sim --bin hl-testserver                # prints: ready http://localhost:PORT
adb reverse tcp:PORT tcp:PORT                          # the core allows plain HTTP only to localhost
adb shell setprop debug.anamnesis.server http://localhost:PORT
adb shell setprop debug.anamnesis.passkey creation     # or signin, or none; "" for the phone's own passkeys
```

The three kinds are passkeys that give their key when they are made, only when they are used, and never. `./gradlew checkSoftwarePasskey` looks into the finished apps to prove that the software passkey is in the debug app and not in the release app.

## Before a release

- Choose the final application id, signing key and server address. The id and address are placeholders, and no signing key is set.
- Passkeys work only when the server has `HL_ANDROID_PACKAGE` and `HL_ANDROID_CERTIFICATES`, so that it serves `/.well-known/assetlinks.json`.
- Pushes need Firebase Cloud Messaging. Its keys do not exist yet (`HUMAN.md`).
