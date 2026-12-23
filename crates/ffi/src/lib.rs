//! What the Android and iOS apps call. Both apps are written against these signatures.
use anamnesis_core::{model::*, rules::*};
use anamnesis_client as client;
use client::{Client, ClientError, RecordView};
use std::sync::{RwLock, Arc, Mutex, PoisonError};
uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum AppError {
    #[error("offline")] Offline,
    #[error("sign in again")] SignedOut,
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

/// `AccessEnded`: this device was removed or the keys were replaced; it must be scanned again. `Frozen`: someone
/// with the recovery words froze the account. `Closing`: it is being deleted, see `closing_date`.
/// `LogChanged`: the server no longer shows what this device saw before; it must be scanned again. In these four a
/// device that has records can still read and write them, and nothing is erased by itself.
#[derive(Debug, uniffi::Enum, Clone, Copy, PartialEq)] pub enum SessionState { NoAccount, SignedInLocked, Ready, AccessEnded, Frozen, Closing, LogChanged }
/// Hand `options_json` to the platform passkey API. It already asks for the PRF extension.
#[derive(uniffi::Record)] pub struct PasskeyRequest { pub ceremony: String, pub options_json: String }
#[derive(uniffi::Record)] pub struct NewAccount { pub recovery_words: String, pub fingerprint: String }
#[derive(uniffi::Record)] pub struct Draft { pub collection: Collection, pub source: Source, pub documents: Vec<Id>, pub note: Option<String>, pub body: Body }
#[derive(uniffi::Record)] pub struct Proposal { pub proposed: Record, pub current: Option<Record>, pub author_name: String, pub author_is_agent: bool }
#[derive(uniffi::Record)] pub struct RecordConflict { pub record: Id, pub mine: Record, pub theirs: Record }
#[derive(uniffi::Record)] pub struct PairingPreview { pub pairing: Id, pub is_agent: bool, pub name: String, pub code: String }
#[derive(uniffi::Record, Clone)] pub struct AgentGrant { pub collection: Collection, pub can_propose: bool }
#[derive(uniffi::Record)] pub struct Principal { pub id: Id, pub name: String, pub is_agent: bool, pub is_this_device: bool, pub grants: Vec<AgentGrant>, pub issued_at: Timestamp, pub expires_at: Option<Timestamp>, /** Revoked or expired; only agents stay listed after that. */ pub ended: bool }
/// `last_used_at` is the last sign-in, nil when there was none. `unlocks`: it can open the account on a new
/// device, not only sign in.
#[derive(uniffi::Record)] pub struct PasskeyInfo { pub id: String, pub name: String, pub created_at: Timestamp, pub last_used_at: Option<Timestamp>, pub unlocks: bool }
/// What the user looked at when they decided. `edited` replaces the body when they corrected it.
#[derive(uniffi::Record)] pub struct Reviewed { pub id: Id, pub version_id: Id, pub edited: Option<Body> }
#[derive(uniffi::Record)] pub struct SyncStatus { pub last_synced: Option<Timestamp>, pub waiting: u32, pub conflicts: u32, pub problem: Option<String> }
#[derive(uniffi::Record)] pub struct Answer { pub text: String, /** Records it relies on; every id exists. */ pub cites: Vec<Id>, pub complete: bool, /** False when the records do not answer the question; `text` then says so. */ pub supported: bool }
#[derive(uniffi::Record)] pub struct ScanFile { pub name: String, pub media_type: String, pub data: Vec<u8> }
#[derive(uniffi::Record)] pub struct ScanOutcome { pub document: Id, pub proposals: Vec<Id>, pub unreadable: Vec<String> }

/// A version that is kept but not trusted, or an upload that the server refused.
#[derive(uniffi::Record)] pub struct RecordProblem { pub record: Id, pub version_id: Id, pub message: String }

/// Who has to connect again.
#[derive(uniffi::Record)] pub struct Reconnect { pub devices: Vec<Principal>, pub agents: Vec<Principal> }
/// `sent`: the server may have done it already, so it can be finished but not cancelled.
#[derive(uniffi::Record)] pub struct PendingReplacement { pub new_words: String, pub sent: bool }
/// `new_words` is set until `run_move` starts: show them again and check them. Then call `run_move`.
#[derive(uniffi::Record)] pub struct PendingMove { pub new_words: Option<String> }
/// `missing_files`: titles of documents with a file that could not be read in the old account either.
#[derive(uniffi::Record)] pub struct MoveResult { pub reconnect: Reconnect, pub missing_files: Vec<String> }
/// Called from any thread.
#[uniffi::export(with_foreign)]
pub trait MoveListener: Send + Sync { fn on_progress(&self, done: u32, total: u32); }
/// `at` is when the server says it arrived; nil when unknown.
#[derive(uniffi::Record)] pub struct ReviewItem { pub record: Id, pub at: Option<Timestamp>, pub change: ReviewChange }
/// `before` can be restored; nil for a new record. `current`: nothing newer was written since.
#[derive(uniffi::Enum)] #[allow(clippy::large_enum_variant)] pub enum ReviewChange { Wrote { version: Record, before: Option<Record>, current: bool }, Deleted }

mod convert;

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
    /// Another one after a move to a new account.
    client: RwLock<Arc<Client>>,
    listener: Mutex<Option<Arc<dyn ChangeListener>>>,
    /// The verified connection to the private AI service, and the session token it uses.
    ai: Mutex<Option<(String, anamnesis_ai::Ai)>>,
}

