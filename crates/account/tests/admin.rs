use hl_account::{build::*, *};
use hl_crypto::{Hash, Random, Secret, admin::SignedAdmin, keys};
use hl_schema::{Id, cbor};
use std::collections::{BTreeMap, BTreeSet};

struct Seeded(u64);
impl Random for Seeded {
    fn fill(&mut self, out: &mut [u8]) -> hl_crypto::Result<()> {
        for b in out {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (self.0 >> 40) as u8;
        }
        Ok(())
    }
}

struct Person {
    log: Vec<SignedAdmin>,
    account: Account,
    device: keys::Unlocker,
}

impl Person {
    fn new(seed: u8, r: &mut Seeded) -> Self {
        let device = keys::unlocker(&Secret::new([seed; 32]));
        let (genesis, _) =
            create_account(vec![NewUnlocker::of(UnlockerKind::Device, &device)], &device.sign, r).unwrap();
        let log = vec![genesis];
        Self { account: Account::replay(&log).unwrap(), log, device }
    }
    fn keys(&self) -> Epochs {
        open_account(&self.account, &self.device).unwrap()
    }
    fn push(&mut self, e: SignedAdmin) {
        self.account.apply(&e).unwrap();
        self.log.push(e);
    }
    fn add(&mut self, seed: u8, kind: UnlockerKind, r: &mut Seeded) -> keys::Unlocker {
        let u = keys::unlocker(&Secret::new([seed; 32]));
        let key = self.keys().current().unwrap().clone();
        self.push(add_unlocker(&self.account, &key, NewUnlocker::of(kind, &u), &self.device.sign, r).unwrap());
        u
    }
    fn remove(&mut self, gone: &keys::Unlocker, r: &mut Seeded) {
        let key = self.keys().current().unwrap().clone();
        let remove = BTreeSet::from([gone.sign.public()]);
        self.push(rotate_account(&self.account, &key, &remove, &self.device.sign, r).unwrap().0);
    }
}

const V: Id = [1; 16];
fn last(_: &Id) -> i64 {
    4
}
fn accounts(people: &[&Person]) -> BTreeMap<Hash, Account> {
    people.iter().map(|p| (p.account.id, p.account.clone())).collect()
}
fn vault_of(p: &Person, r: &mut Seeded) -> Vault {
    let (g, _) = create_vault(V, [2; 16], &p.account, &p.device.sign, r).unwrap();
    Vault::replay(&[g], &accounts(&[p])).unwrap()
}
fn vault_keys(v: &Vault, p: &Person) -> Result<Epochs> {
    open_vault(v, &p.account.id, &p.keys())
}
fn rotate(v: &Vault, by: &Person, remove: &[Hash], a: &BTreeMap<Hash, Account>, r: &mut Seeded) -> SignedAdmin {
    let key = vault_keys(v, by).unwrap().current().unwrap().clone();
    let how = Rotation {
        remove: remove.iter().copied().collect(),
        retire: BTreeSet::new(),
        last: &last,
        accounts: a,
        me: by.account.id,
    };
    rotate_vault(v, &key, how, &by.device.sign, r).unwrap().0
}

#[test]
fn unlockers_open_the_account_and_removed_ones_do_not() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    let phone = ann.add(2, UnlockerKind::Device, r);
    let recovery = ann.add(3, UnlockerKind::Recovery, r);
    let first = ann.keys().current().unwrap().expose().to_owned();
    assert_eq!(open_account(&ann.account, &recovery).unwrap().current().unwrap().expose(), &first);
    assert_eq!(ann.account.unlockers[1].label, "device-2");

    ann.remove(&phone, r);
    assert!(open_account(&ann.account, &phone).is_err());
    let keys = open_account(&ann.account, &recovery).unwrap();
    assert_eq!(keys.get(1).unwrap().expose(), &first, "the epoch chain opens the old key");
    assert_ne!(keys.current().unwrap().expose(), &first);
    assert!(Account::replay(&ann.log).unwrap() == ann.account);

    // A removed key can neither sign nor come back.
    let key = keys.current().unwrap();
    let other = keys::unlocker(&Secret::new([9; 32]));
    let new = NewUnlocker::of(UnlockerKind::Device, &other);
    assert!(ann.account.clone().apply(&add_unlocker(&ann.account, key, new, &phone.sign, r).unwrap()).is_err());
    let back = NewUnlocker::of(UnlockerKind::Device, &phone);
    let back = add_unlocker(&ann.account, key, back, &ann.device.sign, r).unwrap();
    assert!(ann.account.clone().apply(&back).is_err());
    assert_eq!(ann.account.next_label(UnlockerKind::Device), "device-3");
}

