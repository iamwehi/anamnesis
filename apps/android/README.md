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

`e2e` runs a server, the account's first device and an AI agent on this computer. The app joins as the second device, so no passkey is needed.

```sh
cargo run --manifest-path e2e/Cargo.toml     # prints: ready http://localhost:PORT
adb reverse tcp:PORT tcp:PORT                # the core allows plain HTTP only to localhost
```

In the app, set the server to that address and choose "Connect with my other device". Then type `approve CODE` in the program. Its other commands are at the top of `e2e/src/main.rs`.

`e2e/run.py demo` and `e2e/run.py real --host PROGRAM` do this by script on a running emulator with the debug apps installed. They check the results on both sides and save screenshots in `e2e/screens`. They erase the tested app's data on that emulator.

## Before a release

- Choose the final application id, signing key and server address. The id and address are placeholders, and no signing key is set.
- Passkeys work only when the server's domain serves `/.well-known/assetlinks.json` with this app's id and signing certificate.

## Where things are

- `data/HealthRepository.kt`: everything the screens can ask for. `CoreRepository` (real) and `FakeRepository` (demo, tests) implement it.
- `forms/`: one description per record type, used to edit, show and compare records.
- `reminders/`: the saved plan holds times only, never medicine names.
- `security/`: the Keystore-backed store and the app lock.
- `app/src/real/…/OpenSslCpu.kt`: a workaround for an OpenSSL crash on CPUs that have `sve2` without `sve`. Remove it when OpenSSL fixes its check.
