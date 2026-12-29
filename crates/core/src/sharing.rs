//! Members and roles, section 10. Every change goes to the server first: two devices must not decide differently.
use crate::{
    Core, Error, Result,
    model::{Model, Person, log_meta},
    sync::{Session, lock, rotation, stamp},
};
use hl_account::{LogOwner, Role, build};
use hl_crypto::{Hash, admin::SignedAdmin};
use hl_schema::Id;
use hl_sync::Transport;
use std::{collections::BTreeSet, sync::Mutex};

impl Core {
    /// A member by the beginning of the account ID.
    pub fn find_member(&self, person: &Id, prefix: &str) -> Result<Hash> {
        let prefix = prefix.trim().to_lowercase();
        if prefix.len() < 6 {
            return Err(Error::usage("an account ID needs at least 6 characters"));
        }
        let p = self.m.person(person)?;
        let mut found = p.vault.members.iter().filter(|m| hex::encode(m.account).starts_with(&prefix));
        match (found.next(), found.next()) {
            (Some(m), None) => Ok(m.account),
            (None, _) => Err(Error::NotFound("this member".into())),
            _ => Err(Error::Ambiguous(prefix)),
        }
    }
}

impl Person {
    fn need_owner(&self, me: &Hash) -> Result<()> {
        match self.role(me) {
            Some(Role::Owner) => Ok(()),
            _ => Err(Error::Refused("only an owner can do this")),
        }
    }
}

fn change(
    core: &Mutex<Core>,
    transport: &dyn Transport,
    person: &Id,
    make: impl FnMut(&mut Model, &Person) -> Result<Option<SignedAdmin>>,
) -> Result<()> {
    let stamp = stamp(core);
    Session::new(core, transport, &stamp).change_vault(person, make)
}

/// Adds a member. `account` came from the other person directly, as a QR code or text, not from the server.
pub fn share(core: &Mutex<Core>, transport: &dyn Transport, person: &Id, account: &Hash, role: Role) -> Result<()> {
    let stamp = stamp(core);
    let s = Session::new(core, transport, &stamp);
    // An account that we know already may have a new key.
    s.fetch_account(account)?.map_err(|p| Error::Server(p.to_string()))?;
    s.change_vault(person, |m, p| {
        p.need_owner(&m.me)?;
        match p.role(account) {
            Some(r) if r == role => return Ok(None),
            Some(_) => return Err(Error::Refused("this account is already a member; change the role instead")),
            None => {}
        }
        let other = m.accounts.get(account).ok_or_else(|| Error::NotFound("this account".into()))?;
        let keys = p.keys.as_ref().ok_or(Error::Refused("this record is no longer shared with you"))?;
        let random = m.env.random.as_mut();
        Ok(Some(build::add_member(&p.vault, keys.current()?, other, role, &m.device.sign, random)?))
    })
}

/// Opens the first log of this account in a record that was shared with it.
pub fn accept(core: &Mutex<Core>, transport: &dyn Transport, person: &Id) -> Result<()> {
    let log = lock(core).change(|m, tx| {
        let p = m.person(person)?;
        if let Some(log) = p.log {
            return Ok(log);
        }
        let log = m.env.bytes()?;
        tx.set_meta(&log_meta(person), &log)?;
        m.person_mut(person)?.log = Some(log);
        Ok(log)
    })?;
    change(core, transport, person, |m, p| {
        if p.role(&m.me).is_none() {
            return Err(Error::Refused("this record is no longer shared with you"));
        }
        let missing = !p.vault.logs.contains_key(&log);
        Ok(missing.then(|| build::add_log(&p.vault, log, LogOwner::Account(m.me), &m.device.sign)))
    })
}

pub fn set_role(core: &Mutex<Core>, transport: &dyn Transport, person: &Id, account: &Hash, role: Role) -> Result<()> {
    change(core, transport, person, |m, p| {
        p.need_owner(&m.me)?;
        let now = p.role(account).ok_or_else(|| Error::NotFound("this member".into()))?;
        if now == role {
            return Ok(None);
        }
        if now == Role::Owner && p.vault.owners() == 1 {
            return Err(Error::Refused("a record always needs an owner; make someone else an owner first"));
        }
        Ok(Some(build::set_role(&p.vault, *account, role, &|l| p.last(l), &m.device.sign)))
    })
}