#[test]
fn unknown_operations_stop_the_program() {
    let r = &mut Seeded(1);
    let ann = Person::new(1, r);
    let vault = vault_of(&ann, r);
    let sign = |seq, prev| SignedAdmin::sign(seq, prev, "remove_everything", &cbor::map::<&str>([]), &ann.device.sign);
    let e = sign(1, ann.account.head.hash);
    assert_eq!(ann.account.clone().apply(&e), Err(Error::NewerVersion));
    let e = sign(1, vault.head().hash);
    assert_eq!(vault.clone().apply(&e, &accounts(&[&ann])), Err(Error::NewerVersion));
}

#[test]
fn logs_cannot_be_reordered_cut_or_mixed() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    ann.add(2, UnlockerKind::Device, r);
    ann.add(3, UnlockerKind::Device, r);
    let l = &ann.log;
    assert!(Account::replay(&[]).is_err());
    assert!(Account::replay(&l[1..]).is_err());
    assert!(Account::replay(&[l[0].clone(), l[2].clone(), l[1].clone()]).is_err());
    assert!(Account::replay(&[l[0].clone(), l[2].clone()]).is_err());
    assert!(Account::replay(&[l[0].clone(), l[0].clone()]).is_err());
}

#[test]
fn members_and_roles() {
    let r = &mut Seeded(1);
    let (ann, bob, eve) = (Person::new(1, r), Person::new(2, r), Person::new(3, r));
    let a = accounts(&[&ann, &bob, &eve]);
    let mut v = vault_of(&ann, r);
    let key = vault_keys(&v, &ann).unwrap().current().unwrap().clone();
    let add_bob = add_member(&v, &key, &bob.account, Role::Editor, &ann.device.sign, r).unwrap();
    v.apply(&add_bob, &a).unwrap();
    assert!(vault_keys(&v, &bob).is_ok() && vault_keys(&v, &eve).is_err());
    let bob_log = add_log(&v, [3; 16], LogOwner::Account(bob.account.id), &bob.device.sign);
    v.apply(&bob_log, &a).unwrap();
    assert_eq!(v.logs[&[3; 16]].rights, Rights::Role(Role::Editor));

    let refused = |v: &Vault, e: &SignedAdmin| assert!(v.clone().apply(e, &a).is_err());
    // An editor cannot add, change or remove members, and strangers can do nothing.
    refused(&v, &add_member(&v, &key, &eve.account, Role::Viewer, &bob.device.sign, r).unwrap());
    refused(&v, &add_member(&v, &key, &eve.account, Role::Owner, &eve.device.sign, r).unwrap());
    refused(&v, &set_role(&v, ann.account.id, Role::Viewer, &last, &bob.device.sign));
    refused(&v, &rotate(&v, &bob, &[ann.account.id], &a, r));
    refused(&v, &add_log(&v, [4; 16], LogOwner::Account(ann.account.id), &bob.device.sign));
    refused(&v, &add_log(&v, [3; 16], LogOwner::Account(bob.account.id), &bob.device.sign));
    // The last owner stays.
    refused(&v, &leave(&v, ann.account.id, &last, &ann.device.sign));
    refused(&v, &set_role(&v, ann.account.id, Role::Editor, &last, &ann.device.sign));
    refused(&v, &leave(&v, ann.account.id, &last, &bob.device.sign));

    // A new role closes the old log.
    v.apply(&set_role(&v, bob.account.id, Role::Viewer, &last, &ann.device.sign), &a).unwrap();
    assert!(v.logs[&[3; 16]].accepts(4) && !v.logs[&[3; 16]].accepts(5));
    v.apply(&add_log(&v, [4; 16], LogOwner::Account(bob.account.id), &bob.device.sign), &a).unwrap();
    assert_eq!(v.logs[&[4; 16]].rights, Rights::Role(Role::Viewer));

    // Any member can change the key as long as nobody is removed.
    let old = v.epoch;
    v.apply(&rotate(&v, &bob, &[], &a, r), &a).unwrap();
    assert_eq!(v.epoch, old + 1);
    // Removed: no new key, but the old ones keep the history readable for the others.
    v.apply(&rotate(&v, &ann, &[bob.account.id], &a, r), &a).unwrap();
    let left = vault_keys(&v, &bob).unwrap();
    assert!(left.current().is_err() && left.get(1).is_some(), "only what was written before");
    assert_eq!(vault_keys(&v, &ann).unwrap().get(1).unwrap().expose(), key.expose());
    assert_eq!(v.logs[&[4; 16]].closed, Some(4));
}

