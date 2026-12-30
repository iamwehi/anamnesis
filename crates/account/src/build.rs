//! Making admin entries and opening the keys they carry. Needs secrets, so the server is built without this.
use crate::{
    Account, AccountSource, App, AppKey, Error, Head, LogOwner, Member, NewLog, Result, Role, Unlocker, UnlockerKind,
    Vault, ensure,
};
use hl_crypto::{
    Hash, Random, Secret,
    admin::SignedAdmin,
    hash::app_id,
    keys::{self, Unlocker as UnlockerKeys},
    seal::{self, Purpose},
    sign::{SignKey, SignPk},
};
use hl_schema::{Id, Value, cbor};
use std::collections::{BTreeMap, BTreeSet};

/// The public half of an unlocker that is being added.
#[derive(Clone)]
pub struct NewUnlocker {
    pub kind: UnlockerKind,
    pub kem_pk: Vec<u8>,
    pub sign_pk: SignPk,
    pub credential_id: Option<Vec<u8>>,
}

impl NewUnlocker {
    pub fn of(kind: UnlockerKind, keys: &UnlockerKeys) -> Self {
        Self { kind, kem_pk: keys.kem.public(), sign_pk: keys.sign.public(), credential_id: None }
    }
    fn sealed(self, label: String, epoch: u32, account_key: &Secret, random: &mut dyn Random) -> Result<Unlocker> {
        let sealed = sealed_to(&self.kem_pk, &Purpose::AccountKey { epoch }, account_key, &|| label.clone(), random)?;
        Ok(Unlocker {
            kind: self.kind,
            label,
            kem_pk: self.kem_pk,
            sign_pk: self.sign_pk,
            sealed_account_key: sealed,
            credential_id: self.credential_id,
        })
    }
}

/// One secret per epoch, from epoch 1 to the current one. A gap is an epoch whose key was never given to us in a
/// form that opens: entries of that epoch cannot be read, and the others still can.
#[derive(Clone, Default)]
pub struct Epochs(Vec<Option<Secret>>);

