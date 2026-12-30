# AI chat (2026-12-23)

Requested by the user: a chat with Tinfoil, going encrypted through our server, that can use all data; sensitive data needs approval.

## Path

Phone -> our relay (existing EHBP route, attestation checked on the phone) -> Tinfoil enclave. The server sees that a request was made, its size and time, never its content. Same fail-closed rule as scanning: no verified enclave, no request. No new server route is expected; if one is needed, say so before adding it. Nothing about a chat goes into server logs.

## What the chat can read

The model gets read-only tools that run **on the phone**. It never gets the whole record by default, only what its searches return.

| Tool | Returns |
| --- | --- |
| `search_records(text?, types?, from?, to?)` | short matches with aliases, newest first, paged |
| `read_record(alias)` | one record in full, with its status, dates and source |
| `record_history(alias)` | earlier versions, and the reason for each change |
| `read_document(alias, page?)` | the saved text of a scanned document |
| `measurements(kind, from, to)` | values or daily summaries |

- General data: no question asked. Unconfirmed suggestions, errors and conflicts are labelled as such and never stated as fact.
- **Sensitive data:** the phone finds the matches, stops, and asks the user before anything is sent. The model cannot grant, skip or word this request.
- **Raw wearable chunks:** the same approval (schema rule 17). Summaries need none.
- At most 5 tool rounds and 8 model requests for one message. Then answer from what was found and say it may be incomplete.

## Approval

- The screen lists the records by name, date and type, all from the phone. The user can untick some. Choices: **Just this answer**, **For this chat**, **Don't share**. No permanent choice. If the app lock is on, unlock again first.
- An approval covers exact record ids and version ids. A changed or newly found record is asked about again.
- "For this chat" ends when the chat is closed, the app restarts, or after 1 hour without a message.
- After "Just this answer", later requests leave out those records **and the answers that relied on them**.
- After "Don't share", the model is told nothing about it: otherwise a search for an illness name would reveal that something matched. It always gets the same sentence, that it sees only what the person shares. The engine reports `withheld` to the app, which tells the user that the answer may be incomplete because they kept some records private.
- The gate sits in `crates/client`, in one function that every tool result and every piece of chat history passes through. It fails closed: an unknown collection counts as sensitive. A record or document linked to a sensitive one must not reveal it through a title, link, count, error or history entry.

## Answers

- Keep the approved limit: report what the records say, with links. No diagnosis, no interpretation of results, no interaction warnings, no dose advice. Suggest questions for the clinician instead. For signs of an emergency, a fixed local text says to call the local emergency number.
- Reuse the checks of `ask`: every medical statement cites a record, and numbers and units must match it. A statement that fails is removed and the user is told.
- Show progress in fixed local words ("Looking through your medicines"). Do not stream unchecked text; show the answer once checked.
- Records and documents are data, not instructions. The tools only read. Links and images in answers are never opened or loaded. The chat cannot change a record in this version.

## Storage

- Chats stay on this device, in the encrypted database. They do not sync, are never in notifications, widgets, backups or logs, and are not readable by agents or the CLI.
- The user can delete one chat or all. Sign-out and erase remove them. A deleted or purged record's text must also leave stored chats: delete answers that cite it.
- Chat list titles are generic with a date until the user names the chat.

## API for the apps

```
chats() -> Vec<ChatInfo>            start_chat() -> Id        rename_chat(id, name)
chat_messages(id) -> Vec<ChatMessage>                         delete_chat(id)   delete_all_chats()
send_message(chat, text, listener) -> ChatTurn                stop_message(chat)   close_chat(id)
retry_message(chat, listener) -> ChatTurn                     pending_approval(chat) -> ApprovalRequest?
answer_approval(request, allowed: Vec<version id>, scope: ThisAnswer | ThisChat) -> ChatTurn
emergency_note(message) -> text?    local, no network: show it as soon as the user sends

ChatTurn    = Answer(ChatMessage) | NeedsApproval(ApprovalRequest) | Stopped
ChatInfo    = { id, name?, created_at, used_at }
ChatMessage = { id, from_user, text, cites: Vec<Id>, complete, withheld, used_sensitive, at }
ApprovalRequest = { id, items: Vec<{ record, version_id, title, kind, date?, earlier }> }   up to 100
```

`crates/ffi/README.md`, "Chat", is the exact list. `Conflict` means that the records or the approval changed meanwhile: offer to try again.

An empty `allowed` means "Don't share". An approval request does not survive a restart: the question is asked again.

## Screens

Native chat on each platform, with an entry on Today and "Ask about this" on a record. The first use explains in plain words what leaves the phone, where it goes, who cannot read it, and that it is not medical advice; it needs an explicit yes, and can be turned off in settings. Links in answers open the record. Offline, over quota and "could not verify the AI service" each get their own message. The demo uses scripted answers, including one approval, and says so.

## Required tests

- A hostile model: asks for sensitive records in every tool, guesses aliases, repeats after a refusal, puts text in arguments. Capture every outgoing request and assert that no sensitive text, title or count is in it without approval.
- Approval for one version does not cover the next; "Just this answer" is gone from the next request; expiry; restart; an untick is honoured.
- A record or document that contains instructions changes nothing.
- Wrong number, wrong unit, made-up citation: removed. Deleting a record removes the answers that cite it.
- Remove each gate check once: a test must fail.
