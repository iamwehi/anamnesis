# hl

An end-to-end encrypted health record for one person or a family. `hl` is a placeholder name.

It records and shows what you enter: medicines, doses, symptoms, visits, tests, allergies. **It is a personal log and gives no medical advice.** It never suggests a dose, checks interactions or judges a value.

We cannot read your health records. When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil. When you connect another AI, that AI's provider sees what it reads.

- [ARCHITECTURE.md](ARCHITECTURE.md): the specification
- [DECISIONS.md](DECISIONS.md): choices the specification left open
- [HUMAN.md](HUMAN.md): what only a person can provide
- [FORMAT.md](FORMAT.md): every format, down to the byte
- [examples/](examples/README.md): use a record in your own program
- `legacy/`: the first product in this repository, which the new one does not use

## Install

[Releases](https://github.com/iamwehi/anamnesis/releases) have the desktop app for Linux, macOS and Windows, and the Android app. The server is an image: `ghcr.io/iamwehi/anamnesis-server`.

## Try it

```sh
cargo run -p hl-cli -- init Mum
cargo run -p hl-cli -- med add Losartan
cargo run -p hl-cli -- med start Losartan --dose "50 mg" --daily --at 08:00
cargo run -p hl-cli -- due
```

Building needs a C compiler and Perl. On a computer without a system keyring, add `--key-file PATH` to every command.

## The desktop app and AI programs

```sh
cargo build --release -p hl-cli -p hl-desktop    # keep both programs in the same folder
target/release/hl-desktop
```

Connect it with your phone, or start a new record. It uses the same data as `hl`.

In Settings, AI programs, you can let Claude Desktop, Claude Code or Grok's CLI read one person's record. In a terminal, `hl mcp grant "My program" --person NAME` does the same; the program then has to start `hl --person NAME mcp --ai "My program"`.

- **The company behind the AI sees everything that the program reads.** Private entries stay out.
- Access is for reading at first, and ends after 30 days unless you choose another time.
- An AI can only propose entries. You confirm each one in the desktop app; while it is closed, nothing can be written.
- Each call is noted in the record. `hl mcp list` and `hl mcp revoke NAME` show and end an access.

## Know this before you rely on it

- **Losing every device and the recovery file means the data is gone.** Nobody can recover it. Run `hl recovery export` and `hl backup`, and keep the two files apart: together they open everything.
- **Command arguments can stay in your shell history**, and other programs of the same user can see them while the command runs. To avoid that, pass data on standard input: `hl add TYPE --json -`.
- The `x-wing` crate, used by `hpke`, states that it was never independently audited. An external review is planned before other people use this software.

## Develop

```sh
cargo nextest run --workspace          # or cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo +nightly fuzz run event          # targets are in fuzz/fuzz_targets
```

`tools/gocheck/run.sh` compares the formats with a second implementation in Go, and `examples/run.sh rust` (or `swift`, `kotlin`) tries the SDK against a real server.

`HL_UPDATE=1` rewrites the snapshots of the command line's output and the list of types in `FORMAT.md`. Read the difference before you commit it. The values in `tests-data/vectors.json` are permanent: if one fails, the code is wrong.