impl Epochs {
    pub fn get(&self, epoch: u32) -> Option<&Secret> {
        self.0.get((epoch as usize).checked_sub(1)?)?.as_ref()
    }
    pub fn current(&self) -> Result<&Secret> {
        self.0.last().and_then(Option::as_ref).ok_or(Error::Refused("the current key cannot be opened"))
    }
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Secret)> {
        self.0.iter().enumerate().filter_map(|(i, s)| Some((i as u32 + 1, s.as_ref()?)))
    }
    /// The newest key that opens, and its epoch. Older than the current one if a member sealed something useless.
    pub fn newest(&self) -> Result<(u32, &Secret)> {
        let mut found = self.0.iter().enumerate().rev().filter_map(|(i, s)| Some((i as u32 + 1, s.as_ref()?)));
        found.next().ok_or(Error::Refused("no key of this record can be opened"))
    }
    /// The number of the current epoch, whether its key opens or not.
    pub fn epoch(&self) -> u32 {
        self.0.len() as u32
    }
    /// Any member can change the key, and could seal another one to each of the others, so that they cannot read each
    /// other any more. Everyone gets the same chain, though, and it holds the key before. So a key that was sealed to us
    /// counts only if its chain leads back to a key that we already have. Two keys cannot both do that. If we have none
    /// yet, it must at least open its own chain.
    ///
    /// An owner who repairs a record after a useless rotation can only chain the last key that opened, so the chain
    /// may hold the key of an earlier epoch. What each key must be stands in the log, so its epoch is found there. That
    /// also means that one sealed chain cannot give two members two different keys, which the cipher does not prevent.
    ///
    /// In the epochs of an old record that do not say what their key is, it is carried down to where it fits. In between
    /// it stands for keys that nobody has; that does no harm, because every key is found by its hash.
    fn of_vault(vault: &Vault, direct: impl Fn(u32) -> Option<Secret>) -> Self {
        let commit = |key: &Secret| keys::vault_key_commit(key, &vault.id);
        let epochs: BTreeMap<Hash, usize> =
            vault.commits.iter().enumerate().filter_map(|(i, c)| Some(((*c)?, i + 1))).collect();
        let without = |e: usize| vault.commits.get(e - 1).is_none_or(Option::is_none);
        let mut known: Vec<Option<Secret>> = vec![None; vault.chains.len() + 1];
        let mut hashes: BTreeSet<Hash> = BTreeSet::new();
        // Where a walk led nowhere, the next one need not go again.
        let mut nowhere: BTreeSet<(usize, Hash)> = BTreeSet::new();
        for epoch in 1..=known.len() {
            let Some(key) = direct(epoch as u32) else { continue };
            let hash = commit(&key);
            if !without(epoch) && epochs.get(&hash) != Some(&epoch) {
                continue;
            }
            let mut fits = hashes.is_empty();
            let mut walked = vec![(epoch, hash, key)];
            loop {
                let (at, _, newer) = &walked[walked.len() - 1];
                if *at < 2 {
                    break;
                }
                let chain_key = keys::vault_chain_key(newer, &vault.id);
                let older = match keys::open_chain(&chain_key, &vault.id, *at as u32, &vault.chains[at - 2]) {
                    Ok(older) => older,
                    // Not even its own chain: this is not the key of the epoch.
                    Err(_) if *at == epoch => {
                        fits = false;
                        break;
                    }
                    Err(_) if without(*at) => newer.clone(),
                    Err(_) => break,
                };
                let hash = commit(&older);
                if hashes.contains(&hash) {
                    fits = true;
                    break;
                }
                let named = epochs.get(&hash).copied().filter(|e| e < at);
                let Some(below) = named.or_else(|| (1..*at).rev().find(|e| without(*e))) else { break };
                if !fits && nowhere.contains(&(below, hash)) {
                    break;
                }
                walked.push((below, hash, older));
            }
            for (e, hash, key) in walked {
                if fits {
                    known[e - 1].get_or_insert(key);
                    hashes.insert(hash);
                } else {
                    nowhere.insert((e, hash));
                }
            }
        }
        Self(known)
    }
    fn of_account(
        chains: &[Vec<u8>],
        id: &[u8],
        direct: impl Fn(u32) -> Option<Secret>,
        chain_key: impl Fn(&Secret) -> Secret,
    ) -> Self {
        let mut out: Vec<Option<Secret>> = vec![direct(chains.len() as u32 + 1)];
        for (i, sealed) in chains.iter().enumerate().rev() {
            let epoch = i as u32 + 1;
            let newer = out.last().and_then(Option::as_ref);
            let chained = || keys::open_chain(&chain_key(newer?), id, epoch + 1, sealed).ok();
            let key = direct(epoch).or_else(chained).or_else(|| newer.cloned());
            out.push(key);
        }
        out.reverse();
        Self(out)
    }
}

/// Encrypting fails only for a public key that is not one.
fn sealed_to(
    kem_pk: &[u8],
    purpose: &Purpose,
    key: &Secret,
    name: &dyn Fn() -> String,
    random: &mut dyn Random,
) -> Result<Vec<u8>> {
    seal::seal(kem_pk, purpose, key, random).map_err(|e| match e {
        hl_crypto::Error::Malformed => Error::BadKey(name()),
        e => e.into(),
    })
}

fn next(head: Head) -> (u64, Hash) {
    (head.seq + 1, head.hash)
}

// ---- Account

