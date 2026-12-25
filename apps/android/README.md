# Anamnesis for Android

Kotlin, Jetpack Compose and Material 3. Android 10 (API 29) or newer. All records, keys and network calls belong to the Rust core (`crates/ffi`).

## Two apps

| Flavour | Data | Network |
| --- | --- | --- |
| `real` | The Rust core only | `INTERNET`, used by the core |
| `demo` | An invented person, kept in memory (`app/src/fake`) | No `INTERNET` permission |

## Build

Needs JDK 21, the Android SDK (platform 37.2, NDK 30.0.16248370), Rust with the `aarch64-linux-android` and `x86_64-linux-android` targets, `cargo-ndk` and `cargo-gc`. Put `sdk.dir=…` in `local.properties`.

```sh
./gradlew assembleDemoDebug
./gradlew assembleRealDebug -Panamnesis.abis=arm64-v8a -Panamnesis.serverUrl=https://your.server
./gradlew testDemoDebugUnitTest testRealDebugUnitTest lintRealDebug
./gradlew testDemoDebugUnitTest -Pscreenshots=/some/folder   # also draws the main screens
```

Gradle builds the core and generates the Kotlin bindings; neither is checked in. Leave `anamnesis.abis` out to build for phones and emulators. `-Panamnesis.hostTargetDir=…` makes the bindings in a target folder that other Rust work uses too.

## Try it with a real server

Real passkeys need a server with a domain. The debug build of `real` can use passkeys made in software instead, which work with a server on this computer:

```sh
cargo run --manifest-path e2e/Cargo.toml               # prints: ready http://localhost:PORT
adb reverse tcp:PORT tcp:PORT                          # the core allows plain HTTP only to localhost
adb shell setprop debug.anamnesis.passkey creation     # or signin, or none; "" for the phone's own passkeys
```

The three kinds are passkeys that give the output that protects the records when they are made, only when they are used, and never. On the first page of the app, choose ⋮ and set the server to that address. The commands of the program (another phone, an AI agent) are at the top of `e2e/src/main.rs`.

The software passkey is in `app/src/realDebug`, so a release build does not compile it. `./gradlew checkSoftwarePasskey` looks into the finished apps to prove that: it must be in the debug app and may not be in the release app. `assembleRealRelease` and `bundleRealRelease` always run their part of the check.

`e2e/run.py demo` and `e2e/run.py real --host PROGRAM` do this by script on a running emulator with the debug apps installed. They check the results on both sides, save screenshots in `e2e/screens`, and fail when the keyboard covers the field that is typed in. `demo` counts the taps of the main tasks with the largest text. They erase the tested app's data on that emulator, put a widget on its home screen, and change its clock and time zone for a while. Use an emulator made for tests.

## Before a release

- Choose the final application id, signing key and server address. The id and address are placeholders, and no signing key is set.
- Passkeys work only when the server's domain serves `/.well-known/assetlinks.json` with this app's id and signing certificate.

## Where things are

- `data/HealthRepository.kt`: everything the screens can ask for. `CoreRepository` (real) and `FakeRepository` (demo, tests) implement it.
- `calendar/`: the app's own local calendar, for appointments, medicine reminders and the daily "How do you feel?". One way: events follow the records. The links between them are stored only on the device. `MedicinePlan.kt` turns a schedule into repeating events, or says why that is not possible. It compares the result with the doses that the core plans, and makes no reminder if they differ.
- `DailySync.kt`: gets changes from other phones once a day, so that no reminder shows an old dose for long. It needs no unlocked phone, and shows nothing.
- `AnamnesisApp.keepUp()`: brings the widget and the calendar in step after every change, and clears them when the account is gone from the device.
- `health/`: the import from Health Connect, when the app opens. `HealthStore` is what is read; `SystemHealthStore` (only in `real`) asks Health Connect, and `FakeHealthStore` gives invented days. `HealthImport` decides when and what to read; the core decides what is written. See `docs/health-connect.md`.
- `widgets/`: one Glance widget. It draws a small sealed snapshot and never opens the records.
- `ui/kit/Theme.kt`: the teal of the icon in light and dark, on every phone. `ThemeTest` checks the contrast.
- `ui/screens/Feel.kt`, `Symptoms.kt`: noting a symptom in three taps, and its page with the chart.
- `ui/screens/Found.kt`: what a scan or an agent suggests, as one card for each thing.
- `ui/screens/Chat.kt`: the AI chat. What may be sent is decided in the core. The page that asks before sensitive records shows only what the core lists, never the AI's words. The demo's answers are written in `FakeRepository`.
- `ui/screens/Late.kt`: only after the server was restored from a backup. Shows what others wrote after their access had ended. Each entry is kept or deleted on its own.
- `forms/`: one description per record type, used to edit, show and compare records.
- `security/`: the Keystore-backed store and the app lock.
- `app/src/real/…/OpenSslCpu.kt`: a workaround for an OpenSSL crash on CPUs that have `sve2` without `sve`. Remove it when OpenSSL fixes its check.