impl AppCore {
    fn client(&self) -> Arc<Client> {
        self.client.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
    async fn ai(&self) -> R<anamnesis_ai::Ai> {
        let token = self.client().session_token().await?;
        let known = self.ai.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some((for_token, ai)) = known && for_token == token {
            return Ok(ai);
        }
        let server_url = self.client().server_url().ok_or(AppError::SignedOut)?;
        let cache_secret = *self.client().derived_secret("tinfoil-cache")?;
        let ai = anamnesis_ai::Ai::connect(anamnesis_ai::RelayConfig { server_url, bearer_token: token.clone(), cache_secret }).await?;
        *self.ai.lock().unwrap_or_else(PoisonError::into_inner) = Some((token, ai.clone()));
        Ok(ai)
    }
    /// Raw wearable data never goes to the AI (rule 17).
    fn ai_records(&self, include_sensitive: bool) -> R<Vec<Record>> {
        let collections: &[Collection] = if include_sensitive { &[Collection::General, Collection::Sensitive] } else { &[Collection::General] };
        Ok(self.client().view_of(collections).all()?)
    }
    /// Views read through `RecordView`, which cannot fail. This makes them fail when they should.
    fn view(&self) -> R<client::View> {
        self.client().principals()?;
        Ok(self.client().view())
    }
}
fn today() -> LocalDate {
    jiff::ZonedDateTime::now().date().to_string()
}

#[uniffi::export(async_runtime = "tokio")]
impl AppCore {
    #[uniffi::constructor]
    pub fn new(data_dir: String, server_url: String, device_name: String, secure: Arc<dyn SecureStore>) -> R<Arc<Self>> {
        let config = client::Config { data_dir: data_dir.into(), server_url: Some(server_url), name: Some(device_name) };
        Ok(Arc::new(Self { client: RwLock::new(Client::open(config, Arc::new(convert::Store(secure)))?), listener: Mutex::default(), ai: Mutex::default() }))
    }
    pub fn state(&self) -> SessionState {
        match self.client().phase() {
            client::Phase::Open => {}
            client::Phase::AccessEnded => return SessionState::AccessEnded,
            client::Phase::Frozen => return SessionState::Frozen,
            client::Phase::Closing { .. } => return SessionState::Closing,
            client::Phase::LogChanged => return SessionState::LogChanged,
        }
        match self.client().state() {
            client::State::NoAccount => SessionState::NoAccount,
            client::State::SignedInLocked | client::State::Unconfirmed => SessionState::SignedInLocked,
            client::State::Ready => SessionState::Ready,
        }
    }
    pub fn set_listener(&self, listener: Arc<dyn ChangeListener>) {
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener.clone());
        self.client().set_on_change(move || listener.on_change());
    }
    // Account
    pub async fn begin_sign_up(&self) -> R<PasskeyRequest> {
        Ok(self.client().begin_sign_up().await?.into())
    }
    pub async fn finish_sign_up(&self, ceremony: String, credential_json: String) -> R<NewAccount> {
        Ok(self.client().finish_sign_up(&ceremony, &credential_json).await?.into())
    }
    pub async fn begin_sign_in(&self) -> R<PasskeyRequest> {
        Ok(self.client().begin_sign_in().await?.into())
    }
    /// Ready when the passkey gave a PRF result that opens the account; otherwise SignedInLocked.
    pub async fn finish_sign_in(&self, ceremony: String, credential_json: String) -> R<SessionState> {
        self.client().finish_sign_in(&ceremony, &credential_json).await?;
        Ok(self.state())
    }
    pub async fn begin_add_passkey(&self) -> R<PasskeyRequest> {
        Ok(self.client().begin_add_passkey().await?.into())
    }
    /// Adds a passkey to this account. True when it can also unlock the account on a new device.
    pub async fn finish_add_passkey(&self, ceremony: String, credential_json: String) -> R<bool> {
        Ok(self.client().finish_add_passkey(&ceremony, &credential_json).await?)
    }
    /// The passkeys that can sign in to this account. Devices only.
    pub async fn passkeys(&self) -> R<Vec<PasskeyInfo>> {
        Ok(self.client().passkeys().await?.into_iter().map(Into::into).collect())
    }
    /// Signs out whoever used this passkey, and removes its copy of the account key. Warn before the
    /// last one: without passkeys, only this account's devices and recovery words can open it.
    pub async fn remove_passkey(&self, id: String) -> R<()> {
        Ok(self.client().remove_passkey(&id).await?)
    }
    pub async fn unlock_with_recovery(&self, words: String) -> R<()> {
        Ok(self.client().unlock_with_recovery(&words).await?)
    }
    /// Deprecated: always `Refused`. The recovery words are fixed when the account is made. Remove the button.
    pub async fn replace_recovery_key(&self) -> R<NewAccount> {
        Ok(self.client().replace_recovery_key().await?.into())
    }
    pub fn fingerprint(&self) -> Option<String> {
        self.client().fingerprint()
    }
    pub async fn sign_out_and_erase(&self) -> R<()> {
        self.ai.lock().unwrap_or_else(PoisonError::into_inner).take();
        Ok(self.client().disconnect().await?)
    }
    /// Closes the account for every device at once and returns the date on which the server erases it, in
    /// 7 days. This device keeps its records. Only the recovery words can cancel it: say so first.
    /// Also works while SignedInLocked, within 5 minutes after signing in with a passkey.
    pub async fn delete_account(&self) -> R<Timestamp> {
        Ok(self.client().delete_account().await?)
    }
    /// Erases the account on the server at once, and this device's copy.
    pub async fn delete_account_now(&self, words: String) -> R<()> {
        self.ai.lock().unwrap_or_else(PoisonError::into_inner).take();
        Ok(self.client().delete_account_now(&words).await?)
    }
    /// Not after a theft: the thief still has the keys. Offer the key replacement then.
    pub async fn cancel_deletion(&self, words: String) -> R<()> {
        Ok(self.client().cancel_deletion(&words).await?)
    }
    /// When the server erases the account, while the state is `Closing`.
    pub fn closing_date(&self) -> Option<Timestamp> {
        match self.client().phase() {
            client::Phase::Closing { erase_at } => Some(erase_at),
            _ => None,
        }
    }
    // A lost or stolen device: replacing every key. See "Round 3" in the README for the order of screens.
    /// Freezes the account and returns the new recovery words. Call it again with the same words to start over.
    pub async fn begin_key_replacement(&self, old_words: String) -> R<String> {
        Ok(self.client().begin_key_replacement(&old_words).await?)
    }
    /// What to resume after the app was killed.
    pub fn pending_key_replacement(&self) -> R<Option<PendingReplacement>> {
        Ok(self.client().pending_key_replacement()?.map(Into::into))
    }
    /// After the user typed some of the new words back. After `Offline`, call it again.
    /// `Refused` when another device was faster: the new words are then void, and `pending_key_replacement` is nil.
    pub async fn finish_key_replacement(&self) -> R<Reconnect> {
        Ok(self.client().finish_key_replacement().await?.into())
    }
    /// Lifts the freeze. `Refused` once the replacement was sent.
    pub async fn cancel_key_replacement(&self) -> R<()> {
        Ok(self.client().cancel_key_replacement().await?)
    }
    /// The list from the last replacement or move, until `reconnect_done`.
    pub fn to_reconnect(&self) -> R<Option<Reconnect>> {
        Ok(self.client().to_reconnect()?.map(Into::into))
    }
    pub fn reconnect_done(&self) -> R<()> {
        Ok(self.client().reconnect_done()?)
    }
    /// Devices whose access has ended and that wrote something, for `changes_by`.
    pub fn removed_devices(&self) -> R<Vec<Principal>> {
        Ok(self.client().removed_devices()?.into_iter().map(Into::into).collect())
    }
    /// What a device or agent wrote or deleted since then, newest first. The times are the server's word.
    pub fn changes_by(&self, principal: String, since: Timestamp) -> R<Vec<ReviewItem>> {
        Ok(self.client().changes_by(&principal, since)?.into_iter().map(Into::into).collect())
    }
    /// Writes an earlier version again on top. `base_version_id` is the version the user saw as the newest.
    pub fn restore_version(&self, record: String, version_id: String, base_version_id: String) -> R<Record> {
        Ok(self.client().restore_version(&record, &version_id, &base_version_id)?)
    }
    // A new account with new recovery words, for a user who lost them
    pub async fn begin_move(&self) -> R<PasskeyRequest> {
        Ok(self.client().begin_move().await?.into())
    }
    pub async fn finish_move_sign_up(&self, ceremony: String, credential_json: String) -> R<NewAccount> {
        Ok(self.client().finish_move_sign_up(&ceremony, &credential_json).await?.into())
    }
    pub fn pending_move(&self) -> R<Option<PendingMove>> {
        Ok(self.client().pending_move()?.map(Into::into))
    }
    /// Call it after the user typed some of the new words back. Copies everything, checks the copy, and then
    /// switches this device to the new account. After any error, call it again: it goes on where it stopped.
    pub async fn run_move(&self, listener: Arc<dyn MoveListener>) -> R<MoveResult> {
        let (client, result) = self.client().run_move(move |p| listener.on_progress(p.done, p.total)).await?;
        if let Some(listener) = self.listener.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            client.set_on_change(move || listener.on_change());
        }
        self.ai.lock().unwrap_or_else(PoisonError::into_inner).take();
        *self.client.write().unwrap_or_else(PoisonError::into_inner) = client;
        if let Some(listener) = self.listener.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            listener.on_change();
        }
        Ok(result.into())
    }
    /// Deletes the unfinished copy. The old account was never changed.
    pub async fn abandon_move(&self) -> R<()> {
        Ok(self.client().abandon_move().await?)
    }
    /// True after a move, until the old account was deleted or forgotten.
    pub fn has_old_account(&self) -> bool {
        self.client().has_old_account()
    }
    /// Closes the old account and returns the date on which it is erased. Its copy on this device is erased now.
    pub async fn delete_old_account(&self) -> R<Timestamp> {
        Ok(self.client().delete_old_account().await?)
    }
    /// Keeps the old account on the server and erases only its copy on this device.
    pub fn forget_old_account(&self) -> R<()> {
        Ok(self.client().forget_old_account()?)
    }
    // Checking now and then that the user still has the recovery words
    pub fn words_check_due(&self, now: Timestamp) -> R<bool> {
        Ok(self.client().words_check_due(now)?)
    }
    /// All 24 words. Nothing about them is stored: they are compared with the account's public recovery key.
    pub fn check_words(&self, words: String) -> R<bool> {
        Ok(self.client().check_words(&words)?)
    }
    /// Asks again in 7 days.
    pub fn snooze_words_check(&self, now: Timestamp) -> R<()> {
        Ok(self.client().snooze_words_check(now)?)
    }
    // Pairing: this device asking to join (QR text), and approving others
    pub async fn begin_join(&self) -> R<String> {
        Ok(self.client().begin_join().await?)
    }
    /// The QR text of a request that still waits, also after the app was killed: show it and call `wait_for_join`.
    pub fn pending_join(&self) -> R<Option<String>> {
        Ok(self.client().pending_join()?)
    }
    /// Forgets the pending request; a running `wait_for_join` returns an error at once.
    pub fn cancel_join(&self) -> R<()> {
        Ok(self.client().cancel_join()?)
    }
    /// The six words of an approval that waits for `confirm_join`, also after the app was killed. Works the
    /// same for a new device and for one that joins again.
    pub fn join_to_confirm(&self) -> Option<String> {
        self.client().join_to_confirm()
    }
    /// Afterwards `join_to_confirm()` has the words to compare. In `AccessEnded` and `LogChanged` the records
    /// stay, and changes that were not sent move over after `confirm_join`.
    pub async fn wait_for_join(&self) -> R<()> {
        Ok(self.client().wait_for_approval().await?)
    }
    /// Call this only when the user says that the words match the approving device, and the state becomes
    /// Ready. If they do not match, call `cancel_join`.
    pub async fn confirm_join(&self) -> R<()> {
        Ok(self.client().confirm_join().await?)
    }
    /// Accepts QR text or a typed code. Fails if the keys do not match the code.
    pub async fn preview_pairing(&self, code: String) -> R<PairingPreview> {
        Ok(self.client().preview_pairing(&code).await?.into())
    }
    /// `grants` and `expires_at` apply to agents only.
    pub async fn approve_pairing(&self, pairing: String, grants: Vec<AgentGrant>, expires_at: Option<Timestamp>) -> R<()> {
        let grants: Vec<_> = grants.into_iter().map(Into::into).collect();
        Ok(self.client().approve_pairing(&pairing, &grants, expires_at).await?)
    }
    pub async fn decline_pairing(&self, pairing: String) -> R<()> {
        Ok(self.client().decline_pairing(&pairing).await?)
    }
    pub async fn principals(&self) -> R<Vec<Principal>> {
        match self.client().sync().await {
            Ok(_) | Err(ClientError::Offline) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(self.client().principals()?.into_iter().map(Into::into).collect())
    }
    pub async fn revoke(&self, principal: String) -> R<()> {
        Ok(self.client().revoke(&principal).await?)
    }
    // Records
    pub async fn sync(&self) -> R<SyncStatus> {
        Ok(self.client().sync().await?.into())
    }
    pub fn sync_status(&self) -> SyncStatus {
        self.client().sync_status().into()
    }
    pub fn list(&self, kind: RecordKind) -> R<Vec<Record>> {
        Ok(self.client().list(kind)?)
    }
    /// The current fact, or else a waiting proposal.
    pub fn get(&self, id: String) -> R<Option<Record>> {
        Ok(self.client().get(&id)?)
    }
    pub fn history(&self, id: String) -> R<Vec<Record>> {
        Ok(self.client().history(&id)?)
    }
    pub fn search(&self, text: String) -> R<Vec<Record>> {
        Ok(self.client().search(&text)?)
    }
    pub fn create(&self, draft: Draft) -> R<Record> {
        Ok(self.client().create(draft.into())?)
    }
    /// Creates several records at once, or none. "@0", "@1"... in an ID field refers to an earlier draft.
    pub fn create_all(&self, drafts: Vec<Draft>) -> R<Vec<Record>> {
        Ok(self.client().create_all(drafts.into_iter().map(Into::into).collect())?)
    }
    /// `draft.collection` must stay the same.
    pub fn update(&self, id: String, base_version_id: String, draft: Draft) -> R<Record> {
        Ok(self.client().update(&id, &base_version_id, draft.into())?)
    }
    /// `version_id` is what the user saw. `Conflict` when it is no longer the newest.
    pub fn mark_error(&self, id: String, version_id: String) -> R<()> {
        Ok(self.client().mark_error(&id, &version_id)?)
    }
    pub async fn delete_forever(&self, id: String) -> R<()> {
        Ok(self.client().delete_forever(&id).await?)
    }
    /// In the order they were made, so a record comes after the ones it refers to.
    pub fn proposals(&self) -> R<Vec<Proposal>> {
        Ok(self.client().proposals()?.into_iter().map(Into::into).collect())
    }
    /// `Conflict` when a newer version arrived since the user looked: show that one.
    /// Refused while a record it refers to is still a proposal; see `missing_references` and `accept_all`.
    pub fn accept(&self, reviewed: Reviewed) -> R<Record> {
        Ok(self.client().accept(reviewed.into())?)
    }
    /// Accepts all of these proposals in the right order, or none.
    pub fn accept_all(&self, reviewed: Vec<Reviewed>) -> R<Vec<Record>> {
        let reviewed: Vec<_> = reviewed.into_iter().map(Into::into).collect();
        Ok(self.client().accept_all(&reviewed)?)
    }
    /// Records this one refers to that are not facts yet.
    pub fn missing_references(&self, id: String) -> R<Vec<String>> {
        Ok(self.client().missing_references(&id)?)
    }
    pub fn reject(&self, id: String, version_id: String) -> R<()> {
        Ok(self.client().reject(&id, &version_id)?)
    }
    pub fn conflicts(&self) -> R<Vec<RecordConflict>> {
        Ok(self.client().conflicts()?.into_iter().map(Into::into).collect())
    }
    /// Both version ids are what the user saw. `Conflict` when either has changed: show the new pair.
    pub fn resolve_conflict(&self, record: String, mine_version_id: String, theirs_version_id: String, keep_mine: bool) -> R<()> {
        Ok(self.client().resolve_conflict(&record, &mine_version_id, &theirs_version_id, keep_mine)?)
    }
    /// Versions that are kept but not trusted. A new version by the user settles one.
    pub fn problems(&self) -> R<Vec<RecordProblem>> {
        Ok(self.client().problems()?.into_iter().map(Into::into).collect())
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
        Ok(self.client().document_file(&document, index as usize).await?)
    }
    pub async fn attach_document(&self, title: String, kind: String, collection: Collection, files: Vec<ScanFile>) -> R<Id> {
        Ok(self.client().attach_document(&title, &kind, collection, files.into_iter().map(Into::into).collect())?.envelope.id)
    }
    /// Nothing is stored when it fails. The first proposal is about the document itself: its title, date and text.
    pub async fn scan(&self, files: Vec<ScanFile>, collection: Collection) -> R<ScanOutcome> {
        let ai = self.ai().await?;
        let input: Vec<_> = files.iter().map(|f| anamnesis_ai::InputFile { name: f.name.clone(), media_type: f.media_type.clone(), data: f.data.clone() }).collect();
        let found = ai.scan(&input).await?;
        let unreadable = found.unreadable.clone();
        let (document, proposals) = self.client().store_scan(files.into_iter().map(Into::into).collect(), convert::scan_draft(found, collection))?;
        Ok(ScanOutcome { document: document.envelope.id, proposals: proposals.into_iter().map(|r| r.envelope.id).collect(), unreadable })
    }
    pub async fn ask(&self, question: String, include_sensitive: bool) -> R<Answer> {
        let records = self.ai_records(include_sensitive)?;
        Ok(self.ai().await?.ask(&question, &records, &today()).await?.into())
    }
    pub async fn visit_summary(&self, appointment: Option<String>, include_sensitive: bool) -> R<Answer> {
        let records = self.ai_records(include_sensitive)?;
        Ok(self.ai().await?.visit_summary(appointment.as_deref(), &records, &today()).await?.into())
    }
}
