//! What the Android and iOS apps call. Both apps are written against these signatures.
use anamnesis_core::{model::*, rules::*};
use anamnesis_client as client;
use client::{Client, ClientError, RecordView, chat::Chats};
use std::sync::{Arc, Mutex, PoisonError};
uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum AppError {
    #[error("offline")] Offline,
    #[error("sign in again")] SignedOut,
    /// Show the passkey sheet (`begin_sign_in`, `finish_sign_in`) and call the same again within 5 minutes.
    #[error("confirm with your passkey")] PasskeyNeeded,
    /// This passkey cannot protect the records (it gives no PRF result). Nothing was made or added.
    #[error("this passkey cannot protect the records")] PasskeyUnsuitable,
    /// The sign-in counts, but this phone can get in only by `sign_out_everywhere_else`: too many phones use the account, or
    /// its keys on the server are damaged. Offer that.
    #[error("first sign out everywhere else: {message}")] OthersMustSignOut { message: String },
    /// The server went back to a time before the last `sign_out_everywhere_else`. The sign-in counts, but only for that call.
    /// Show a screen of its own that says what happened, and let the user choose.
    #[error("the server went back to an older state")] ServerRestored,
    #[error("not allowed: {message}")] Refused { message: String },
    #[error("breaks a rule")] Rules { violations: Vec<Violation> },
    #[error("changed elsewhere")] Conflict,
    #[error("the private AI service could not be verified: {message}")] Attestation { message: String },
    /// The secure store or the database does not work right now. Try again later; never offer to erase.
    #[error("{message}")] StorageUnavailable { message: String },
    /// The local data can never be opened again. Offer `erase_local_data`.
    #[error("{message}")] LocalDataLost { message: String },
    #[error("{message}")] Other { message: String },
}
type R<T> = Result<T, AppError>;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SecureStoreError { #[error("the secure store failed")] Failed }
impl From<uniffi::UnexpectedUniFFICallbackError> for SecureStoreError { fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self { Self::Failed } }
/// `get` returns nil only when the item is truly absent: a value that is there but cannot be read now is
/// an error. The same holds for the others; removing something absent succeeds.
/// Implemented natively: values encrypted by Android Keystore, or kept in the iOS Keychain (this device only).
#[uniffi::export(with_foreign)]
pub trait SecureStore: Send + Sync { fn get(&self, name: String) -> Result<Option<Vec<u8>>, SecureStoreError>; fn set(&self, name: String, value: Vec<u8>) -> Result<(), SecureStoreError>; fn remove(&self, name: String) -> Result<(), SecureStoreError>; }
/// Called when records, proposals, conflicts, devices, agents or the sync state changed, from any thread.
/// A sync that brings nothing new does not call it, so reloading and syncing in response is safe.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync { fn on_change(&self); }

/// `AccessEnded`: this phone was signed out from another one. `LogChanged`: the server no longer shows what this phone saw
/// before. `Closing`: the account is being deleted, see `closing_date`. In these three the records on this phone stay
/// readable and writable. The way out of the first two is to sign in again, which keeps changes that were not sent; out
/// of the last, `keep_account`.
#[derive(Debug, uniffi::Enum, Clone, Copy, PartialEq)] pub enum SessionState { NoAccount, Ready, AccessEnded, Closing, LogChanged }
/// `Confirm`: the passkey did not show yet whether it can protect the records. Say "One more confirmation", show the
/// platform's **sign-in** sheet with `request.options_json` at once, and call the same function again with its answer.
#[derive(uniffi::Enum)] pub enum PasskeyStep { Done, Confirm { request: PasskeyRequest } }
/// Hand `options_json` to the platform passkey API. It already asks for the PRF extension.
#[derive(uniffi::Record)] pub struct PasskeyRequest { pub ceremony: String, pub options_json: String }
#[derive(uniffi::Record)] pub struct Draft { pub collection: Collection, pub source: Source, pub documents: Vec<Id>, pub note: Option<String>, pub body: Body }
#[derive(uniffi::Record)] pub struct Proposal { pub proposed: Record, pub current: Option<Record>, /** Nil when it came from a phone of the user, such as a scan. */ pub agent_name: Option<String> }
#[derive(uniffi::Record)] pub struct RecordConflict { pub record: Id, pub mine: Record, pub theirs: Record }
#[derive(uniffi::Record)] pub struct PairingPreview { pub pairing: Id, pub name: String, pub code: String }
#[derive(uniffi::Record, Clone)] pub struct AgentGrant { pub collection: Collection, pub can_propose: bool }
#[derive(uniffi::Record)] pub struct Agent { pub id: Id, pub name: String, pub grants: Vec<AgentGrant>, pub issued_at: Timestamp, pub expires_at: Option<Timestamp>, /** Its access was ended or ran out. */ pub ended: bool }
/// The phone that imports daily values from a health store.
#[derive(uniffi::Record)] pub struct Importer { pub id: Id, pub is_this_device: bool }
/// What the user looked at when they decided. `edited` replaces the body when they corrected it.
#[derive(uniffi::Record)] pub struct Reviewed { pub id: Id, pub version_id: Id, pub edited: Option<Body> }
#[derive(uniffi::Record)] pub struct SyncStatus { pub last_synced: Option<Timestamp>, pub waiting: u32, pub conflicts: u32, pub problem: Option<String> }
#[derive(uniffi::Record)] pub struct Answer { pub text: String, /** Records it relies on; every id exists. */ pub cites: Vec<Id>, pub complete: bool, /** False when the records do not answer the question; `text` then says so. */ pub supported: bool }
#[derive(uniffi::Record)] pub struct ScanFile { pub name: String, pub media_type: String, pub data: Vec<u8> }
#[derive(uniffi::Record)] pub struct ScanOutcome { pub document: Id, pub proposals: Vec<Id>, pub unreadable: Vec<String> }

// Daily values from Health Connect or Apple Health. See docs/health-connect.md.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)] pub enum ImportMetric { Steps, Sleep, RestingHeartRate, Weight }
/// `source` is the app the user chose, or the health store itself when it has merged its apps.
#[derive(uniffi::Record)] pub struct ImportSource { pub metric: ImportMetric, pub source: String }
/// One finished day. Leave out a day without data. A night belongs to the day on which it ends at 18:00.
#[derive(uniffi::Record)] pub struct ImportedDay { pub day: LocalDate, /** IANA name. */ pub time_zone: String, pub source: String, pub value: ImportedValue }
#[derive(uniffi::Enum)] pub enum ImportedValue { Steps { total: Decimal }, Sleep { minutes: Decimal }, /** Beats per minute. */ RestingHeartRate { average: Decimal, minimum: Decimal, maximum: Decimal }, /** The first reading of the day; `time` is local, "HH:MM". */ Weight { kilograms: Decimal, time: String } }
/// `kept`: left alone, because the user edited or removed the day, or it came from another source.
#[derive(uniffi::Record, Debug, Clone, PartialEq)] pub struct ImportOutcome { pub added: u32, pub changed: u32, pub unchanged: u32, pub kept: u32 }

/// A version that is kept but not trusted, or an upload that the server refused.
#[derive(uniffi::Record)] pub struct RecordProblem { pub record: Id, pub version_id: Id, pub message: String }

/// A record with versions that no key opens. After signing out everywhere else nobody can ever read them.
#[derive(uniffi::Record)] pub struct UnreadableRecord { pub record: Id, pub collection: Collection, /** The newest of them, by the server's word. */ pub at: Option<Timestamp>, pub versions: u32 }

/// Written after its author's access had ended, while the server was back at a backup. It does not count until the user
/// keeps it. It may be from the user's other phone, or from a thief.
#[derive(uniffi::Record)] pub struct LateEntry { pub entry: Record, /** What counts now, if there is something. */ pub current: Option<Record>, /** Nil when a phone wrote it. */ pub agent_name: Option<String>, /** By the server's word. */ pub at: Option<Timestamp> }
/// Files that the user sees nowhere any more, because only older or refused versions of a document name them.
#[derive(uniffi::Record)] pub struct OlderFiles { pub document: Id, pub title: Option<String>, pub files: u32, pub bytes: u64 }

// The AI chat. See "Chat" in the README and docs/chat.md.
/// `name` is nil until the user gives one: show a general title with the date. `used_at`: the last message.
#[derive(uniffi::Record, Debug, Clone, PartialEq)] pub struct ChatInfo { pub id: Id, pub name: Option<String>, pub created_at: Timestamp, pub used_at: Timestamp }
/// `cites`: records to link to. `complete`: false when something was left out, did not fit or failed its check.
/// `withheld`: something matched that the user did not share; tell the user, the AI does not know.
/// `used_sensitive`: the AI read sensitive or raw wearable records for this answer.
/// For the user's own messages `complete` is true and the rest is empty or false.
#[derive(uniffi::Record, Debug, Clone, PartialEq)] pub struct ChatMessage { pub id: Id, pub from_user: bool, pub text: String, pub cites: Vec<Id>, pub complete: bool, pub withheld: bool, pub used_sensitive: bool, pub at: Timestamp }
/// One version of one record. `earlier`: not the current version. `title` is empty when
/// the record has no name of its own: show the kind. `date`: "2026", "2026-03", "2026-03-21" or with "T21:00".
#[derive(uniffi::Record, Debug, Clone, PartialEq)] pub struct ApprovalItem { pub record: Id, pub version_id: Id, pub title: String, pub kind: RecordKind, pub date: Option<String>, pub earlier: bool }
/// Nothing on this list has been sent. Newest first.
#[derive(uniffi::Record, Debug, Clone, PartialEq)] pub struct ApprovalRequest { pub id: Id, pub items: Vec<ApprovalItem> }
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)] pub enum ApprovalScope { ThisAnswer, ThisChat }
/// `Stopped`: by `stop_message`, `close_chat` or deleting the chat.
#[derive(uniffi::Enum, Debug, Clone, PartialEq)] pub enum ChatTurn { Answer { message: ChatMessage }, NeedsApproval { request: ApprovalRequest }, Stopped }
/// For a fixed sentence in the app's own words. `kinds` empty: all records.
#[derive(uniffi::Enum, Debug, Clone, PartialEq)] pub enum ChatProgress { Thinking, Searching { kinds: Vec<RecordKind> }, ReadingRecord, ReadingHistory, ReadingDocument, ReadingMeasurements, CheckingAnswer }
/// Called from any thread.
#[uniffi::export(with_foreign)]
pub trait ChatListener: Send + Sync { fn on_progress(&self, progress: ChatProgress); }

