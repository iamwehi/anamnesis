//! Document files and permanent deletion.
use crate::{Client, client::*, db, http::{Payload, Route, is_id}, keys::Me, types::*};
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use reqwest::Method;
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

fn changed() -> ClientError {
    ClientError::Integrity("the file is not the one that was attached".into())
}
pub(crate) fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// What a scan found, ready to store.
pub struct ScanDraft {
    pub collection: Collection,
    /// What the AI read about the document itself. Stored as a proposal (rule 10). Its `files` are ignored.
    pub details: Document,
    /// Bodies and notes of proposals. Source and documents are filled in here.
    pub records: Vec<(Body, Option<String>)>,
}

impl Client {
    /// Stores the files here and queues them for upload. Works offline.
    pub fn attach_document(&self, title: &str, kind: &str, collection: Collection, files: Vec<FileData>) -> Result<Record> {
        self.device_write(|tx, me| self.store_document(tx, me, title, kind, collection, files))
    }
    fn store_document(&self, tx: &Transaction, me: &Me, title: &str, kind: &str, collection: Collection, files: Vec<FileData>) -> Result<Record> {
        if files.is_empty() {
            return Err(ClientError::Input("a document needs at least one file".into()));
        }
        let id = new_id();
        let mut refs = Vec::new();
        for f in files {
            if f.data.is_empty() || f.data.len() > crypto::MAX_PLAINTEXT {
                return Err(ClientError::Input("a file must have content and be smaller than 64 MiB".into()));
            }
            let blob_id = new_id();
            tx.execute("INSERT INTO blobs (id, record, collection, todo, data) VALUES (?1, ?2, ?3, 1, ?4)", params![blob_id, id, db::word(collection), f.data])?;
            refs.push(FileRef { blob_id, sha256: sha256(&f.data), media_type: f.media_type, size: f.data.len() as u64 });
        }
        let document = Document {
            kind: kind.into(),
            title: Some(title.trim().to_owned()).filter(|t| !t.is_empty()),
            issued_at: None,
            issuer: None,
            language: None,
            files: refs,
            pages: None,
            expires_at: None,
            text: None,
        };
        let source = Source { kind: SourceKind::Myself, person: None, confidence: None };
        self.append(tx, me, &id, RecordState::Confirmed, Draft { collection, source, documents: vec![], note: None, body: Body::Document { value: document } })
    }

    /// Stores a scanned document and what was read from it, all or nothing. The file itself is fact;
    /// everything the AI read, also about the document, is proposed. Returns the document and the proposals.
    pub fn store_scan(&self, files: Vec<FileData>, scan: ScanDraft) -> Result<(Record, Vec<Record>)> {
        self.device_write(|tx, me| {
            let title = files.first().map(|f| f.name.clone()).unwrap_or_default();
            let document = self.store_document(tx, me, &title, "other", scan.collection, files)?;
            let id = document.envelope.id.clone();
            let draft = |documents, note, body| Draft { collection: scan.collection, source: Source { kind: SourceKind::AiScan, person: None, confidence: None }, documents, note, body };
            let mut details = scan.details;
            if let Body::Document { value } = &document.body {
                details.files.clone_from(&value.files);
            }
            let mut proposals = vec![self.append(tx, me, &id, RecordState::Proposed, draft(vec![], None, Body::Document { value: details }))?];
            let drafts = scan.records.into_iter().map(|(body, note)| draft(vec![id.clone()], note, body)).collect();
            proposals.extend(self.append_all(tx, me, drafts, |_| RecordState::Proposed)?);
            Ok((document, proposals))
        })
    }

    /// The content of one file. Downloads it once, checks it and keeps it for offline use.
    pub async fn document_file(&self, document: &str, index: usize) -> Result<Vec<u8>> {
        let me = self.me()?;
        let record = self.get(document)?.ok_or(ClientError::NotFound)?;
        let Body::Document { value } = record.body else { return Err(ClientError::NotFound) };
        let file = value.files.into_iter().nth(index).ok_or(ClientError::NotFound)?;
        let here = self.with_db(|db| Ok(db.query_row("SELECT data FROM blobs WHERE id = ?1", [&file.blob_id], |r| r.get::<_, Option<Vec<u8>>>(0)).optional()?.flatten()))?;
        if let Some(data) = here {
            return if sha256(&data) == file.sha256 { Ok(data) } else { Err(changed()) };
        }
        let collection = db::word(record.envelope.collection);
        let data = self.download(&me, &collection, &file).await?;
        self.with_db_quietly(|db| {
            // A row belongs to its record. An agent's document may name the file of another one.
            if db::names_file(db, document, &file.blob_id)? {
                db.execute("INSERT OR IGNORE INTO blobs (id, record, collection, todo, data) VALUES (?1, ?2, ?3, 0, ?4)", params![file.blob_id, document, collection, data])?;
            }
            Ok(())
        })?;
        Ok(data)
    }
    /// Gets a file from the server and checks that it is the one that was attached.
    pub(crate) async fn download(&self, me: &Me, collection: &str, file: &FileRef) -> Result<Vec<u8>> {
        // The ID goes into a URL and may come from another author.
        if !is_id(&file.blob_id) {
            return Err(changed());
        }
        let sealed = self.authed_bytes(Method::GET, Route::id("/blobs/", &file.blob_id, ""), &[("collection", collection)], Payload::None).await?;
        let ring = read(&self.ring);
        let data = ring.all(collection).find_map(|key| crypto::open_blob(&me.account, &file.blob_id, key, &sealed).ok()).ok_or_else(changed)?;
        if sha256(&data) == file.sha256 { Ok(data) } else { Err(changed()) }
    }

    /// Removes every version of a record and its files, here and on the server. Needs the network,
    /// unless the record was never uploaded.
    pub async fn delete_forever(&self, id: &str) -> Result<()> {
        let me = self.me()?;
        me.device_key()?;
        let _one = self.online.lock().await;
        let collection = |db: &rusqlite::Connection| Ok(db.query_row("SELECT collection FROM versions WHERE record = ?1 LIMIT 1", [id], |r| r.get::<_, String>(0)).optional()?);
        let local = self.transact(|tx| {
            let Some(collection) = collection(tx)? else { return Err(ClientError::NotFound) };
            let sent: bool = tx.query_row("SELECT max(sent OR seq IS NOT NULL) FROM versions WHERE record = ?1", [id], |r| r.get(0))?;
            if !sent {
                // Its files may have been uploaded already.
                db::purge(tx, id, &collection, true)?;
            }
            Ok(!sent)
        })?;
        if local {
            self.changed();
            return Ok(());
        }
        self.sync_locked(&me).await?;
        // None: another device was faster.
        let Some(collection) = self.with_db(|db| collection(db))? else { return Ok(()) };
        let tombstone = crypto::sign_tombstone(&me.account, &collection, id, &me.principal, &me.secret);
        match self.authed::<serde_json::Value>(Method::POST, "/tombstones", &[], Some(&tombstone)).await {
            Ok(_) | Err(ClientError::NotFound) => {}
            Err(e) => return Err(e),
        }
        self.transact(|tx| db::purge(tx, id, &collection, true))?;
        self.changed();
        match self.sync_locked(&me).await {
            // It is gone here and there; the rest can wait.
            Err(ClientError::Offline) => Ok(()),
            r => r,
        }
    }
}
