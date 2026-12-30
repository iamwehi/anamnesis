//! Section 15, stage 3: what happens on a bad day. Real clients and the real server in one process.
mod kit;
use hl_account::Role;
use hl_core::{
    Core, Env, Error, Id, NewPasskey, PasskeyRequest, Problem, add_passkey, parse_id, passkey_options, sync,
};
use hl_server::memory::Memory;
use hl_sim::{Authenticator, Rng};
use hl_sync::{Request, Response, Transport};
use kit::*;
use serde_json::{Value as Json, json};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(1000);

fn table() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 100_000)
}
fn env(l: &Local<Memory>) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    Env { clock: Box::new(now), random: Box::new(Rng::new(SEED.fetch_add(1, Relaxed) << 20)), zone: "UTC".into() }
}
fn connected(l: &Local<Memory>, core: Core) -> Shared {
    let core = Mutex::new(core);
    hl_core::connect(&core, l, "memory", None).unwrap();
    synced(&core, l);
    core
}
fn synced(core: &Shared, t: &dyn Transport) {
    let r = sync(core, t).unwrap();
    assert!(r.problems.is_empty() && r.failed.is_empty(), "{:?} {:?}", r.problems, r.failed);
}
fn person(core: &Shared, name: &str) -> Id {
    parse_id(&core.lock().unwrap().add_person(name, "cli").unwrap().id).unwrap()
}
fn note(core: &Shared, p: &Id, text: &str) {
    let draft = hl_core::Draft::from_json("NoteAdded", &json!({"text": text}), "cli").unwrap();
    core.lock().unwrap().add(p, draft).unwrap();
}
fn notes(core: &Shared, p: &Id) -> usize {
    core.lock().unwrap().export_events(p).unwrap().iter().filter(|e| e["type"] == "NoteAdded").count()
}
fn account(core: &Shared) -> [u8; 32] {
    core.lock().unwrap().account_id()
}
fn new_passkey(phone: &mut Authenticator, r: &PasskeyRequest, l: &Local<Memory>) -> hl_core::Result<NewPasskey> {
    let made = phone.create(&r.options);
    if let Some(p) = NewPasskey::read(r, made.clone().into(), None)? {
        return Ok(p);
    }
    let again = phone.get(&r.ask_again(&made, &mut env(l)).unwrap()).unwrap();
    Ok(NewPasskey::read(r, made.into(), Some(again.into()))?.unwrap())
}
/// A phone that makes an account with a passkey.
fn phone(l: &Local<Memory>, manager: &mut Authenticator) -> Shared {
    let r = passkey_options(None, l).unwrap();
    let passkey = new_passkey(manager, &r, l).unwrap();
    connected(l, Core::create_with_passkey_in_memory(env(l), "memory", &passkey).unwrap())
}
fn sign_in(l: &Local<Memory>, t: &dyn Transport, manager: &Authenticator) -> hl_core::Result<Shared> {
    let r = hl_core::sign_in_options(t)?;
    let answer = manager.get(&r.options).ok_or(Error::Refused("no passkey"))?;
    Core::sign_in_in_memory(env(l), t, &r, answer.into()).map(Mutex::new)
}
fn device(core: &Shared, label: &str) -> [u8; 32] {
    core.lock().unwrap().find_device(label).unwrap()
}

#[test]
fn lost_phone() {
    // Some password managers give the PRF output only at a login.
    for at_creation in [true, false] {
        let l = table();
        let mut manager = Authenticator::new(1);
        manager.prf.0 = at_creation;
        let old = phone(&l, &mut manager);
        let p = person(&old, "Mum");
        note(&old, &p, "before");
        synced(&old, &l);
        assert!(!old.lock().unwrap().is_backed_up().unwrap());

        let new = sign_in(&l, &l, &manager.clone()).unwrap();
        synced(&new, &l);
        assert_eq!(account(&new), account(&old));
        assert_eq!(notes(&new, &p), 1);
        // The passkey and a second device.
        assert!(new.lock().unwrap().is_backed_up().unwrap());

        hl_core::remove_device(&new, &l, &device(&new, "device-1")).unwrap();
        note(&new, &p, "after");
        synced(&new, &l);
        assert!(sync(&old, &l).is_err());
        assert_eq!(notes(&old, &p), 1);
        assert!(!new.lock().unwrap().is_backed_up().unwrap());
        // The passkey still opens the account after the change of keys.
        let third = sign_in(&l, &l, &manager).unwrap();
        synced(&third, &l);
        assert_eq!(notes(&third, &p), 2);
    }
}