#[test]
fn handover() {
    let r = &mut Seeded(1);
    let (ann, bob) = (Person::new(1, r), Person::new(2, r));
    let a = accounts(&[&ann, &bob]);
    let mut v = vault_of(&ann, r);
    let key = vault_keys(&v, &ann).unwrap().current().unwrap().clone();
    v.apply(&add_member(&v, &key, &bob.account, Role::Owner, &ann.device.sign, r).unwrap(), &a).unwrap();
    v.apply(&leave(&v, ann.account.id, &last, &ann.device.sign), &a).unwrap();
    assert!(v.needs_rotation && v.owners() == 1);
    v.apply(&rotate(&v, &bob, &[], &a, r), &a).unwrap();
    assert!(!v.needs_rotation && vault_keys(&v, &ann).unwrap().current().is_err());
}

#[test]
fn a_removed_device_loses_its_vaults() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    let phone = ann.add(2, UnlockerKind::Device, r);
    let recovery = ann.add(4, UnlockerKind::Recovery, r);
    let mut v = vault_of(&ann, r);
    let a = accounts(&[&ann]);
    let me = LogOwner::Account(ann.account.id);
    v.apply(&add_log(&v, [5; 16], me, &phone.sign), &a).unwrap();
    // Only devices write logs.
    assert!(v.clone().apply(&add_log(&v, [6; 16], me, &recovery.sign), &a).is_err());
    ann.remove(&phone, r);
    let a = accounts(&[&ann]);
    v.apply(&rotate(&v, &ann, &[], &a, r), &a).unwrap();
    assert_eq!(v.logs[&[5; 16]].closed, Some(4));
    assert!(v.logs[&[2; 16]].closed.is_none());
    assert!(v.clone().apply(&add_log(&v, [6; 16], me, &phone.sign), &a).is_err(), "not even with the server's help");
}

#[test]
fn a_rotation_must_be_complete() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    let phone = ann.add(2, UnlockerKind::Device, r);
    let mut v = vault_of(&ann, r);
    let before = accounts(&[&ann]);
    v.apply(&add_log(&v, [5; 16], LogOwner::Account(ann.account.id), &phone.sign), &before).unwrap();
    ann.remove(&phone, r);
    // Built as if the removed phone had no log: its log would stay open.
    let mut forgot = v.clone();
    forgot.logs.remove(&[5; 16]);
    let after = accounts(&[&ann]);
    assert!(v.clone().apply(&rotate(&forgot, &ann, &[], &after, r), &after).is_err());
    // An account log that is too old to know the new key asks for a newer one.
    let entry = rotate(&v, &ann, &[], &after, r);
    assert_eq!(v.clone().apply(&entry, &before), Err(Error::NeedAccount(ann.account.id)));
}

