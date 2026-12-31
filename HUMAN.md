# What only a person can provide

Built against a local fake behind the same interface until then.

| Input | Fake until then | Needed for |
| --- | --- | --- |
| `HL_RP_ID`, the domain for passkeys. **It can never change after launch.** The old product used `anamnesis.powehi.dev` | `localhost` | stage 3 |
| Apple and Google developer accounts, push keys. iOS also needs the App Group `group.app.anamnesis`; Android needs a Firebase project and its library in the app | a local push sink, and a receiver for tests in the Android debug app | stage 2, 4 |
| Final names in the shops, app ids, icons. The Android app is released as `app.anamnesis` with keys of its own (`.github/RELEASING.md`): **keep an offline copy of them** | `app.anamnesis` | stage 4 |
| Real phones: system passkeys, Face ID, the camera, pushes to a locked phone, reminders after days without opening the app | simulators and software passkeys | stage 4 |
| Tinfoil API key. Then run `cargo run -p hl-chat --example eval -- https://SERVER`: all prompts must pass, before the launch and before every change of the model or the prompt | a recorded enclave behind the real relay | stage 5 |
| EU hosting, Postgres, S3 bucket. `deploy/` has files for Docker that nobody has run yet | an embedded Postgres and a local directory | stage 2 |
| The address of the server, to build in as the default | `--server` or `HL_SERVER` is required the first time | stage 2, 4 |
| Merchant of record for payments | a fixed "paid" plan in configuration | stage 2 |
| PRF check on real phones: the same value in the app, in a browser and by QR code | a software authenticator | stage 3 |
| Independent review of the cryptography and the sync design. `x-wing` states that it was never audited | none | **before other people's data** |
| Signing keys for the desktop app on macOS and Windows, installers and packages. `hl` has to be installed next to `hl-desktop` | unsigned programs in the GitHub release | stage 6 |
| The SDK as packages (crates.io, Swift Package Manager, Maven). Until then, a program takes it from this repository | `examples/run.sh` | stage 7 |
| A test with the real Claude Desktop, Claude Code and Grok's CLI | a client written in the tests | stage 6 |
| Lawyer: consent, records about other adults, breach notices without email, medical device status | none | **before other people's data** |

## Decisions to confirm

- The first product in this repository has other formats. Its server and apps cannot read the new data, and the new ones cannot read the old. If anyone uses the old one, decide how they move before switching `anamnesis.powehi.dev` over. Its code, documents and deployment files are in `legacy/`, unchanged. Delete that folder once nobody needs it.
- **The desktop app does not work with screen readers.** Section 13.4 asks for it, and section 13.3 asks for iced, but iced 0.14 tells screen readers nothing. The desktop app has full keyboard control and large text. The phone apps and `hl` work with screen readers. Either wait for iced, or choose another toolkit for the desktop.