/// Removes a member and changes the key, so that they cannot read anything that is written from now on.
pub fn remove_member(core: &Mutex<Core>, transport: &dyn Transport, person: &Id, account: &Hash) -> Result<()> {
    change(core, transport, person, |m, p| {
        p.need_owner(&m.me)?;
        if *account == m.me {
            return Err(Error::Refused("to go yourself, use leave"));
        }
        if p.role(account).is_none() {
            return Ok(None);
        }
        Ok(Some(rotation(m, p, BTreeSet::from([*account]), BTreeSet::new(), &[])?))
    })
}

/// Disconnects an app and changes the key, so that it cannot read anything that is written from now on.
pub fn revoke_app(core: &Mutex<Core>, transport: &dyn Transport, person: &Id, app: &Hash) -> Result<()> {
    change(core, transport, person, |m, p| {
        if !matches!(p.role(&m.me), Some(Role::Owner | Role::Editor)) {
            return Err(Error::Refused("only an owner or editor can disconnect an app"));
        }
        Ok(p.vault.app(app).map(|_| build::revoke_app(&p.vault, *app, &|l| p.last(l), &m.device.sign)))
    })?;
    // Changes the key, if this is an owner. Otherwise an owner's device does.
    crate::sync(core, transport).map(drop)
}

/// Gives up access. An owner's device changes the key at its next sync.
pub fn leave(core: &Mutex<Core>, transport: &dyn Transport, person: &Id) -> Result<()> {
    change(core, transport, person, |m, p| {
        match p.role(&m.me) {
            None => return Ok(None),
            Some(Role::Owner) if p.vault.owners() == 1 => {
                return Err(Error::Refused("a record always needs an owner; make someone else an owner, or delete it"));
            }
            Some(_) => {}
        }
        Ok(Some(build::leave(&p.vault, m.me, &|l| p.last(l), &m.device.sign)))
    })
}

/// Deletes a record for good: first on the server, with its files and for everybody in it, then here. Only the last
/// owner can do this. A record that was left, or that the server does not have any more, is only taken off this device.
pub fn delete_record(core: &Mutex<Core>, transport: Option<&dyn Transport>, person: &Id) -> Result<()> {
    let on_server = {
        let mut core = lock(core);
        core.refresh()?;
        let m = &core.m;
        match m.vaults.get(person) {
            Some(p) => match p.role(&m.me) {
                Some(Role::Owner) if p.vault.owners() == 1 => m.server.is_some(),
                Some(Role::Owner) => return Err(Error::Refused("this record has another owner; leave it instead")),
                Some(_) => return Err(Error::Refused("only its owner can delete a record; you can leave it")),
                None => false,
            },
            // It does not open, so nobody knows whose it is. The server does.
            None if m.broken.contains_key(person) => m.server.is_some(),
            None => return Err(Error::NotFound("this person".into())),
        }
    };
    if on_server {
        let transport =
            transport.ok_or(Error::Refused("the server has to delete this too, so it needs a connection"))?;
        let stamp = stamp(core);
        match Session::new(core, transport, &stamp).api.delete_vault(person) {
            // Deleted before, perhaps by the first try of this, or it never got there.
            Ok(()) | Err(hl_sync::Error::Refused { status: 404, .. }) => {}
            Err(e) => return Err(e.into()),
        }
    }
    lock(core).change(|m, tx| {
        tx.delete_vault(person)?;
        m.vaults.remove(person);
        m.broken.remove(person);
        m.problems.remove(person);
        Ok(())
    })
}

/// Deletes the account on the server, with every record that nobody else is in. This device still has everything
/// afterwards; clear it next. Records that are shared have to be left or deleted first.
pub fn delete_account(core: &Mutex<Core>, transport: &dyn Transport) -> Result<()> {
    if lock(core).server().is_none() {
        return Ok(());
    }
    let stamp = stamp(core);
    match Session::new(core, transport, &stamp).api.delete_account() {
        Err(e) if e.code() == "leave_first" => {
            Err(Error::Refused("you share a record with others; first leave it, hand it over, or delete it"))
        }
        other => Ok(other?),
    }
}