#[test]
fn apps_get_only_their_collections() {
    let r = &mut Seeded(1);
    let ann = Person::new(1, r);
    let a = accounts(&[&ann]);
    let mut v = vault_of(&ann, r);
    let app = keys::unlocker(&Secret::new([7; 32]));
    let grant = |write| Grant {
        sign_pk: app.sign.public(),
        kem_pk: app.kem.public(),
        collections: BTreeSet::from(["care".to_owned()]),
        write,
        history: true,
    };
    let id = hl_crypto::hash::app_id(&app.sign.public(), &app.kem.public());
    let ks = vault_keys(&v, &ann).unwrap();
    let read_only = grant_app(&v, &ks, grant(false), &ann.device.sign, r).unwrap();
    let mut ro = v.clone();
    ro.apply(&read_only, &a).unwrap();
    assert!(ro.clone().apply(&add_log(&ro, [8; 16], LogOwner::App(id), &app.sign), &a).is_err());

    v.apply(&grant_app(&v, &ks, grant(true), &ann.device.sign, r).unwrap(), &a).unwrap();
    v.apply(&add_log(&v, [8; 16], LogOwner::App(id), &app.sign), &a).unwrap();
    v.apply(&rotate(&v, &ann, &[], &a, r), &a).unwrap();
    let opened = open_app(&v, &id, &app).unwrap();
    assert_eq!(opened.iter().map(|k| (k.0, k.1.as_str())).collect::<Vec<_>>(), [(1, "care"), (2, "care")]);
    let expected = keys::collection_key(vault_keys(&v, &ann).unwrap().current().unwrap(), &V, "care", 2);
    assert_eq!(opened[1].2.expose(), expected.expose());

    v.apply(&revoke_app(&v, id, &last, &ann.device.sign), &a).unwrap();
    assert!(v.needs_rotation && v.logs[&[8; 16]].closed == Some(4));
    v.apply(&rotate(&v, &ann, &[], &a, r), &a).unwrap();
    assert!(open_app(&v, &id, &app).is_err());
}

/// Applies an entry and keeps it, so that the whole log can be replayed later.
struct Log(Vec<SignedAdmin>, Vault);
impl Log {
    fn new(p: &Person, r: &mut Seeded) -> Self {
        let (g, _) = create_vault(V, [2; 16], &p.account, &p.device.sign, r).unwrap();
        Self(vec![g.clone()], Vault::replay(&[g], &accounts(&[p])).unwrap())
    }
    fn add(&mut self, e: SignedAdmin, people: &[&Person]) {
        self.1.apply(&e, &accounts(people)).unwrap();
        self.0.push(e);
    }
    fn join(&mut self, by: &Person, new: &Person, role: Role, people: &[&Person], r: &mut Seeded) {
        let key = vault_keys(&self.1, by).unwrap().current().unwrap().clone();
        self.add(add_member(&self.1, &key, &new.account, role, &by.device.sign, r).unwrap(), people);
    }
}
fn app_grant(app: &keys::Unlocker) -> Grant {
    let collections = BTreeSet::from(["care".to_owned()]);
    Grant { sign_pk: app.sign.public(), kem_pk: app.kem.public(), collections, write: true, history: true }
}

#[test]
fn claiming_a_foreign_key_changes_nothing() {
    let r = &mut Seeded(1);
    let (ann, bob, cat) = (Person::new(1, r), Person::new(2, r), Person::new(4, r));
    let mut eve = Person::new(3, r);
    let app = keys::unlocker(&Secret::new([7; 32]));
    let all = [&ann, &eve, &bob, &cat];
    let mut l = Log::new(&ann, r);
    // Eve comes before Bob in the list.
    l.join(&ann, &eve, Role::Viewer, &all, r);
    l.join(&ann, &bob, Role::Owner, &all, r);
    l.join(&bob, &cat, Role::Editor, &all, r);
    l.add(add_log(&l.1, [3; 16], LogOwner::Account(bob.account.id), &bob.device.sign), &all);
    l.add(grant_app(&l.1, &vault_keys(&l.1, &ann).unwrap(), app_grant(&app), &ann.device.sign, r).unwrap(), &all);
    let app_id = hl_crypto::hash::app_id(&app.sign.public(), &app.kem.public());
    l.add(add_log(&l.1, [8; 16], LogOwner::App(app_id), &app.sign), &all);
    l.add(rotate(&l.1, &bob, &[cat.account.id], &accounts(&all), r), &all);

    for key in [app.sign.public(), bob.device.sign.public(), ann.device.sign.public()] {
        let account_key = eve.keys().current().unwrap().clone();
        let new = NewUnlocker {
            kind: UnlockerKind::Device,
            kem_pk: eve.device.kem.public(),
            sign_pk: key,
            credential_id: None,
        };
        eve.push(add_unlocker(&eve.account, &account_key, new, &eve.device.sign, r).unwrap());
    }
    let after = accounts(&[&ann, &eve, &bob, &cat]);
    assert!(Vault::replay(&l.0, &after).unwrap() == l.1);
    // She gains nothing either: her own device still cannot act as an owner.
    let mut v = l.1.clone();
    assert!(v.apply(&set_role(&v, bob.account.id, Role::Viewer, &last, &eve.device.sign), &after).is_err());
}