#[test]
fn a_passkey_can_be_added_later_and_removed() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let p = person(&core, "Mum");
    synced(&core, &l);
    let mut one = Authenticator::new(1);
    let add = |manager: &mut Authenticator| {
        let r = passkey_options(Some(&core), &l).unwrap();
        add_passkey(&core, &l, &new_passkey(manager, &r, &l).unwrap()).unwrap();
    };
    add(&mut one);
    // A second one in the same password manager is lost together with the first.
    add(&mut one.clone());
    assert!(!core.lock().unwrap().is_backed_up().unwrap());
    let mut two = Authenticator::new(2);
    add(&mut two);
    assert!(core.lock().unwrap().is_backed_up().unwrap());
    synced(&core, &l);

    hl_core::remove_device(&core, &l, &device(&core, "passkey-1")).unwrap();
    let refused = sign_in(&l, &l, &one).err().unwrap();
    assert!(refused.to_string().contains("sign_in_failed"), "{refused}");
    let other = sign_in(&l, &l, &two).unwrap();
    synced(&other, &l);
    assert!(other.lock().unwrap().person_info(&p).is_ok());
}

#[test]
fn a_password_manager_without_prf_is_refused_before_anything_changes() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let mut manager = Authenticator::new(1);
    manager.prf = (false, false);
    let r = passkey_options(Some(&core), &l).unwrap();
    let refused = new_passkey(&mut manager, &r, &l).err().unwrap();
    assert!(refused.to_string().contains("cannot unlock encrypted data"));
    assert_eq!(core.lock().unwrap().devices().unwrap().len(), 1);
}

#[test]
fn a_passkey_that_the_server_refuses_is_removed_again() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let mut manager = Authenticator::new(1);
    manager.origin = "https://evil.example".into();
    let r = passkey_options(Some(&core), &l).unwrap();
    let new = new_passkey(&mut manager, &r, &l).unwrap();
    let refused = add_passkey(&core, &l, &new).err().unwrap();
    assert!(refused.to_string().contains("passkey_refused"), "{refused}");
    assert_eq!(core.lock().unwrap().devices().unwrap().len(), 1);
    synced(&core, &l);
}

/// Loses the answers to some requests, after the server has acted on them.
struct Forgetful<'a>(&'a Local<Memory>, &'static str);
impl Transport for Forgetful<'_> {
    fn send(&self, r: &Request) -> hl_sync::Result<Response> {
        let answer = self.0.send(r)?;
        if r.path == self.1 && r.method == "POST" { Err(hl_sync::Error::Offline) } else { Ok(answer) }
    }
}

#[test]
fn lost_answers_leave_nothing_half_done() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let p = person(&core, "Mum");
    synced(&core, &l);
    let mut manager = Authenticator::new(1);
    let r = passkey_options(Some(&core), &l).unwrap();
    let new = new_passkey(&mut manager, &r, &l).unwrap();
    let lost = add_passkey(&core, &Forgetful(&l, "/v1/passkeys"), &new);
    assert!(matches!(lost, Err(Error::Offline)));
    synced(&core, &l);
    let other = sign_in(&l, &Forgetful(&l, "/v1/account/log"), &manager).unwrap();
    synced(&other, &l);
    assert!(other.lock().unwrap().person_info(&p).is_ok());
    // The device, the passkey, the new device; nothing twice.
    assert_eq!(other.lock().unwrap().devices().unwrap().len(), 3);
}

/// A server that answers a sign-in with an account it made itself, and knows the keys of.
struct Impostor<'a>(&'a Local<Memory>, Mutex<Option<Vec<u8>>>);
impl Transport for Impostor<'_> {
    fn send(&self, r: &Request) -> hl_sync::Result<Response> {
        use hl_schema::{Read, cbor};
        let mut answer = self.0.send(r)?;
        if r.path == "/v1/signin" {
            let real = cbor::decode(&answer.body).unwrap();
            let first = hl_crypto::admin::SignedAdmin::from_value(&real.need("log").unwrap().as_list().unwrap()[0]);
            let account = hl_account::Account::replay(&[first.unwrap()]).unwrap();
            let theirs = account.unlockers.iter().find(|u| u.credential_id.is_some()).unwrap();
            let mut fake = Raw::new(self.0, &self.0.clock);
            let new = hl_account::build::NewUnlocker {
                kind: theirs.kind,
                kem_pk: theirs.kem_pk.clone(),
                sign_pk: theirs.sign_pk,
                credential_id: theirs.credential_id.clone(),
            };
            let key = hl_account::build::open_account(&fake.account, &fake.keys()).unwrap().current().unwrap().clone();
            let signer = fake.keys().sign;
            fake.log.push(hl_account::build::add_unlocker(&fake.account, &key, new, &signer, &mut fake.rng).unwrap());
            answer.body = cbor::encode(&cbor::map([
                ("account", cbor::bytes(fake.account.id)),
                ("log", cbor::array(fake.log.iter().map(|e| e.to_value()))),
                ("proof", real.need("proof").unwrap().clone()),
                ("ticket", real.need("ticket").unwrap().clone()),
            ]));
            *self.1.lock().unwrap() = Some(fake.account.id.to_vec());
        }
        Ok(answer)
    }
}

