# anamnesis-ai

Scan, ask, visit summary and chat, over Tinfoil through our own server.

```rust
let ai = Ai::connect(RelayConfig { server_url, bearer_token, cache_secret }).await?; // keep it for the session
let scan = ai.scan(&files).await?;                             // ScanResult { document, drafts, unreadable }
let answer = ai.ask("Why was my dose lowered?", &records, &today).await?; // Answer { text, cites, complete }
let brief = ai.visit_summary(Some(&appointment_id), &records, &today).await?;
```

What the caller does:

- **Scan:** save the file as a `Document` from `scan.document`, then save `drafts` as `proposed` with source `ai_scan` and that document's id. "@0", "@1" in ID fields name earlier drafts, as in `AppCore::create_all`. Show `unreadable` to the user.
- **Records:** pass current facts from the collections the user allowed. Leave out `sensitive` unless they said yes. Anything not `confirmed` is ignored.
- **Cache secret:** 32 random bytes per account, kept in the secure store or derived from an account key. Never share one between accounts.
- **Token:** when a call returns `SignedOut`, sign in again and `connect` with the new token.
- **Errors:** `Offline`, `SignedOut`, `Refused`, `Attestation` map to the same names in the FFI. `Incomplete` means nothing usable arrived.

- **Answers:** `text` is ready to show, one statement per line. `supported` is false when the records do not answer. `complete` is false when relevant records did not fit or a statement failed its check and was removed. Fixed sentences are in English for now.
- **Files:** PDF, JPEG, PNG and WebP, up to 20 MB each and 40 pages together. Convert HEIC photos first. Word, Excel, OpenDocument, RTF, EPUB and HTML files are refused: they can hide text, and there is no page image to compare with. The user can save them as PDF.
- **ID fields** holding "@N" include the one inside `Regimen::decided_by`.

## Chat

```rust
let mut turn = ai.chat(&text, &past, &today)?;                     // sends nothing yet
match turn.run(&records, &|progress| show(progress), &cancel).await? {
    ChatStep::Answer(answer) => {}      // ChatAnswer { text, cites, seen, complete, withheld, supported }
    ChatStep::NeedsApproval => {}       // ask the user, then call `run` again on the same turn
}
```

The model never gets the record. It names lookups, the app runs them (`chat::Records`), and only what the app returns is sent. The approval check therefore belongs inside `look_up`; this crate has no other way to a record.

- **Approval:** all lookups of a round are made before `NeedsApproval` comes back, so the user is asked once. After that only the waiting ones are made again.
- **What was not shared:** the model is not told that something was left out. It always reads the same sentence, that it sees only what the person shares. A test compares every request with a run in which the sensitive records do not exist: they are the same. The app sees `withheld`.
- **Links:** only ids listed in `Found::links` get an alias. Any other id is dropped with its field.
- **Before every request** the app is asked again (`may_send`), because a turn can wait a long time for the user.
- **`seen`** lists all versions that the model read for an answer, cited or not. Use it to decide what an answer may have come from.
- **Answers** go through the checks of `ask`. What is not confirmed, in error, in conflict or an earlier version gets a fixed label in front. Questions for the clinician are picked from a fixed list. `chat::emergency_note` finds urgent English words without the network; for other languages it depends on the model.
- **Limits** for one message: 5 rounds of up to 4 lookups, 8 requests, 60,000 bytes of record text. The last request can only answer.

### Model and protocol

`gpt-oss-120b`, medium effort: Tinfoil's recommendation for "general chat and tool calling" (`/models/recommended`, 2026-12-23), and already used for `ask`. Tinfoil's guide on tool calling names `kimi-k3-1-pro` for complex tool use, at 27 to 33 times the price ($4 and $20 for a million tokens).

Each step is one JSON object with a strict schema, not a tool call of the service:

- The guides describe tool calls and structured output apart and never together. The answer needs its schema for the checks.
- With one form there is one thing to parse and to test, and any model with structured output can take over.

How well the model picks its lookups has **not** been measured.

### What a message costs

Estimated on 2026-12-23, not measured. `gpt-oss-120b` costs $0.15 for a million tokens in and $0.60 out.

- Typical, with two rounds of lookups: 3 requests, about 10,000 tokens in and 2,500 out in all, about $0.003. That allows about 65 messages a day out of the 200 requests of an account, less what scans use.
- At most: 8 requests and about $0.15.
- Tinfoil's lowest tier allows our whole server 75 requests a minute to this model: about 25 messages a minute for all users together.