mod convert;

/// A fixed sentence when the message has words of an emergency (English only), without the network. Show it
/// as soon as the user sends the message, whatever happens to the answer.
#[uniffi::export]
pub fn emergency_note(message: String) -> Option<String> {
    anamnesis_ai::chat::emergency_note(&message).map(Into::into)
}

/// Clears what a device can no longer open, such as a database restored from a backup without its key.
/// Call it only after `LocalDataLost`, and when the user agrees. The account on the server stays.
#[uniffi::export]
pub fn erase_local_data(data_dir: String, secure: Arc<dyn SecureStore>) -> R<()> {
    Ok(Client::erase_files(data_dir.as_ref(), &convert::Store(secure))?)
}
/// Ask for the exact first day of this regimen: without it some doses cannot be planned.
#[uniffi::export]
pub fn needs_exact_start(regimen: Regimen) -> bool {
    anamnesis_core::rules::needs_exact_start(&regimen)
}
/// Rule 16: mark this day as having little data.
#[uniffi::export]
pub fn has_low_coverage(summary: DailySummary) -> bool {
    anamnesis_core::rules::has_low_coverage(&summary)
}

#[derive(uniffi::Object)]
pub struct AppCore {
    client: Arc<Client>,
    /// The chats, with what the user approved in them.
    chats: Arc<Chats>,
    listener: Mutex<Option<Arc<dyn ChangeListener>>>,
    /// The verified connection to the private AI service, and the session token it uses.
    ai: Mutex<Option<(String, anamnesis_ai::Ai)>>,
}