#[test]
fn a_server_cannot_answer_with_its_own_account() {
    let l = table();
    let mut manager = Authenticator::new(1);
    phone(&l, &mut manager);
    let evil = Impostor(&l, Mutex::default());
    let refused = sign_in(&l, &evil, &manager).err().unwrap();
    assert!(evil.1.lock().unwrap().is_some());
    assert_eq!(refused.to_string(), Problem::OtherHistory.to_string());
}

/// Remembers what was sent, so that a test can send it again or in another way.
struct Recorder<'a>(&'a Local<Memory>, Mutex<Vec<Request>>);
impl Transport for Recorder<'_> {
    fn send(&self, r: &Request) -> hl_sync::Result<Response> {
        self.1.lock().unwrap().push(r.clone());
        self.0.send(r)
    }
}
fn word(l: &Local<Memory>, path: &str, body: Vec<u8>) -> String {
    let r = l.send(&Request { method: "POST", path: path.into(), signature: None, body }).unwrap();
    if r.status == 200 { "ok".into() } else { String::from_utf8_lossy(&r.body).into_owned() }
}

#[test]
fn sign_ins_and_tickets_work_once_and_no_prf_output_is_sent() {
    let l = table();
    let mut manager = Authenticator::new(1);
    let recorder = Recorder(&l, Mutex::default());
    let r = passkey_options(None, &recorder).unwrap();
    let made = manager.create(&r.options);
    let output = |text: &str| {
        let v: Json = serde_json::from_str(text).unwrap();
        v.pointer("/clientExtensionResults/prf/results/first").unwrap().as_str().unwrap().to_owned()
    };
    let secret = output(&made);
    let passkey = NewPasskey::read(&r, made.into(), None).unwrap().unwrap();
    let core = Mutex::new(Core::create_with_passkey_in_memory(env(&l), "memory", &passkey).unwrap());
    hl_core::connect(&core, &recorder, "memory", None).unwrap();
    synced(&core, &recorder);
    let r = hl_core::sign_in_options(&recorder).unwrap();
    let answer = manager.get(&r.options).unwrap();
    assert_eq!(output(&answer), secret);
    Core::sign_in_in_memory(env(&l), &recorder, &r, answer.clone().into()).unwrap();

    let sent = recorder.1.into_inner().unwrap();
    assert!(sent.iter().all(|r| !String::from_utf8_lossy(&r.body).contains(&secret)));
    let signin = sent.iter().find(|r| r.path == "/v1/signin").unwrap();
    assert!(word(&l, "/v1/signin", signin.body.clone()).contains("ceremony_expired"));
    let bad = json!({"ceremony": r.ceremony, "credential": serde_json::from_str::<Json>(&answer).unwrap()});
    assert!(word(&l, "/v1/signin", bad.to_string().into()).contains("prf_output_sent"));

    // The key of the passkey alone, without a ticket or with one that was used.
    let append = sent.iter().rev().find(|r| r.path == "/v1/account/log").unwrap();
    let key = {
        let bytes = hl_schema::base64url::decode(&secret).unwrap();
        hl_crypto::keys::unlocker(&hl_crypto::Secret::from_slice(&bytes).unwrap())
    };
    let clock = l.clock.clone();
    let nonce = AtomicU64::new(77);
    let stamp = move || {
        let mut n = [9; 16];
        n[..8].copy_from_slice(&nonce.fetch_add(1, Relaxed).to_be_bytes());
        Ok((clock.load(Relaxed), n))
    };
    let api = hl_sync::Api::new(&l, account(&core), key.sign, &stamp);
    let again = api.sign("POST", "/v1/account/log".into(), append.body.clone()).unwrap();
    assert_eq!(l.send(&again).unwrap().status, 401);
    assert_eq!(why(api.vaults()), (401, "ticket".into()));
    assert_eq!(why(api.delete_account()), (401, "ticket".into()));
}