#[test]
fn a_wrong_chain_is_not_used_and_an_owner_repairs_it() {
    let r = &mut Seeded(1);
    let (ann, bob) = (Person::new(1, r), Person::new(2, r));
    let mut l = Log::new(&ann, r);
    let old = vault_keys(&l.1, &ann).unwrap().current().unwrap().clone();
    l.join(&ann, &bob, Role::Viewer, &[&ann, &bob], r);
    let a = accounts(&[&ann, &bob]);
    let how =
        Rotation { remove: BTreeSet::new(), retire: BTreeSet::new(), last: &last, accounts: &a, me: bob.account.id };
    // Bob puts another key into the chain than the real one.
    let e = rotate_vault(&l.1, &Secret::new([9; 32]), how, &bob.device.sign, r).unwrap().0;
    l.add(e, &[&ann, &bob]);
    // Perhaps he gave everyone a different key. So nobody uses it, and nothing from before is lost.
    for p in [&ann, &bob] {
        let keys = vault_keys(&l.1, p).unwrap();
        assert!(keys.current().is_err() && keys.newest().unwrap().1.expose() == old.expose());
    }
    // An owner repairs it. Whoever joins later gets the same keys.
    let how =
        Rotation { remove: BTreeSet::new(), retire: BTreeSet::new(), last: &last, accounts: &a, me: ann.account.id };
    let e = rotate_vault(&l.1, &old, how, &ann.device.sign, r).unwrap().0;
    l.add(e, &[&ann, &bob]);
    let cat = Person::new(5, r);
    l.join(&ann, &cat, Role::Viewer, &[&ann, &bob, &cat], r);
    let new = vault_keys(&l.1, &ann).unwrap().current().unwrap().clone();
    for p in [&ann, &bob, &cat] {
        let keys = vault_keys(&l.1, p).unwrap();
        assert!(keys.current().unwrap().expose() == new.expose() && keys.get(1).unwrap().expose() == old.expose());
    }
}

#[test]
fn only_an_owner_or_the_member_closes_a_log() {
    let r = &mut Seeded(1);
    let (mut ann, bob) = (Person::new(1, r), Person::new(2, r));
    let phone = ann.add(5, UnlockerKind::Device, r);
    let old = accounts(&[&ann, &bob]);
    let mut l = Log::new(&ann, r);
    l.join(&ann, &bob, Role::Viewer, &[&ann, &bob], r);
    l.add(add_log(&l.1, [5; 16], LogOwner::Account(ann.account.id), &phone.sign), &[&ann, &bob]);
    let key = vault_keys(&l.1, &ann).unwrap().current().unwrap().clone();
    ann.remove(&phone, r);
    let new = accounts(&[&ann, &bob]);
    // A client that ignores the rule and names itself as Ann.
    let how = |me| Rotation {
        remove: BTreeSet::new(),
        retire: BTreeSet::new(),
        last: &|_: &Id| NONE_ACCEPTED,
        accounts: &new,
        me,
    };
    let bad = rotate_vault(&l.1, &key, how(ann.account.id), &bob.device.sign, r).unwrap().0;
    assert!(l.1.clone().apply(&bad, &new).is_err());
    // An honest one leaves Ann's key as it is, and she catches up herself.
    l.add(rotate(&l.1, &bob, &[], &new, r), &[&ann, &bob]);
    assert!(l.1.logs[&[5; 16]].closed.is_none());
    assert_eq!(l.1.member(&ann.account.id).unwrap().account_epoch, 1);
    l.add(rotate(&l.1, &ann, &[], &new, r), &[&ann, &bob]);
    assert_eq!(l.1.logs[&[5; 16]].closed, Some(4));
    assert!(Vault::replay(&l.0, &new).is_ok() && Vault::replay(&l.0, &old).is_err());
    // A closed log can be cut shorter by an owner, and never opened further.
    let logs = |last: i64| {
        let mut p = rotate(&l.1, &ann, &[], &new, &mut Seeded(8)).open().unwrap().payload;
        if let hl_schema::Value::Map(m) = &mut p {
            m.retain(|(k, _)| k.as_text() != Some("closed"));
            let closed = vec![(cbor::bytes([5; 16]), hl_schema::Value::Integer(last.into()))];
            m.push((cbor::text("closed"), hl_schema::Value::Map(closed)));
        }
        SignedAdmin::sign(l.1.head().seq + 1, l.1.head().hash, "rotate", &p, &ann.device.sign)
    };
    assert!(l.1.clone().apply(&logs(2), &new).is_ok() && l.1.clone().apply(&logs(9), &new).is_err());
}

