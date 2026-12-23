# anamnesis-ai

Scan, ask and visit summary, over Tinfoil through our own server.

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
  - Severity, certainty and "no known allergies" need a word in the document to back them up.
  - Characters that a reader cannot see are removed and reported. Names that mix alphabets are pointed out.
  - Notes are fixed sentences. Words from the page appear in them only between quotation marks, on one line.
- An answer is a list of statements with record ids. A statement goes if it cites an unknown record, holds a number that its records do not hold with the same unit, contains a link, or speaks for the app.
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