#[test]
fn a_sign_in_expires() {
    let l = table();
    let mut manager = Authenticator::new(1);
    phone(&l, &mut manager);
    let r = hl_core::sign_in_options(&l).unwrap();
    let answer = manager.get(&r.options).unwrap();
    l.pass(301);
    let late = Core::sign_in_in_memory(env(&l), &l, &r, answer.into()).err().unwrap();
    assert!(late.to_string().contains("ceremony_expired"), "{late}");
}

#[test]
fn removed_device_reads_nothing_new_even_with_the_servers_help() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let p = person(&core, "Mum");
    let stolen = Raw::paired(&l, &l.clock, &core);
    note(&core, &p, "before");
    synced(&core, &l);
    let before = core.lock().unwrap().backup().unwrap();
    assert_eq!(stolen.readable(&before), before.entries.len());

    hl_core::remove_device(&core, &l, &stolen.keys().sign.public()).unwrap();
    note(&core, &p, "after");
    // A record that did not exist yet is out of reach, too.
    let q = person(&core, "Dad");
    note(&core, &q, "new");
    synced(&core, &l);
    let after = core.lock().unwrap().backup().unwrap();
    assert!(after.entries.len() >= before.entries.len() + 3);
    assert_eq!(stolen.readable(&after), before.entries.len());
    assert_eq!(why(stolen.api().vaults()).0, 401);
    // Nor can it bring itself back.
    assert_eq!(why(stolen.api().create_account(&after.account_log)).0, 401);
}

#[test]
fn removed_caregiver_reads_nothing_new_even_with_the_servers_help() {
    let l = table();
    let core = connected(&l, Core::in_memory(env(&l)).unwrap());
    let p = person(&core, "Mum");
    note(&core, &p, "before");
    let mut caregiver = Raw::joined(&l, &l.clock);
    hl_core::share(&core, &l, &p, &caregiver.account.id, Role::Editor).unwrap();
    let log = caregiver.open_log(&p);
    let (_, e) = caregiver.seal(&p, log, &[], "NoteAdded", json!({"text": "from the caregiver"}));
    caregiver.send(&p, std::slice::from_ref(&e)).unwrap();
    synced(&core, &l);
    let before = core.lock().unwrap().backup().unwrap();
    assert_eq!(caregiver.readable(&before), before.entries.len());

    hl_core::remove_member(&core, &l, &p, &caregiver.account.id).unwrap();
    note(&core, &p, "after");
    synced(&core, &l);
    let after = core.lock().unwrap().backup().unwrap();
    assert_eq!(after.entries.len(), before.entries.len() + 1);
    assert_eq!(caregiver.readable(&after), before.entries.len());
    // What the caregiver wrote stays, and nothing can be added.
    assert_eq!(notes(&core, &p), 3);
    assert_eq!(why(caregiver.api().entries(&p, 0)), (404, "not_found".into()));
    assert_eq!(why(caregiver.api().add_entries(&p, 0, &[e])).0, 404);
}

#[test]
fn handover_and_last_owner() {
    let l = table();
    let parent = connected(&l, Core::in_memory(env(&l)).unwrap());
    let child = connected(&l, Core::in_memory(env(&l)).unwrap());
    let p = person(&parent, "Kim");
    note(&parent, &p, "childhood");
    synced(&parent, &l);

    hl_core::share(&parent, &l, &p, &account(&child), Role::Viewer).unwrap();
    synced(&child, &l);
    hl_core::accept(&child, &l, &p).unwrap();
    // The only owner cannot leave others without one.
    assert!(hl_core::leave(&parent, &l, &p).is_err());
    synced(&parent, &l);
    assert_eq!(parent.lock().unwrap().person_info(&p).unwrap().role, Some("owner"));

    hl_core::set_role(&parent, &l, &p, &account(&child), Role::Owner).unwrap();
    hl_core::leave(&parent, &l, &p).unwrap();
    synced(&child, &l);
    assert_eq!(child.lock().unwrap().person_info(&p).unwrap().role, Some("owner"));
    note(&child, &p, "my own life");
    synced(&child, &l);
    // The parent keeps what was there and gets nothing new.
    synced(&parent, &l);
    assert_eq!((notes(&parent, &p), notes(&child, &p)), (1, 2));
}