/// A new account. The first unlocker signs; its key and those of the others open the account key.
pub fn create_account(
    unlockers: Vec<NewUnlocker>,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<(SignedAdmin, Secret)> {
    let key = Secret::random(random)?;
    let mut counts = BTreeMap::new();
    let mut sealed = Vec::new();
    for u in unlockers {
        let n = counts.entry(u.kind.as_str()).or_insert(0);
        *n += 1;
        let label = format!("{}-{n}", u.kind.as_str());
        sealed.push(u.sealed(label, 1, &key, random)?.to_value());
    }
    let payload = cbor::map([
        ("epoch", cbor::uint(1)),
        ("kem_pk", cbor::bytes(keys::account_kem(&key).public())),
        ("unlockers", Value::Array(sealed)),
    ]);
    Ok((SignedAdmin::sign(0, [0; 32], "genesis", &payload, signer), key))
}

/// The account keys of every epoch, opened with one unlocker.
pub fn open_account(account: &Account, unlocker: &UnlockerKeys) -> Result<Epochs> {
    let mine =
        account.unlocker(&unlocker.sign.public()).ok_or(Error::Refused("this device is not part of the account"))?;
    let key = seal::open(&unlocker.kem, &Purpose::AccountKey { epoch: account.epoch }, &mine.sealed_account_key)?;
    // Whoever sealed it could have sealed something else.
    ensure(keys::account_kem(&key).public() == account.kem_pk(), "the account key does not match the account")?;
    let direct = |epoch| (epoch == account.epoch).then(|| key.clone());
    Ok(Epochs::of_account(&account.chains, &account.id, direct, keys::account_chain_key))
}

pub fn add_unlocker(
    account: &Account,
    account_key: &Secret,
    new: NewUnlocker,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<SignedAdmin> {
    let label = account.next_label(new.kind);
    let unlocker = new.sealed(label, account.epoch, account_key, random)?;
    let payload = cbor::map([("epoch", cbor::uint(account.epoch.into())), ("unlocker", unlocker.to_value())]);
    let (seq, prev) = next(account.head);
    Ok(SignedAdmin::sign(seq, prev, "add_unlocker", &payload, signer))
}

/// Removes unlockers and gives the rest a new account key. Every vault needs a rotation afterwards.
pub fn rotate_account(
    account: &Account,
    account_key: &Secret,
    remove: &BTreeSet<SignPk>,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<(SignedAdmin, Secret)> {
    let epoch = account.epoch.checked_add(1).ok_or(Error::Refused("too many epochs"))?;
    let new = Secret::random(random)?;
    let mut sealed = Vec::new();
    for u in account.unlockers.iter().filter(|u| !remove.contains(&u.sign_pk)) {
        let key = sealed_to(&u.kem_pk, &Purpose::AccountKey { epoch }, &new, &|| u.label.clone(), random)?;
        sealed.push(cbor::map([("sign_pk", cbor::bytes(u.sign_pk)), ("sealed_account_key", cbor::bytes(key))]));
    }
    let chain = keys::chain(&keys::account_chain_key(&new), &account.id, epoch, account_key, random)?;
    let payload = cbor::map([
        ("epoch", cbor::uint(epoch.into())),
        ("kem_pk", cbor::bytes(keys::account_kem(&new).public())),
        ("chain", cbor::bytes(chain)),
        ("remove", cbor::array(remove.iter().map(cbor::bytes))),
        ("sealed", Value::Array(sealed)),
    ]);
    let (seq, prev) = next(account.head);
    Ok((SignedAdmin::sign(seq, prev, "rotate", &payload, signer), new))
}

// ---- Vault

/// `account_epoch` says which of the account's keys to use; normally the newest.
fn member(
    vault: &Id,
    epoch: u32,
    (account, account_epoch): (&Account, u32),
    role: Role,
    vault_key: &Secret,
    random: &mut dyn Random,
) -> Result<Member> {
    let kem_pk = account.kem_pks.get(account_epoch as usize - 1).ok_or(Error::NeedAccount(account.id))?.clone();
    let name = || account.id[..4].iter().map(|b| format!("{b:02x}")).collect();
    let sealed_vault_key = sealed_to(&kem_pk, &Purpose::VaultKey { vault, epoch }, vault_key, &name, random)?;
    Ok(Member { account: account.id, role, kem_pk, sealed_vault_key, account_epoch })
}

fn app_keys(
    vault: &Id,
    epoch: u32,
    vault_key: &Secret,
    kem_pk: &[u8],
    collections: &BTreeSet<String>,
    random: &mut dyn Random,
) -> Result<Vec<AppKey>> {
    let seal_one = |collection: &String| {
        let key = keys::collection_key(vault_key, vault, collection, epoch);
        let purpose = Purpose::AppKey { vault, epoch, collection };
        let sealed_collection_key = seal::seal(kem_pk, &purpose, &key, random)?;
        Ok(AppKey { epoch, collection: collection.clone(), sealed_collection_key })
    };
    collections.iter().map(seal_one).collect()
}

/// A new vault with one owner and that device's log. The secret is the vault key of epoch 1.
pub fn create_vault(
    vault: Id,
    log: Id,
    owner: &Account,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<(SignedAdmin, Secret)> {
    let key = Secret::random(random)?;
    let new_log = NewLog { log, owner: LogOwner::Account(owner.id), sign_pk: signer.public() };
    let payload = cbor::map([
        ("vault", cbor::bytes(vault)),
        ("epoch", cbor::uint(1)),
        ("members", cbor::array([member(&vault, 1, (owner, owner.epoch), Role::Owner, &key, random)?.to_value()])),
        ("logs", cbor::array([new_log.to_value()])),
        ("commit", cbor::bytes(keys::vault_key_commit(&key, &vault))),
    ]);
    Ok((SignedAdmin::sign(0, [0; 32], "genesis", &payload, signer), key))
}

/// The vault keys of every epoch, opened with the account keys. A key that does not open is a gap, not an error:
/// one member's faulty rotation must not lock the others out of everything. A former member still opens what was
/// written before: those entries are on their devices anyway.
pub fn open_vault(vault: &Vault, account: &Hash, account_keys: &Epochs) -> Result<Epochs> {
    let sealed = vault.sealed.get(account).ok_or(Error::Refused("this account is not a member"))?;
    let direct = |epoch| {
        let s = sealed.get(&epoch)?;
        let kem = keys::account_kem(account_keys.get(s.account_epoch)?);
        seal::open(&kem, &Purpose::VaultKey { vault: &vault.id, epoch }, &s.key).ok()
    };
    Ok(Epochs::of_vault(vault, direct))
}

/// The collection keys an app was given: epoch, collection, key. One that does not open is a gap, as with members.
pub fn open_app(vault: &Vault, app: &Hash, unlocker: &UnlockerKeys) -> Result<Vec<(u32, String, Secret)>> {
    let app = vault.app(app).ok_or(Error::Refused("the app is not connected"))?;
    let open_one = |k: &AppKey| {
        let purpose = Purpose::AppKey { vault: &vault.id, epoch: k.epoch, collection: &k.collection };
        Some((k.epoch, k.collection.clone(), seal::open(&unlocker.kem, &purpose, &k.sealed_collection_key).ok()?))
    };
    Ok(app.keys.iter().filter_map(open_one).collect())
}

fn sign(vault: &Vault, operation: &str, payload: Value, signer: &SignKey) -> SignedAdmin {
    let (seq, prev) = next(vault.head());
    SignedAdmin::sign(seq, prev, operation, &payload, signer)
}

fn closed_value(logs: BTreeSet<Id>, last: &dyn Fn(&Id) -> i64) -> Value {
    Value::Map(logs.into_iter().map(|l| (cbor::bytes(l), Value::Integer(last(&l).into()))).collect())
}

pub fn add_log(vault: &Vault, log: Id, owner: LogOwner, signer: &SignKey) -> SignedAdmin {
    let log = NewLog { log, owner, sign_pk: signer.public() };
    sign(vault, "add_log", cbor::map([("log", log.to_value())]), signer)
}

pub fn add_member(
    vault: &Vault,
    vault_key: &Secret,
    account: &Account,
    role: Role,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<SignedAdmin> {
    let m = member(&vault.id, vault.epoch, (account, account.epoch), role, vault_key, random)?;
    Ok(sign(vault, "add_member", cbor::map([("member", m.to_value())]), signer))
}

/// `last` gives the last accepted `seq` of a log, or [`crate::NONE_ACCEPTED`].
pub fn set_role(vault: &Vault, account: Hash, role: Role, last: &dyn Fn(&Id) -> i64, signer: &SignKey) -> SignedAdmin {
    let logs = vault.open_logs_of(LogOwner::Account(account));
    let payload = cbor::map([
        ("account", cbor::bytes(account)),
        ("role", cbor::text(role.as_str())),
        ("closed", closed_value(logs, last)),
    ]);
    sign(vault, "set_role", payload, signer)
}

pub struct Rotation<'a> {
    pub remove: BTreeSet<Hash>,
    /// Logs to close besides those of removed members and devices.
    pub retire: BTreeSet<Id>,
    pub last: &'a dyn Fn(&Id) -> i64,
    pub accounts: &'a dyn AccountSource,
    /// The account that signs.
    pub me: Hash,
}

pub fn rotate_vault(
    vault: &Vault,
    vault_key: &Secret,
    how: Rotation,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<(SignedAdmin, Secret)> {
    let epoch = vault.epoch.checked_add(1).ok_or(Error::Refused("too many epochs"))?;
    let new = Secret::random(random)?;
    let mut logs = how.retire;
    let mut members = Vec::new();
    let owner = vault.member(&how.me).is_some_and(|m| m.role == Role::Owner);
    for m in &vault.members {
        if how.remove.contains(&m.account) {
            logs.extend(vault.open_logs_of(LogOwner::Account(m.account)));
            continue;
        }
        let account = how.accounts.need(&m.account)?;
        let removed = vault.logs_of_removed_devices(account, account.epoch);
        // Only an owner or the member can close these logs. Until then the member keeps the key they had.
        let account_epoch = if owner || m.account == how.me || removed.is_empty() {
            logs.extend(removed);
            account.epoch
        } else {
            m.account_epoch
        };
        members.push(member(&vault.id, epoch, (account, account_epoch), m.role, &new, random)?);
    }
    let stale = vault.stale_apps(&members, how.accounts)?;
    if vault.member(&how.me).is_some_and(|m| matches!(m.role, Role::Owner | Role::Editor)) {
        logs.extend(stale.iter().flat_map(|a| vault.open_logs_of(LogOwner::App(*a))));
    }
    let mut apps = Vec::new();
    for a in vault.apps.iter().filter(|a| !stale.contains(&a.app_id)) {
        let keys = app_keys(&vault.id, epoch, &new, &a.kem_pk, &a.collections(), random)?;
        apps.push(App { keys, ..a.clone() }.to_value());
    }
    let chain = keys::chain(&keys::vault_chain_key(&new, &vault.id), &vault.id, epoch, vault_key, random)?;
    let payload = cbor::map([
        ("epoch", cbor::uint(epoch.into())),
        ("chain", cbor::bytes(chain)),
        ("members", cbor::array(members.iter().map(Member::to_value))),
        ("apps", Value::Array(apps)),
        ("remove", cbor::array(how.remove.iter().map(cbor::bytes))),
        ("closed", closed_value(logs, how.last)),
        ("commit", cbor::bytes(keys::vault_key_commit(&new, &vault.id))),
    ]);
    Ok((sign(vault, "rotate", payload, signer), new))
}

pub fn leave(vault: &Vault, account: Hash, last: &dyn Fn(&Id) -> i64, signer: &SignKey) -> SignedAdmin {
    let logs = vault.open_logs_of(LogOwner::Account(account));
    let payload = cbor::map([("account", cbor::bytes(account)), ("closed", closed_value(logs, last))]);
    sign(vault, "leave", payload, signer)
}

/// What the user chose for an app.
pub struct Grant {
    pub sign_pk: SignPk,
    pub kem_pk: Vec<u8>,
    pub collections: BTreeSet<String>,
    pub write: bool,
    /// Also the epochs before the current one. "From now on" needs a rotation first.
    pub history: bool,
}

pub fn grant_app(
    vault: &Vault,
    vault_keys: &Epochs,
    grant: Grant,
    signer: &SignKey,
    random: &mut dyn Random,
) -> Result<SignedAdmin> {
    let mut keys = Vec::new();
    for (epoch, key) in vault_keys.iter().filter(|(e, _)| grant.history || *e == vault.epoch) {
        keys.extend(app_keys(&vault.id, epoch, key, &grant.kem_pk, &grant.collections, random)?);
    }
    let app = App {
        app_id: app_id(&grant.sign_pk, &grant.kem_pk),
        sign_pk: grant.sign_pk,
        kem_pk: grant.kem_pk,
        write: grant.write,
        keys,
        granted_by: None,
    };
    Ok(sign(vault, "grant_app", cbor::map([("app", app.to_value())]), signer))
}

pub fn revoke_app(vault: &Vault, app: Hash, last: &dyn Fn(&Id) -> i64, signer: &SignKey) -> SignedAdmin {
    let logs = vault.open_logs_of(LogOwner::App(app));
    let payload = cbor::map([("app_id", cbor::bytes(app)), ("closed", closed_value(logs, last))]);
    sign(vault, "revoke_app", payload, signer)
}