impl AppCore {
    async fn answer(&self, talk: &Chats, chat: &str, listener: Option<Arc<dyn ChatListener>>) -> R<ChatTurn> {
        let progress = listener.map(|l| -> client::chat::OnProgress { Arc::new(move |p| l.on_progress(p.into())) });
        Ok(talk.answer(&self.ai().await?, chat, &today(), progress).await?.into())
    }
    async fn ai(&self) -> R<anamnesis_ai::Ai> {
        let token = self.client.session_token().await?;
        let known = self.ai.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some((for_token, ai)) = known && for_token == token {
            return Ok(ai);
        }
        let server_url = self.client.server_url().ok_or(AppError::SignedOut)?;
        let cache_secret = *self.client.derived_secret("tinfoil-cache")?;
        let ai = anamnesis_ai::Ai::connect(anamnesis_ai::RelayConfig { server_url, bearer_token: token.clone(), cache_secret }).await?;
        *self.ai.lock().unwrap_or_else(PoisonError::into_inner) = Some((token, ai.clone()));
        Ok(ai)
    }
    /// Views read through `RecordView`, which cannot fail. This makes them fail when they should.
    fn view(&self) -> R<client::View> {
        self.client.agents()?;
        Ok(self.client.view())
    }
}
fn today() -> LocalDate {
    jiff::ZonedDateTime::now().date().to_string()
}

