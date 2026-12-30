use super::*;
use crate::{Kind, MAX_BLOB, MAX_BLOB_BYTES, storage::BlobRow};
use bytes::Bytes;
use futures_util::{StreamExt, stream::BoxStream};
use hl_crypto::sha256;
use object_store::{ObjectStoreExt, PutPayload, path::Path};

/// Vault, blob and a random part, all in hex. The random part makes sure that no upload can replace another one.
fn object_name(vault: &Id, id: &Id) -> Result<String> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| Failure::storage("no random numbers"))?;
    Ok(format!("{}/{}/{}", hex::encode(vault), hex::encode(id), hex::encode(random)))
}

impl<S: Storage> Server<S> {
    pub(crate) async fn delete_object(&self, name: &str) {
        match self.blobs.delete(&Path::from(name)).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            // The sweep tries again.
            Err(_) => tracing::warn!("a blob could not be deleted"),
        }
    }

    /// The size of a file, and the file as it comes from the store. Many can load one at the same time.
    pub(crate) async fn download(&self, r: &Request) -> Result<(u64, BoxStream<'static, std::io::Result<Bytes>>)> {
        self.check_signature(r)?;
        let segments: Vec<&str> = r.path.strip_prefix("/v1/").unwrap_or_default().split('/').collect();
        let ["vaults", vault, "blobs", blob] = segments[..] else { return Err(Failure::not_found()) };
        let Next::Get(object) = self.next(r, fixed(vault)?, fixed(blob)?).await? else {
            return Err(Failure::not_found());
        };
        let object = self.blobs.get(&Path::from(object)).await.map_err(|_| Failure::storage("reading a blob"))?;
        Ok((object.meta.size, object.into_stream().map(|part| part.map_err(std::io::Error::other)).boxed()))
    }

    async fn next(&self, r: &Request, vault: Id, id: Id) -> Result<Next> {
        let mut tx = self.storage.begin().await?;
        match self.blob_in(&mut tx, r, vault, id).await {
            // A connection is not kept while a slow store answers.
            Ok(next @ Next::Put(_)) => {
                tx.rollback().await;
                Ok(next)
            }
            Ok(next) => tx.commit().await.map(|()| next),
            Err(e) => {
                tx.rollback().await;
                Err(e)
            }
        }
    }

    pub(super) async fn blob(&self, r: &Request, vault: Id, id: Id) -> Result<Response> {
        match self.next(r, vault, id).await? {
            Next::Done => Ok(Response::ok()),
            Next::Delete(object) => {
                self.delete_object(&object).await;
                Ok(Response::ok())
            }
            Next::Get(object) => {
                let object =
                    self.blobs.get(&Path::from(object)).await.map_err(|_| Failure::storage("reading a blob"))?;
                let body = object.bytes().await.map_err(|_| Failure::storage("reading a blob"))?;
                Ok(Response { status: 200, kind: Kind::Bytes, body })
            }
            Next::Put(row) => {
                // The row comes last: a blob that is listed is there. An object without a row is swept later.
                let payload = PutPayload::from_bytes(r.body.clone());
                let put = self.blobs.put(&Path::from(row.object.as_str()), payload).await;
                put.map_err(|_| Failure::storage("writing a blob"))?;
                let mut tx = self.storage.begin().await?;
                let used = match self.add_blob(&mut tx, vault, id, &row).await {
                    Ok(used) => tx.commit().await.map(|()| used),
                    Err(e) => {
                        tx.rollback().await;
                        Err(e)
                    }
                };
                // After a failed commit it is not known whether the row is there. The sweep finds out.
                if matches!(&used, Ok(false)) || used.as_ref().is_err_and(|e| e.status < 500) {
                    self.delete_object(&row.object).await;
                }
                used.map(|_| Response::ok())
            }
        }
    }

    /// Removes objects without a row: an upload that stopped halfway, or a deletion that failed.
    pub async fn sweep(&self) -> Result<u64> {
        let old = self.now().saturating_sub(3600) as i64;
        let mut list = self.blobs.list(None);
        let mut removed = 0;
        while let Some(object) = list.next().await {
            let object = object.map_err(|_| Failure::storage("listing blobs"))?;
            // A new one may still get its row.
            if object.last_modified.timestamp() > old {
                continue;
            }
            let name = object.location.as_ref();
            let parts: Vec<&str> = name.split('/').collect();
            let [vault, id, _] = parts[..] else { continue };
            let (Ok(vault), Ok(id)) = (fixed(vault), fixed(id)) else { continue };
            let mut tx = self.storage.begin_read().await?;
            let row = tx.blob(&vault, &id).await;
            tx.rollback().await;
            if row?.is_none_or(|r| r.object != name) {
                self.delete_object(name).await;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Returns whether the row names this upload. The same content may have arrived twice at once.
    async fn add_blob(&self, tx: &mut S::Tx, vault: Id, id: Id, row: &BlobRow) -> Result<bool> {
        tx.vault_cursor(&vault, true).await?.ok_or(Failure::not_found())?;
        match tx.blob(&vault, &id).await? {
            Some(b) if b.hash == row.hash => Ok(false),
            Some(_) => Err(Failure::conflict("exists")),
            None if tx.blob_bytes(&row.account).await? + row.size > MAX_BLOB_BYTES => {
                Err(Failure::new(403, "storage_full"))
            }
            None => tx.add_blob(&vault, &id, row).await.map(|()| true),
        }
    }

    async fn blob_in(&self, tx: &mut S::Tx, r: &Request, vault: Id, id: Id) -> Result<Next> {
        let who = self.who(tx, r).await?;
        let (_, role) = self.vault_for(tx, &who, &vault).await?;
        // An app that may read notes has the keys of the files as well, but nobody was asked about the files.
        let Who::Account(account) = &who else { return Err(Failure::new(403, "not_for_apps")) };
        let stored = tx.blob(&vault, &id).await?;
        match r.method.as_str() {
            "GET" => stored.map(|b| Next::Get(b.object)).ok_or(Failure::not_found()),
            "PUT" => {
                if role == Some(Role::Viewer) {
                    return Err(Failure::new(403, "read_only"));
                }
                if r.body.is_empty() || r.body.len() > MAX_BLOB {
                    return Err(Failure::new(413, "too_large"));
                }
                let (size, hash) = (r.body.len() as u64, sha256(&r.body));
                let row = BlobRow { account: account.id, size, hash, object: object_name(&vault, &id)? };
                match stored {
                    Some(b) if b.hash == row.hash => Ok(Next::Done),
                    Some(_) => Err(Failure::conflict("exists")),
                    None if tx.blob_bytes(&account.id).await? + row.size > MAX_BLOB_BYTES => {
                        Err(Failure::new(403, "storage_full"))
                    }
                    None => Ok(Next::Put(row)),
                }
            }
            "DELETE" => {
                let Some(b) = stored else { return Ok(Next::Done) };
                if b.account != account.id && !matches!(role, Some(Role::Owner | Role::Editor)) {
                    return Err(Failure::new(403, "not_your_blob"));
                }
                tx.delete_blob(&vault, &id).await?;
                Ok(Next::Delete(b.object))
            }
            _ => Err(Failure::not_found()),
        }
    }
}

enum Next {
    Done,
    Get(String),
    Put(BlobRow),
    Delete(String),
}
