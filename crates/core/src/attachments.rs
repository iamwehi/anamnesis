//! Files, section 4.6. They are kept and sent encrypted; plain bytes exist only in memory, until the user saves them.
use crate::{
    Core, Draft, Error, Result,
    sync::{Session, lock, stamp},
};
use hl_crypto::{
    Secret,
    files::{self, FileKey},
};
use hl_log::{Record, may_write};
use hl_schema::{Id, Map, Read, cbor, id_hex};
use hl_store::Blob;
use hl_sync::Transport;
use std::{path::Path, sync::Mutex};

struct Attachment {
    blob: Id,
    key: FileKey,
}

impl Core {
    /// Stores a file with an entry that describes it. `about` is the entry it belongs to.
    pub fn attach(
        &mut self,
        person: &Id,
        name: &str,
        media_type: &str,
        data: &[u8],
        about: Option<Id>,
        source: &'static str,
    ) -> Result<Record> {
        if name.trim().is_empty() {
            return Err(Error::usage("a file needs a name"));
        }
        if self.m.is_app {
            return Err(Error::Refused("an app cannot add files"));
        }
        let (sealed, key) = files::encrypt(data, self.m.env.random.as_mut())?;
        let id: Id = self.m.env.bytes()?;
        let fields = Map::from([
            ("name".into(), cbor::text(name)),
            ("media_type".into(), cbor::text(media_type)),
            ("size".into(), cbor::uint(key.size)),
            ("blob".into(), cbor::bytes(id)),
            ("key".into(), cbor::bytes(key.key.expose())),
            ("sha256".into(), cbor::bytes(key.sha256)),
        ]);
        let draft = Draft::new("AttachmentAdded", fields, source).refs(about);
        // Both or neither: an entry without its file would promise something that is lost.
        let blob = Blob { id, data: sealed, sent: false };
        Ok(self.add_with(person, vec![draft], |_| Ok(()), |tx| Ok(tx.add_blob(person, &blob)?))?.remove(0))
    }

    fn attachment_of(&self, person: &Id, id: &Id) -> Result<Attachment> {
        let state = &self.m.person(person)?.state;
        let kind = state.event(id).map(|e| e.kind.as_str());
        if kind != Some("AttachmentAdded") {
            return Err(Error::usage("this entry is not a file"));
        }
        let d = state.current_data(id).ok_or_else(|| Error::NotFound(id_hex(id)))?;
        let field = |n: &str| d.get(n).ok_or_else(|| Error::Damaged("the entry of the file".into()));
        let key = Secret::from_slice(field("key")?.as_blob()?)?;
        let key = FileKey { key, size: field("size")?.as_u64()?, sha256: field("sha256")?.as_fixed()? };
        Ok(Attachment { blob: field("blob")?.as_fixed()?, key })
    }

    /// The content, if it is on this device.
    pub fn attachment(&mut self, person: &Id, id: &Id) -> Result<Option<Vec<u8>>> {
        let a = self.attachment_of(person, id)?;
        let sealed = self.db.read(|tx| tx.blob(person, &a.blob))?;
        sealed.map(|s| Ok(files::decrypt(&s, &a.key)?)).transpose()
    }

    /// Files that are nowhere but on this device. A backup does not hold them.
    pub fn unsent_files(&mut self, person: &Id) -> Result<usize> {
        self.db.read(|tx| Ok(tx.unsent_blobs(person)?.len()))
    }
}

impl crate::model::Model {
    /// The file `old` is on the server under the ID `new` now. Its entry says so from here on.
    pub(crate) fn move_file(
        &mut self,
        tx: &hl_store::Tx,
        person: &Id,
        old: &Id,
        new: &Id,
        data: Vec<u8>,
    ) -> Result<()> {
        let state = &self.person(person)?.state;
        let named = |id: &&Id| {
            let blob = state.current_data(id).and_then(|d| d.get("blob")?.as_fixed::<16>().ok());
            state.event(id).is_some_and(|e| e.kind == "AttachmentAdded" && e.author == self.me) && blob == Some(*old)
        };
        let entry = state.ids().find(named).filter(|id| !state.is_retracted(id));
        let correction = entry.and_then(|id| {
            let mut data = state.current_data(id)?.clone();
            data.insert("blob".into(), cbor::bytes(new));
            Some(Map::from([("target".into(), cbor::bytes(state.name_of(id))), ("data".into(), cbor::map(data))]))
        });
        if let Some(fields) = correction {
            self.append(tx, person, Draft::new("EventCorrected", fields, "ui"))?;
        }
        tx.add_blob(person, &Blob { id: *new, data, sent: true })?;
        Ok(tx.delete_blob(person, old)?)
    }
}

/// The content, from this device or from the server, which cannot read or change it unnoticed.
pub fn attachment(core: &Mutex<Core>, transport: &dyn Transport, person: &Id, id: &Id) -> Result<Vec<u8>> {
    let a = {
        let mut core = lock(core);
        if core.m.is_app {
            return Err(Error::Refused("an app cannot open files"));
        }
        if let Some(data) = core.attachment(person, id)? {
            return Ok(data);
        }
        core.attachment_of(person, id)?
    };
    let stamp = stamp(core);
    let sealed = match Session::new(core, transport, &stamp).api.blob(person, &a.blob) {
        Err(hl_sync::Error::Refused { status: 404, .. }) => {
            return Err(Error::Server("the device that added this file has not sent it yet".into()));
        }
        other => other?,
    };
    let data = files::decrypt(&sealed, &a.key)
        .map_err(|_| Error::Server("the server gave back another file than the one that was added".into()))?;
    let blob = Blob { id: a.blob, data: sealed, sent: true };
    lock(core).change(|_, tx| Ok(tx.add_blob(person, &blob)?))?;
    Ok(data)
}

/// Writes a file that only its owner can read, and never replaces one.
pub fn save_new_file(path: &Path, data: &[u8]) -> Result<()> {
    Ok(hl_store::write_new(path, data)?)
}

/// Whether the role lets this device add files.
pub(crate) fn may_send(p: &crate::model::Person, device: &hl_crypto::keys::Unlocker) -> bool {
    p.my_log(device)
        .filter(|(_, rights)| matches!(rights, hl_account::Rights::Role(_)))
        .is_some_and(|(_, rights)| may_write(rights, "AttachmentAdded", "notes", false))
}