#[test]
fn a_record_is_deleted_for_good() {
    let l = table();
    let (mut anns, mut bens) = (Authenticator::new(1), Authenticator::new(2));
    let (ann, ben) = (phone(&l, &mut anns), phone(&l, &mut bens));
    let tablet = sign_in(&l, &l, &anns).unwrap();
    let (mum, dad) = (person(&ann, "Mum"), person(&ann, "Dad"));
    note(&ann, &mum, "one");
    note(&ann, &dad, "two");
    synced(&ann, &l);
    for (p, role) in [(&mum, Role::Editor), (&dad, Role::Owner)] {
        hl_core::share(&ann, &l, p, &account(&ben), role).unwrap();
        synced(&ben, &l);
        hl_core::accept(&ben, &l, p).unwrap();
        synced(&ben, &l);
        synced(&ann, &l);
    }
    synced(&tablet, &l);
    // Not by a member, not past another owner, not without the server.
    assert!(matches!(hl_core::delete_record(&ben, Some(&l), &mum), Err(Error::Refused(_))));
    assert!(matches!(hl_core::delete_record(&ann, Some(&l), &dad), Err(Error::Refused(_))));
    assert!(matches!(hl_core::delete_record(&ann, None, &mum), Err(Error::Refused(_))));
    assert_eq!(notes(&ann, &mum), 1);
    hl_core::delete_record(&ann, Some(&l), &mum).unwrap();
    synced(&ann, &l);
    assert!(ann.lock().unwrap().person_info(&mum).is_err());
    assert_eq!(notes(&ann, &dad), 1);
    // Another device of the same person hears of it, brings nothing back, and can take it off as well.
    let r = sync(&tablet, &l).unwrap();
    assert!(r.problems.iter().any(|(_, p)| *p == Problem::NotAvailable), "{:?}", r.problems);
    hl_core::delete_record(&tablet, Some(&l), &mum).unwrap();
    synced(&tablet, &l);
    assert!(hl_core::delete_record(&tablet, Some(&l), &mum).is_err());
}

#[test]
fn an_account_is_deleted_for_good() {
    let l = table();
    let (mut anns, mut bens) = (Authenticator::new(1), Authenticator::new(2));
    let (ann, ben) = (phone(&l, &mut anns), phone(&l, &mut bens));
    let mum = person(&ann, "Mum");
    note(&ann, &mum, "one");
    synced(&ann, &l);
    hl_core::share(&ann, &l, &mum, &account(&ben), Role::Editor).unwrap();
    synced(&ben, &l);
    hl_core::accept(&ben, &l, &mum).unwrap();
    synced(&ben, &l);
    synced(&ann, &l);
    assert!(matches!(hl_core::delete_account(&ann, &l), Err(Error::Refused(_))), "Ben would lose it");
    hl_core::delete_record(&ann, Some(&l), &mum).unwrap();
    hl_core::delete_account(&ann, &l).unwrap();
    assert!(sync(&ann, &l).is_err() && sign_in(&l, &l, &anns).is_err());
}

/// Section 9.4: a backup opens with the recovery file or with an unlocker that the account has.
#[test]
fn a_passkey_opens_a_backup() {
    let l = table();
    let (mut anns, mut bens) = (Authenticator::new(1), Authenticator::new(2));
    let (ann, _ben) = (phone(&l, &mut anns), phone(&l, &mut bens));
    let mum = person(&ann, "Mum");
    note(&ann, &mum, "one");
    synced(&ann, &l);
    let backup = ann.lock().unwrap().backup().unwrap();
    note(&ann, &mum, "two");
    synced(&ann, &l);

    // Without the server only the backup opens.
    let alone = hl_core::passkey_for_backup("localhost", &mut env(&l)).unwrap();
    let request = hl_core::sign_in_options(&l).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let restore = |n: &str, manager: &Authenticator, options: &str| {
        let answer = manager.get(options).unwrap();
        let opener = hl_core::opener_from_passkey(&backup, answer.clone().into())?;
        let key = hl_core::KeyFile(dir.path().join(format!("{n}.key")));
        Ok::<_, Error>((Core::restore(&dir.path().join(n), &key, env(&l), &backup, &opener)?, answer))
    };
    assert!(restore("ben", &bens, &alone).is_err(), "the passkey of somebody else");
    assert!(!restore("offline", &anns, &alone).unwrap().0.damaged);
    let (new, answer) = restore("ann", &anns, &request.options).unwrap();
    assert!(!new.damaged);
    let new = Mutex::new(new.core);
    assert_eq!(notes(&new, &mum), 1);
    hl_core::connect_with_passkey(&new, &l, "memory", &request, answer.into()).unwrap();
    synced(&new, &l);
    assert_eq!(notes(&new, &mum), 2);
}