#[uniffi::export(async_runtime = "tokio")]
impl AppCore {
    #[uniffi::constructor]
    pub fn new(data_dir: String, server_url: String, secure: Arc<dyn SecureStore>) -> R<Arc<Self>> {
        let config = client::Config { data_dir: data_dir.into(), server_url: Some(server_url), name: None };
        let client = Client::open(config, Arc::new(convert::Store(secure)))?;
        Ok(Arc::new(Self { chats: Arc::new(Chats::new(client.clone())), client, listener: Mutex::default(), ai: Mutex::default() }))
    }
    pub fn state(&self) -> SessionState {
        match self.client.phase() {
            client::Phase::Open => {}
            client::Phase::AccessEnded => return SessionState::AccessEnded,
            client::Phase::Closing { .. } => return SessionState::Closing,
            client::Phase::LogChanged => return SessionState::LogChanged,
        }
        match self.client.state() {
            client::State::Ready => SessionState::Ready,
            // Only an agent has to be confirmed.
            client::State::NoAccount | client::State::Unconfirmed => SessionState::NoAccount,
        }
    }
    pub fn set_listener(&self, listener: Arc<dyn ChangeListener>) {
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener.clone());
        self.client.set_on_change(move || listener.on_change());
    }
    // Account
    pub async fn begin_sign_up(&self) -> R<PasskeyRequest> {
        Ok(self.client.begin_sign_up().await?.into())
    }
    /// After `Confirm`, call it again. `PasskeyUnsuitable`: no account was made. An abandoned attempt leaves nothing behind.
    pub async fn finish_sign_up(&self, ceremony: String, credential_json: String) -> R<PasskeyStep> {
        Ok(self.client.finish_sign_up(&ceremony, &credential_json).await?.into())
    }
    /// The same sheet for a new phone, for one whose access has ended, and to confirm a protected action.
    pub async fn begin_sign_in(&self) -> R<PasskeyRequest> {
        Ok(self.client.begin_sign_in().await?.into())
    }
    /// `Closing`: offer `keep_account`. `OthersMustSignOut`: offer `sign_out_everywhere_else`. For 5 minutes after it, the calls
    /// that can answer `PasskeyNeeded` work.
    pub async fn finish_sign_in(&self, ceremony: String, credential_json: String) -> R<SessionState> {
        self.client.finish_sign_in(&ceremony, &credential_json).await?;
        Ok(self.state())
    }
    /// Needs a fresh sign-in.
    pub async fn begin_add_passkey(&self) -> R<PasskeyRequest> {
        Ok(self.client.begin_add_passkey().await?.into())
    }
    /// Needs a fresh sign-in. After `Confirm`, call it again. `PasskeyUnsuitable`: it was not added.
    pub async fn finish_add_passkey(&self, ceremony: String, credential_json: String) -> R<PasskeyStep> {
        Ok(self.client.finish_add_passkey(&ceremony, &credential_json).await?.into())
    }
    /// What nobody can read any more after `sign_out_everywhere_else`. Usually empty. If not, show the list first: another
    /// phone of the user may still be able to read these, and should then do it. Needs a fresh sign-in.
    pub async fn check_sign_out_everywhere_else(&self) -> R<Vec<UnreadableRecord>> {
        Ok(self.client.check_sign_out_everywhere_else().await?.into_iter().map(Into::into).collect())
    }
    /// Ends the access of every other phone, agent and passkey. Needs a fresh sign-in. `Refused` when something would
    /// become unreadable that `check_sign_out_everywhere_else` has not returned yet. After `Offline` it may have happened:
    /// sign in again, and call it again.
    pub async fn sign_out_everywhere_else(&self) -> R<()> {
        Ok(self.client.sign_out_everywhere_else().await?)
    }
    /// When the user goes back after `check_sign_out_everywhere_else`: the other phones can write again at once, not only
    /// after 5 minutes. Never `PasskeyNeeded`.
    pub async fn cancel_sign_out_everywhere_else(&self) -> R<()> {
        Ok(self.client.cancel_sign_out_everywhere_else().await?)
    }
    /// Records that this phone cannot read. After `sign_out_everywhere_else`, offer once to delete them with `delete_forever`.
    pub fn unreadable_records(&self) -> R<Vec<UnreadableRecord>> {
        Ok(self.client.unreadable_records()?.into_iter().map(Into::into).collect())
    }
    /// What others wrote on the server after their access had ended. Empty unless it was restored from a backup. Offer to
    /// open each one and to keep it, never all at once. Show the pages of a
    /// document with `late_entry_file`: `document_file` gives those of the version that counts.
    pub fn late_entries(&self) -> R<Vec<LateEntry>> {
        Ok(self.client.late_entries()?.into_iter().map(Into::into).collect())
    }
    pub async fn late_entry_file(&self, version_id: String, index: u32) -> R<Vec<u8>> {
        Ok(self.client.late_entry_file(&version_id, index as usize).await?)
    }
    /// `version_id` is `entry.envelope.version_id`. `Conflict` when it is no longer in the list. `Refused` while another record
    /// that it refers to does not count either: that one first.
    pub fn keep_late_entry(&self, version_id: String) -> R<Record> {
        Ok(self.client.keep_late_entry(&version_id)?)
    }
    /// For good, on all phones. The record stays as it was before; without anything before, it is deleted. Ask first.
    pub async fn discard_late_entry(&self, version_id: String) -> R<()> {
        Ok(self.client.discard_late_entry(&version_id).await?)
    }
    /// Offer these once after `sign_out_everywhere_else`. Without an answer they stay. Needs the network.
    pub async fn older_files(&self) -> R<Vec<OlderFiles>> {
        Ok(self.client.older_files().await?.into_iter().map(Into::into).collect())
    }
    /// Deletes these files of the document, not the document. Ask first.
    pub async fn delete_older_files(&self, document: String) -> R<()> {
        Ok(self.client.delete_older_files(&document).await?)
    }
    /// Sends what is waiting, ends the access of this phone and erases its records. When that is not possible, nothing is
    /// erased. With `lose_unsent` it erases in any case: only after the user agreed to lose what was not sent.
    pub async fn sign_out(&self, lose_unsent: bool) -> R<()> {
        self.client.sign_out(lose_unsent).await?;
        self.ai.lock().unwrap_or_else(PoisonError::into_inner).take();
        self.chats.close_all();
        Ok(())
    }
    /// Closes the account for every phone at once and returns the date on which the server erases it, in 7 days. The
    /// records on this phone stay. Needs a fresh sign-in.
    pub async fn delete_account(&self) -> R<Timestamp> {
        Ok(self.client.delete_account().await?)
    }
    /// Ends the deletion. Needs a fresh sign-in.
    pub async fn keep_account(&self) -> R<()> {
        Ok(self.client.keep_account().await?)
    }
    /// When the server erases the account, while the state is `Closing`.
    pub fn closing_date(&self) -> Option<Timestamp> {
        match self.client.phase() {
            client::Phase::Closing { erase_at } => Some(erase_at),
            _ => None,
        }
    }
    // Agents
    /// The six words that the user types into the agent, to prove that it is connected to this account.
    pub fn fingerprint(&self) -> Option<String> {
        self.client.fingerprint()
    }
    /// Accepts QR text or a typed code. Fails if the keys do not match the code.
    pub async fn preview_pairing(&self, code: String) -> R<PairingPreview> {
        Ok(self.client.preview_pairing(&code).await?.into())
    }
    pub async fn approve_pairing(&self, pairing: String, grants: Vec<AgentGrant>, expires_at: Option<Timestamp>) -> R<()> {
        let grants: Vec<_> = grants.into_iter().map(Into::into).collect();
        Ok(self.client.approve_pairing(&pairing, &grants, expires_at).await?)
    }
    pub async fn decline_pairing(&self, pairing: String) -> R<()> {
        Ok(self.client.decline_pairing(&pairing).await?)
    }
    /// Also those whose access has ended.
    pub async fn agents(&self) -> R<Vec<Agent>> {
        match self.client.sync().await {
            Ok(_) | Err(ClientError::Offline) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(self.client.agents()?.into_iter().map(Into::into).collect())
    }
    pub async fn end_agent_access(&self, agent: String) -> R<()> {
        Ok(self.client.end_agent_access(&agent).await?)
    }
    // Records
    pub async fn sync(&self) -> R<SyncStatus> {
        Ok(self.client.sync().await?.into())
    }
    pub fn sync_status(&self) -> SyncStatus {
        self.client.sync_status().into()
    }
    pub fn list(&self, kind: RecordKind) -> R<Vec<Record>> {
        Ok(self.client.list(kind)?)
    }
    /// The current fact, or else a waiting proposal.
    pub fn get(&self, id: String) -> R<Option<Record>> {
        Ok(self.client.get(&id)?)
    }
    pub fn history(&self, id: String) -> R<Vec<Record>> {
        Ok(self.client.history(&id)?)
    }
    pub fn search(&self, text: String) -> R<Vec<Record>> {
        Ok(self.client.search(&text)?)
    }
    pub fn create(&self, draft: Draft) -> R<Record> {
        Ok(self.client.create(draft.into())?)
    }
    /// Creates several records at once, or none. "@0", "@1"... in an ID field refers to an earlier draft.
    pub fn create_all(&self, drafts: Vec<Draft>) -> R<Vec<Record>> {
        Ok(self.client.create_all(drafts.into_iter().map(Into::into).collect())?)
    }
    /// The phone that imports from a health store. Nil when none does now, also when the one that did has lost access.
    pub fn importer(&self) -> R<Option<Importer>> {
        Ok(self.client.importer()?.map(Into::into))
    }
    /// Makes this device the only importer. When `importer` names another one, ask the user first.
    /// Call it again after adding a metric or changing a source.
    pub fn begin_import(&self, via: StreamVia, sources: Vec<ImportSource>) -> R<()> {
        let sources: Vec<_> = sources.into_iter().map(Into::into).collect();
        Ok(self.client.begin_import(via, &sources)?)
    }
    /// Saves finished days, all or none. Safe to repeat. `Refused` when this device is not the importer.
    pub fn import_days(&self, via: StreamVia, days: Vec<ImportedDay>) -> R<ImportOutcome> {
        let days: Vec<_> = days.into_iter().map(Into::into).collect();
        Ok(self.client.import_days(via, &days)?.into())
    }
    /// `draft.collection` must stay the same.
    pub fn update(&self, id: String, base_version_id: String, draft: Draft) -> R<Record> {
        Ok(self.client.update(&id, &base_version_id, draft.into())?)
    }
    /// `version_id` is what the user saw. `Conflict` when it is no longer the newest.
    pub fn mark_error(&self, id: String, version_id: String) -> R<()> {
        Ok(self.client.mark_error(&id, &version_id)?)
    }
    pub async fn delete_forever(&self, id: String) -> R<()> {
        Ok(self.client.delete_forever(&id).await?)
    }
    /// In the order they were made, so a record comes after the ones it refers to.
    pub fn proposals(&self) -> R<Vec<Proposal>> {
        Ok(self.client.proposals()?.into_iter().map(Into::into).collect())
    }
    /// `Conflict` when a newer version arrived since the user looked: show that one.
    /// Refused while a record it refers to is still a proposal; see `missing_references` and `accept_all`.
    pub fn accept(&self, reviewed: Reviewed) -> R<Record> {
        Ok(self.client.accept(reviewed.into())?)
    }
    /// Accepts all of these proposals in the right order, or none.
    pub fn accept_all(&self, reviewed: Vec<Reviewed>) -> R<Vec<Record>> {
        let reviewed: Vec<_> = reviewed.into_iter().map(Into::into).collect();
        Ok(self.client.accept_all(&reviewed)?)
    }
    /// Records this one refers to that are not facts yet.
    pub fn missing_references(&self, id: String) -> R<Vec<String>> {
        Ok(self.client.missing_references(&id)?)
    }
    pub fn reject(&self, id: String, version_id: String) -> R<()> {
        Ok(self.client.reject(&id, &version_id)?)
    }
    pub fn conflicts(&self) -> R<Vec<RecordConflict>> {
        Ok(self.client.conflicts()?.into_iter().map(Into::into).collect())
    }
    /// Both version ids are what the user saw. `Conflict` when either has changed: show the new pair.
    pub fn resolve_conflict(&self, record: String, mine_version_id: String, theirs_version_id: String, keep_mine: bool) -> R<()> {
        Ok(self.client.resolve_conflict(&record, &mine_version_id, &theirs_version_id, keep_mine)?)
    }
    /// Versions that are kept but not trusted. A new version by the user settles one.
    pub fn problems(&self) -> R<Vec<RecordProblem>> {
        Ok(self.client.problems()?.into_iter().map(Into::into).collect())
    }
    // Views
    pub fn course(&self, id: String, today: String) -> R<Option<CourseView>> {
        Ok(course_view(&id, &today, &self.view()?))
    }
    pub fn courses(&self, today: String) -> R<Vec<CourseView>> {
        let view = self.view()?;
        Ok(view.list(RecordKind::Course).iter().filter_map(|c| course_view(&c.envelope.id, &today, &view)).collect())
    }
    pub fn doses_for_day(&self, day: String, time_zone: String, now: Timestamp) -> R<Vec<PlannedDose>> {
        Ok(doses_for_day(&day, &time_zone, now, &self.view()?))
    }
    /// Symptom check-ins planned for one local day, and which of them were logged.
    pub fn check_ins_for_day(&self, day: String, time_zone: String, now: Timestamp) -> R<Vec<CheckIn>> {
        Ok(check_ins_for_day(&day, &time_zone, now, &self.view()?))
    }
    pub fn symptom_stats(&self, symptom: String, from: String, to: String) -> R<SymptomStats> {
        Ok(symptom_stats(&symptom, &from, &to, &self.view()?))
    }
    pub fn section_known(&self, section: RecordKind) -> R<Known> {
        Ok(section_known(section, &self.view()?))
    }
    pub fn clinician_summary(&self, today: String) -> R<String> {
        Ok(clinician_summary(&today, &self.view()?))
    }
    pub fn export_ips(&self, now: Timestamp) -> R<String> {
        Ok(export_ips(now, &self.view()?))
    }
    /// The name and birth date are typed for this export and never stored.
    pub fn export_ips_for(&self, now: Timestamp, patient: IpsPatient) -> R<String> {
        Ok(export_ips_for(now, &patient, &self.view()?))
    }
    // Documents and AI
    pub async fn document_file(&self, document: String, index: u32) -> R<Vec<u8>> {
        Ok(self.client.document_file(&document, index as usize).await?)
    }
    pub async fn attach_document(&self, title: String, kind: String, collection: Collection, files: Vec<ScanFile>) -> R<Id> {
        Ok(self.client.attach_document(&title, &kind, collection, files.into_iter().map(Into::into).collect())?.envelope.id)
    }
    /// Nothing is stored when it fails. The first proposal is about the document itself: its title, date and text.
    pub async fn scan(&self, files: Vec<ScanFile>, collection: Collection) -> R<ScanOutcome> {
        let ai = self.ai().await?;
        let input: Vec<_> = files.iter().map(|f| anamnesis_ai::InputFile { name: f.name.clone(), media_type: f.media_type.clone(), data: f.data.clone() }).collect();
        let found = ai.scan(&input).await?;
        let unreadable = found.unreadable.clone();
        let (document, proposals) = self.client.store_scan(files.into_iter().map(Into::into).collect(), convert::scan_draft(found, collection))?;
        Ok(ScanOutcome { document: document.envelope.id, proposals: proposals.into_iter().map(|r| r.envelope.id).collect(), unreadable })
    }
    pub async fn ask(&self, question: String, include_sensitive: bool) -> R<Answer> {
        let records = self.client.records_for_ai(include_sensitive)?;
        Ok(self.ai().await?.ask(&question, &records, &today()).await?.into())
    }
    pub async fn visit_summary(&self, appointment: Option<String>, include_sensitive: bool) -> R<Answer> {
        let records = self.client.records_for_ai(include_sensitive)?;
        Ok(self.ai().await?.visit_summary(appointment.as_deref(), &records, &today()).await?.into())
    }
    // Chat
    /// The last used first.
    pub fn chats(&self) -> R<Vec<ChatInfo>> {
        Ok(self.chats.list()?.into_iter().map(Into::into).collect())
    }
    pub fn start_chat(&self) -> R<Id> {
        Ok(self.chats.start()?)
    }
    /// An empty name removes it.
    pub fn rename_chat(&self, chat: String, name: String) -> R<()> {
        Ok(self.chats.rename(&chat, &name)?)
    }
    /// Oldest first. When the last one is from the user, it has no answer yet: see `pending_approval` and `retry_message`.
    pub fn chat_messages(&self, chat: String) -> R<Vec<ChatMessage>> {
        Ok(self.chats.messages(&chat)?.into_iter().map(Into::into).collect())
    }
    pub fn delete_chat(&self, chat: String) -> R<()> {
        Ok(self.chats.delete(&chat)?)
    }
    pub fn delete_all_chats(&self) -> R<()> {
        Ok(self.chats.delete_all()?)
    }
    /// The message is stored first. After `Offline`, `Refused` or `Attestation` offer `retry_message`.
    /// `Conflict`: the records changed while the AI was reading them; offer the same.
    pub async fn send_message(&self, chat: String, text: String, listener: Arc<dyn ChatListener>) -> R<ChatTurn> {
        let talk = &self.chats;
        talk.add_message(&chat, &text)?;
        self.answer(talk, &chat, Some(listener)).await
    }
    /// Answers the last message, when it has no answer. Goes on where it stopped if it can.
    pub async fn retry_message(&self, chat: String, listener: Arc<dyn ChatListener>) -> R<ChatTurn> {
        self.answer(&self.chats, &chat, Some(listener)).await
    }
    /// `allowed` holds the **version ids** the user left ticked. Empty: share nothing; `scope` then does not matter.
    /// `Conflict`: the request is no longer valid; offer `retry_message`. After `Offline` too: the decision is kept.
    pub async fn answer_approval(&self, request: String, allowed: Vec<Id>, scope: ApprovalScope) -> R<ChatTurn> {
        let talk = &self.chats;
        let chat = talk.decide(&request, &allowed, scope.into())?;
        self.answer(talk, &chat, None).await
    }
    /// The question that still waits, for a screen that was made again. Nil after a restart.
    pub fn pending_approval(&self, chat: String) -> R<Option<ApprovalRequest>> {
        Ok(self.chats.pending(&chat).map(Into::into))
    }
    pub fn stop_message(&self, chat: String) {
        self.chats.stop(&chat);
    }
    /// Ends every approval of this chat and stops a running message. The chat stays in the list.
    pub fn close_chat(&self, chat: String) {
        self.chats.close(&chat);
    }
}
