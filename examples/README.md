# Using a health record in your own program

With the SDK (`crates/sdk`), a program can read a part of somebody's health record and add to it, if that person says so.

1. Your program makes its own keys and shows a link or QR code.
2. The person opens it in Anamnesis and chooses: whose record, what you may read, whether you may add entries, and until when.
3. Your program syncs. It gets the entries it may read, decrypted on that device.

Our server cannot read any of this. **Your program can**, so tell people what you do with it. Ask only for the collections you need, and expect to get fewer.

| Example | What it is |
| --- | --- |
| `../crates/sdk/examples/first_entry.rs` | The smallest program, in Rust |
| `swift/main.swift` | The same in Swift |
| `kotlin/src/main/kotlin/Main.kt` | The same in Kotlin, for a computer. On Android, use JNA as `@aar` |
| `pain-diary` | A small but complete app for the command line |

`run.sh rust`, `run.sh swift` and `run.sh kotlin` build an example and try it against a server on your computer with an invented person. They need Rust with `cargo-gc`, and Xcode or Java 21.

## Good to know

- **Keys.** `App.open` takes a `KeyStore` that you write: the Keychain, or the Android Keystore. `open_with_key_file` is for computers without one.
- **Threads.** Calls block, `sync` for as long as the network takes. Call them away from the main thread.
- **Not connected yet** is the failure `NotConnected`. Without a network, `sync` fails with `Offline`; what you added is saved and sent the next time.
- **The end.** When the access is over, the person is gone from `people()`, and `sync` still works. Look before each use. `waiting` counts what could not be sent any more.
- **Data** is JSON. Types and fields are in [`FORMAT.md`](../FORMAT.md). Decimals are text (`"6.5"`), so that no digit is lost.
- **Corrections.** You can correct or take back what your program wrote, and nothing else. An entry that was taken back is gone from `entries()`, so do not keep copies.
- **Not every entry is a fact.** With `set_aside: true` it does not count. With `versions`, people wrote contradicting versions and nobody has decided yet; `data` is only the first of them.
- **Whose record?** Whoever sees your link can connect your program to a record of their own. Show it to your user only, stop if `people()` has more than one entry when you expect one, and remember the ID.
- **Show `problems`** from `sync` to the user: something may be missing.
- Do not give medical advice based on a record that may be incomplete.