#[test]
fn a_removed_device_stays_removed_when_its_member_returns() {
    let r = &mut Seeded(1);
    let (ann, mut bob) = (Person::new(1, r), Person::new(2, r));
    let phone = bob.add(5, UnlockerKind::Device, r);
    let old_bob = bob.account.clone();
    bob.remove(&phone, r);
    let people = [&ann, &bob];
    let mut l = Log::new(&ann, r);
    l.join(&ann, &bob, Role::Editor, &people, r);
    l.add(rotate(&l.1, &ann, &[bob.account.id], &accounts(&people), r), &people);
    let key = vault_keys(&l.1, &ann).unwrap().current().unwrap().clone();
    let stale = add_member(&l.1, &key, &old_bob, Role::Editor, &ann.device.sign, r).unwrap();
    assert!(l.1.clone().apply(&stale, &accounts(&people)).is_err());
    l.join(&ann, &bob, Role::Editor, &people, r);
}

#[test]
fn an_unknown_device_asks_for_the_newer_account_log() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    let old = accounts(&[&ann]);
    let v = vault_of(&ann, r);
    let phone = ann.add(5, UnlockerKind::Device, r);
    let e = add_log(&v, [5; 16], LogOwner::Account(ann.account.id), &phone.sign);
    assert_eq!(v.clone().apply(&e, &old), Err(Error::NeedAccount(ann.account.id)));
    assert!(v.clone().apply(&e, &accounts(&[&ann])).is_ok());
    let e = rotate(&v, &ann, &[], &accounts(&[&ann]), r);
    let by_phone = SignedAdmin::sign(1, v.head().hash, "rotate", &e.open().unwrap().payload, &phone.sign);
    assert_eq!(v.clone().apply(&by_phone, &old), Err(Error::UnknownSigner));
}

#[test]
fn a_bad_public_key_is_refused() {
    let r = &mut Seeded(1);
    let mut ann = Person::new(1, r);
    let key = ann.keys().current().unwrap().clone();
    let bad = keys::unlocker(&Secret::new([5; 32]));
    let good = NewUnlocker::of(UnlockerKind::Device, &bad);
    let mut p = add_unlocker(&ann.account, &key, good, &ann.device.sign, r).unwrap().open().unwrap().payload;
    if let hl_schema::Value::Map(m) = &mut p {
        let unlocker = m.iter_mut().find(|(k, _)| k.as_text() == Some("unlocker")).unwrap();
        if let hl_schema::Value::Map(u) = &mut unlocker.1 {
            u.iter_mut().find(|(k, _)| k.as_text() == Some("kem_pk")).unwrap().1 = cbor::bytes([255; 1216]);
        }
    }
    let e = SignedAdmin::sign(1, ann.account.head.hash, "add_unlocker", &p, &ann.device.sign);
    assert_eq!(ann.account.apply(&e).err(), Some(Error::Refused("a public key is not one")));
}

#[test]
fn a_long_log_is_replayed_quickly() {
    let r = &mut Seeded(1);
    let ann = Person::new(1, r);
    let a = accounts(&[&ann]);
    let time = |n: u64| {
        let mut l = Log::new(&ann, &mut Seeded(1));
        let mut head = l.1.head();
        for i in 0..n {
            let mut log = [9; 16];
            log[..8].copy_from_slice(&i.to_be_bytes());
            let log = NewLog { log, owner: LogOwner::Account(ann.account.id), sign_pk: ann.device.sign.public() };
            let payload = cbor::map([("log", log.to_value())]);
            let e = SignedAdmin::sign(head.seq + 1, head.hash, "add_log", &payload, &ann.device.sign);
            head = Head { seq: head.seq + 1, hash: e.hash() };
            l.0.push(e);
        }
        let start = std::time::Instant::now();
        Vault::replay(&l.0, &a).unwrap();
        start.elapsed()
    };
    let (short, long) = (time(500), time(4000));
    assert!(long < short * 24, "{short:?} {long:?}: eight times the entries must not take 64 times as long");
}