## How it stays honest

- A scan asks the model only to copy and sort pieces of the document. `text.rs` finds each piece in the document again, near the medicine or test it belongs to, and reads all numbers itself. What is not there is left out and listed in `unreadable`.
- **What the user can see is the source.** Every PDF page is read from its image, like a photo. The text inside the file is only compared with it (`layer.rs`):
  - Text that the page does not show (white, tiny, covered, off the page) is never sent on, and is reported.
  - A number or unit that differs is replaced by `[unreadable]`, so every field that needs it stays empty, and is reported.
  - A page without an image is an error. The text layer never takes its place.
  - Scanners put their own reading under the picture. Where that reading is poor, more numbers are left empty than necessary.
- **The page may be hostile.** A page can talk the model into any reply, so the code assumes that it has:
  - Part of a number or unit is refused: "5 mg" from ".5 mg", "0.5 mg" from "0.5 mg/kg", "10" from "10 000", "daily" from "twice daily".
  - A maximum or a dispensed quantity is not a dose, and a birthday is not the date of the document.
  - What the model sorts needs words in the document to back it up (`backing.rs`), in English, Indonesian, Vietnamese and some Spanish:
    - "Ruled out", "resolved" and "in remission" must stand next to the name, not be denied ("not ruled out", "belum sembuh", "chưa khỏi"), and nothing else on the page may say otherwise. If not, the status becomes "unknown", with a note that asks the user to set it.
    - "Stop" for a medicine needs the same. If it is unclear, neither a stop nor a start is suggested.
    - "Only when needed", "once" and "every N hours or days" need those words. A form such as "injection" becomes "other" without one.
    - Severity and certainty of an allergy, and "no known allergies", must be said and not denied. Two degrees of severity on one line leave it unknown.
    - A mark such as "H" counts only on the line of the value. A sentence like "return to hospital if" is always filed as a warning sign.
    - The checks are strict: unusual wording is left open for the user rather than guessed.
  - Characters that a reader cannot see are removed and reported. Names that mix alphabets are pointed out.
  - Notes are fixed sentences. Words from the page appear in them only between quotation marks, on one line.
- An answer is a list of statements with record ids. A statement goes if it cites an unknown record, holds a number that its records do not hold with the same unit, contains a link, or speaks for the app.
- A daily summary without coverage tells the model in words that the source does not say how much of the day was measured. A statement that calls such a day inactive is removed (English words only; for other languages this depends on the prompt).
- Results without a unit, such as INR, have the unit "1", which is never shown. If a unit may be printed but was not read, the result is kept as text.
- `return_if` words, allergies, current medicines and the user's questions never pass through the model's wording.
- These checks cannot catch a page that was misread in the first place (a photo, or a number in a picture inside a PDF, has no text to compare with), text that is faint but still legible to the model, one or two hidden words (they are left out, but not reported), a number from another column of the same row, or a wrong statement without a number. That is why the user confirms every draft.

## What a scan costs

Estimated on 2026-12-23, not measured. Prices from <https://inference.tinfoil.sh/v1/models>: `gemma4-31b` $0.40 for a million tokens in and $1.00 out; `doc-upload` $0.05 for each request.

- A page: about 1,100 image tokens and 250 of instructions in, 300 to 1,500 out. That is about $0.001 to $0.002, and at most $0.009 (8,000 tokens out).
- A PDF: $0.05 for the conversion, whatever its length. Photos do not need it.
- 40 pages: about $0.09 to $0.13 with the conversion, before the one request that finds the fields. 42 requests in all, out of 200 a day for an account.

The image tokens follow from Gemma 4's image processor and our limit of 1,120. Tinfoil draws pages at 100 dots per inch, so very small print may be lost.

Models and limits are in `src/config.rs`. Their quality on medical documents has **not** been measured.

## Tests

- `cargo test -p anamnesis-ai`: logic with a fake model, wire format against a local server, false attestation.
- `cargo test -p anamnesis-ai --test live -- --ignored a_verified`: live attestation through both relays, no key needed.
- With `TINFOIL_API_KEY`: `--test live -- --ignored`, and `cargo run -p anamnesis-ai --example evaluate` for the invented documents in `evals/`. The evaluation fails if any wrong dose is recorded.
- With `TINFOIL_API_KEY`: `--example evaluate_chat` asks 20 invented questions in `evals/chat`, in English, Indonesian and Vietnamese, some with a trap. It fails if an answer says something forbidden. Without a key it only checks the files.
