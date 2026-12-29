//! Findings of an independent review of sections 9 to 11. Each test states what must hold.
mod kit;
use hl_account::{UnlockerKind, Vault, build};
use hl_core::*;
use hl_crypto::keys;
use hl_server::{Config, Server, memory::Memory, push::*, storage::PushRow};
use hl_sim::Authenticator;
use hl_sync::{Api, Request, Response};
use kit::*;
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(5000);
fn env(l: &Local<Memory>) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let random = Box::new(hl_sim::Rng::new(SEED.fetch_add(1, Relaxed) << 20));
    Env { clock: Box::new(now), random, zone: "UTC".into() }
}
fn table() -> Local<Memory> {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    l.clock.store("2027-01-11T07:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second() as u64, Relaxed);
    l
}
fn phone(l: &Local<Memory>) -> Shared {
    let core = Mutex::new(Core::in_memory(env(l)).unwrap());
    connect(&core, l, "memory", None).unwrap();
    core
}
fn pair(l: &Local<Memory>, old: &Shared) -> Shared {
    let mut e = env(l);
    let x = Pairing::start(&mut e, l).unwrap();
    approve_pairing(old, l, &x.code()).unwrap();
    let c = Mutex::new(x.finish_in_memory(e, l).unwrap().unwrap());
    sync(&c, l).unwrap();
    c
}
fn account(core: &Shared) -> Hash {
    core.lock().unwrap().account_id()
}
fn add(core: &Shared, p: &Id, kind: &str, data: Json) -> String {
    core.lock().unwrap().add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
}
fn person(core: &Shared, name: &str) -> Id {
    parse_id(&core.lock().unwrap().add_person(name, "cli").unwrap().id).unwrap()
}
fn schedule(at: &str, zone: &str) -> Json {
    json!({"rule": {"kind": "daily"}, "times": [{"at": at}], "zone": zone, "follow": "zone"})
}
fn plan(core: &Shared, p: &Id, at: &str) -> (String, String) {
    let medicine = add(core, p, "MedicineDefined", json!({"name": format!("Medicine {at}")}));
    let dose = json!({"amount": "50", "unit": "mg"});
    let data = json!({"medicine": medicine, "dose": dose, "schedule": schedule(at, "UTC"), "start": "2027-01-01"});
    let regimen = add(core, p, "RegimenStarted", data);
    (medicine, regimen)
}
fn alert(core: &Shared, p: &Id, regimen: &str, to: &[Hash]) {
    let a = Alert { grace_minutes: 60, accounts: to.iter().map(hex::encode).collect() };
    core.lock().unwrap().set_alert(p, &parse_id(regimen).unwrap(), Some(a)).unwrap();
}
fn no_alert(core: &Shared, p: &Id, regimen: &str) {
    core.lock().unwrap().set_alert(p, &parse_id(regimen).unwrap(), None).unwrap();
}
/// Tokens that got an alert.
fn alerted(l: &Local<Memory>) -> Vec<String> {
    l.runtime.block_on(l.server.tick());
    let list = std::mem::take(&mut *l.push.0.lock().unwrap());
    list.into_iter().filter(|(_, p)| matches!(p, Push::Timer(_))).map(|(t, _)| t).collect()
}
fn member(l: &Local<Memory>, owner: &Shared, p: &Id, token: &str) -> Shared {
    let new = phone(l);
    share(owner, l, p, &account(&new), Role::Editor).unwrap();
    sync(&new, l).unwrap();
    accept(&new, l, p).unwrap();
    sync(&new, l).unwrap();
    set_push(&new, l, Some(("apns", token))).unwrap();
    new
}
/// It is 07:00. A patient with a dose at 08:00, and a caregiver who has set no alert yet.
struct World {
    l: Local<Memory>,
    patient: Shared,
    ann: Shared,
    p: Id,
    medicine: String,
    regimen: String,
}
fn world() -> World {
    let l = table();
    let patient = phone(&l);
    let p = person(&patient, "Mum");
    let (medicine, regimen) = plan(&patient, &p, "08:00");
    sync(&patient, &l).unwrap();
    let ann = member(&l, &patient, &p, "ann");
    World { l, patient, ann, p, medicine, regimen }
}
impl World {
    fn slot(&self) -> String {
        format!("{}/2027-01-11T08:00", self.regimen)
    }
    fn taken(&self, slot: &str) -> Json {
        json!({"medicine": self.medicine, "amount": "50", "unit": "mg", "slot": slot})
    }
}
/// Calls a function before and after each request; it may refuse to carry it.
struct Hook<'a, F>(&'a Local<Memory>, F);
impl<F: Fn(&Request) -> bool + Send + Sync> Transport for Hook<'_, F> {
    fn send(&self, r: &Request) -> hl_sync::Result<Response> {
        if (self.1)(r) { self.0.send(r) } else { Err(hl_sync::Error::Offline) }
    }
}

// ---- Access

/// A caregiver connects an app and is removed. DECISIONS.md: "Removing a member also revokes the apps this member let
/// in". The app must not get the new keys, nor write.
fn removed_members_app() -> (bool, bool) {
    let l = table();
    let core = phone(&l);
    let p = person(&core, "Mum");
    sync(&core, &l).unwrap();
    let mut eve = Raw::joined(&l, &l.clock);
    share(&core, &l, &p, &eve.account.id, Role::Editor).unwrap();
    eve.open_log(&p);
    let app = keys::unlocker(&Secret::new([7; 32]));
    let app_id = hl_crypto::hash::app_id(&app.sign.public(), &app.kem.public());
    let grant = build::Grant {
        sign_pk: app.sign.public(),
        kem_pk: app.kem.public(),
        collections: BTreeSet::from(["notes".to_owned()]),
        write: true,
        history: true,
    };
    let v = eve.see(&p);
    let (keys_of_eve, signer) = (eve.epochs(&v), eve.keys().sign);
    let entry = build::grant_app(&v, &keys_of_eve, grant, &signer, &mut eve.rng).unwrap();
    eve.append(&p, &v, entry).unwrap();
    sync(&core, &l).unwrap();

    remove_member(&core, &l, &p, &eve.account.id).unwrap();
    add(&core, &p, "NoteAdded", json!({"text": "after the removal"}));
    sync(&core, &l).unwrap();

    let b = core.lock().unwrap().backup().unwrap();
    let logs = b.other_account_logs.iter().chain([&b.account_log]);
    let accounts: BTreeMap<_, _> = logs.map(|l| hl_account::Account::replay(l).unwrap()).map(|a| (a.id, a)).collect();
    let vault = Vault::replay(&b.vault_logs[0], &accounts).unwrap();
    let clock = l.clock.clone();
    let stamp = move || {
        let mut n = [3; 16];
        n[..8].copy_from_slice(&SEED.fetch_add(1, Relaxed).to_be_bytes());
        Ok((clock.load(Relaxed), n))
    };
    let api = Api::new(&l, app_id, keys::unlocker(&Secret::new([7; 32])).sign, &stamp);
    // The honest server hands the entries out, and the app has the key.
    let mut reads = false;
    if let (Ok(page), Ok(opened)) = (api.entries(&p, 0), build::open_app(&vault, &app_id, &app)) {
        for (_, e) in &page.entries {
            let h = hl_crypto::entry::Header::decode(&e.header).unwrap();
            for (_, _, k) in opened.iter().filter(|(epoch, _, k)| *epoch == vault.epoch && keys::key_id(k) == h.key_id)
            {
                let plain = hl_crypto::entry::open_body(&h, e.body.as_ref().unwrap(), k).unwrap();
                reads |= String::from_utf8_lossy(&plain).contains("after the removal");
            }
        }
    }
    let log = build::add_log(&vault, [8; 16], hl_account::LogOwner::App(app_id), &app.sign);
    let cursor = api.entries(&p, 0).map_or(0, |p| p.cursor);
    let writes = api.append_vault(&p, vault.head().seq + 1, cursor, &[log]).is_ok();
    (reads, writes)
}
#[test]
fn an_app_of_a_removed_member_reads_nothing_later() {
    assert!(!removed_members_app().0, "the app of a removed member reads what was written after the removal");
}
#[test]
fn an_app_of_a_removed_member_writes_nothing_later() {
    assert!(!removed_members_app().1, "the app of a removed member opens a new log after the removal");
}

/// DECISIONS.md: "Whoever learns the PRF output alone cannot use the server."
#[test]
fn a_prf_output_without_a_ticket_adds_no_device() {
    let l = table();
    let mut manager = Authenticator::new(1);
    let r = passkey_options(None, &l).unwrap();
    let made = manager.create(&r.options);
    let v: Json = serde_json::from_str(&made).unwrap();
    let output = v.pointer("/clientExtensionResults/prf/results/first").unwrap().as_str().unwrap();
    let prf = Secret::from_slice(&hl_schema::base64url::decode(output).unwrap()).unwrap();
    let passkey = NewPasskey::read(&r, made.into(), None).unwrap().unwrap();
    let victim = Mutex::new(Core::create_with_passkey_in_memory(env(&l), "memory", &passkey).unwrap());
    connect(&victim, &l, "memory", None).unwrap();
    let p = person(&victim, "Mum");
    sync(&victim, &l).unwrap();

    // Someone with the PRF output and the account ID, and an account of their own.
    let mut eve = Raw::joined(&l, &l.clock);
    let mut log = eve.api().account_log(&account(&victim), 0).unwrap();
    let old = hl_account::Account::replay(&log).unwrap();
    let opener = keys::unlocker(&prf);
    let key = build::open_account(&old, &opener).unwrap().current().unwrap().clone();
    let device = keys::unlocker(&Secret::new([9; 32]));
    let new = build::NewUnlocker::of(UnlockerKind::Device, &device);
    log.push(build::add_unlocker(&old, &key, new, &opener.sign, &mut eve.rng).unwrap());
    let clock = l.clock.clone();
    let stamp = move || {
        let mut n = [4; 16];
        n[..8].copy_from_slice(&SEED.fetch_add(1, Relaxed).to_be_bytes());
        Ok((clock.load(Relaxed), n))
    };
    let api = Api::new(&l, old.id, device.sign, &stamp);
    let joined = api.create_account(&log);
    let reads = api.entries(&p, 0).map_or(0, |p| p.entries.len());
    assert!(joined.is_err() && reads == 0, "a device was added without any passkey ceremony and got {reads} entries");
}

/// A stranger who knows the account ID invites it. After that, removing a stolen device never succeeds, and the
/// device goes on opening the record that was not accepted yet.
#[test]
fn a_waiting_invitation_does_not_stop_the_removal_of_a_device() {
    let l = table();
    let core = phone(&l);
    let stolen = Raw::paired(&l, &l.clock, &core);
    let owner = phone(&l);
    let p = person(&owner, "Dad");
    sync(&owner, &l).unwrap();
    share(&owner, &l, &p, &account(&core), Role::Viewer).unwrap();
    sync(&core, &l).unwrap();
    let removed = remove_device(&core, &l, &stolen.keys().sign.public());
    for _ in 0..3 {
        sync(&core, &l).unwrap();
        sync(&owner, &l).unwrap();
    }
    let before = stolen.readable(&owner.lock().unwrap().backup().unwrap());
    add(&owner, &p, "NoteAdded", json!({"text": "later"}));
    sync(&owner, &l).unwrap();
    let after = stolen.readable(&owner.lock().unwrap().backup().unwrap());
    assert!(
        removed.is_ok() && before == after,
        "{:?}; readable {before} -> {after}",
        removed.err().map(|e| e.to_string())
    );
}

/// Section 9.4 and `hl status`, which tells people to run `hl recovery export`.
#[test]
fn a_recovery_file_can_be_made_with_a_server() {
    let l = table();
    let core = phone(&l);
    let d = tempfile::tempdir().unwrap();
    let p = person(&core, "Mum");
    sync(&core, &l).unwrap();
    export_recovery(&core, Some(&l), &d.path().join("recovery")).unwrap();
    let backup = core.lock().unwrap().backup().unwrap();
    let file = RecoveryFile::load(&d.path().join("recovery")).unwrap();
    let key = KeyFile(d.path().join("key"));
    let new = Core::restore(&d.path().join("new"), &key, env(&l), &backup, &file).unwrap().core;
    assert!(new.person_info(&p).is_ok());
}

/// The passkey is in the account log, but the server never registered it. Nobody can sign in with it.
#[test]
fn a_passkey_nobody_can_sign_in_with_is_no_backup() {
    let l = table();
    let core = phone(&l);
    let second = pair(&l, &core);
    let mut manager = Authenticator::new(1);
    let r = passkey_options(Some(&core), &l).unwrap();
    let made = manager.create(&r.options);
    let new = NewPasskey::read(&r, made.into(), None).unwrap().unwrap();
    let cut = Hook(&l, |r: &Request| r.path != "/v1/passkeys");
    assert!(add_passkey(&core, &cut, &new).is_err());
    sync(&second, &l).unwrap();
    let r = sign_in_options(&l).unwrap();
    assert!(Core::sign_in_in_memory(env(&l), &l, &r, manager.get(&r.options).unwrap().into()).is_err());
    assert!(!core.lock().unwrap().is_backed_up().unwrap());
    assert!(!second.lock().unwrap().is_backed_up().unwrap(), "the other device says that all is backed up");
}

/// The answer of `approve` never arrives, and the new device gives up. Its key is lost, and it counts as a device.
#[test]
fn a_device_that_never_joined_is_no_backup() {
    let l = table();
    let core = phone(&l);
    let mut manager = Authenticator::new(1);
    let r = passkey_options(Some(&core), &l).unwrap();
    let made = manager.create(&r.options);
    add_passkey(&core, &l, &NewPasskey::read(&r, made.into(), None).unwrap().unwrap()).unwrap();
    assert!(!core.lock().unwrap().is_backed_up().unwrap());
    let x = Pairing::start(&mut env(&l), &l).unwrap();
    let cut = Hook(&l, |r: &Request| r.method != "PUT");
    assert!(approve_pairing(&core, &cut, &x.code()).is_err());
    l.pass(301);
    drop(x);
    sync(&core, &l).unwrap();
    assert!(!core.lock().unwrap().is_backed_up().unwrap(), "a device that nobody has counts as a backup");
}
/// The reply arrived and only the answer was lost. Trying again says that somebody else used the code.
#[test]
fn approving_again_after_a_lost_answer_is_fine() {
    let l = table();
    let core = phone(&l);
    let x = Pairing::start(&mut env(&l), &l).unwrap();
    struct Lost<'a>(&'a Local<Memory>);
    impl Transport for Lost<'_> {
        fn send(&self, r: &Request) -> hl_sync::Result<Response> {
            let a = self.0.send(r)?;
            if r.method == "PUT" { Err(hl_sync::Error::Offline) } else { Ok(a) }
        }
    }
    assert!(approve_pairing(&core, &Lost(&l), &x.code()).is_err());
    let again = approve_pairing(&core, &l, &x.code());
    assert!(again.is_ok(), "{}", again.unwrap_err());
}
/// The same, and then the invitation is accepted.
#[test]
fn a_rotation_after_an_invitation_was_accepted_ends_the_wait() {
    let l = table();
    let core = phone(&l);
    let stolen = Raw::paired(&l, &l.clock, &core);
    let owner = phone(&l);
    let p = person(&owner, "Dad");
    sync(&owner, &l).unwrap();
    share(&owner, &l, &p, &account(&core), Role::Viewer).unwrap();
    sync(&core, &l).unwrap();
    remove_device(&core, &l, &stolen.keys().sign.public()).unwrap();
    accept(&core, &l, &p).unwrap();
    sync(&core, &l).unwrap();
    sync(&owner, &l).unwrap();
    let before = stolen.readable(&owner.lock().unwrap().backup().unwrap());
    add(&owner, &p, "NoteAdded", json!({"text": "later"}));
    sync(&owner, &l).unwrap();
    assert_eq!(before, stolen.readable(&owner.lock().unwrap().backup().unwrap()));
}

// ---- Alerts

#[test]
fn control_an_alert_comes() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["ann"]);
}

/// Section 11: "After a vault key rotation, the rotating device deletes the vault's timers and creates new ones."
#[test]
fn an_alert_survives_a_rotation_by_someone_else() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    let third = member(&w.l, &w.patient, &w.p, "third");
    remove_member(&w.patient, &w.l, &w.p, &account(&third)).unwrap();
    sync(&w.patient, &w.l).unwrap();
    // Ann's phone is in a pocket. Nothing asks it to sync.
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["ann"]);
}
#[test]
fn an_alert_survives_a_rotation_by_the_device_that_set_it() {
    let w = world();
    let third = member(&w.l, &w.patient, &w.p, "third");
    alert(&w.patient, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.patient, &w.l).unwrap();
    remove_member(&w.patient, &w.l, &w.p, &account(&third)).unwrap();
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["ann"]);
}

#[test]
fn a_caregiver_added_to_an_alert_hears_of_it() {
    let w = world();
    let bob = member(&w.l, &w.patient, &w.p, "bob");
    alert(&w.patient, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.patient, &w.l).unwrap();
    alert(&w.patient, &w.p, &w.regimen, &[account(&w.ann), account(&bob)]);
    sync(&w.patient, &w.l).unwrap();
    w.l.pass(2 * 3600);
    let mut got = alerted(&w.l);
    got.sort();
    assert_eq!(got, ["ann", "bob"]);
}
#[test]
fn a_caregiver_taken_off_an_alert_hears_no_more() {
    let w = world();
    let bob = member(&w.l, &w.patient, &w.p, "bob");
    alert(&w.patient, &w.p, &w.regimen, &[account(&w.ann), account(&bob)]);
    sync(&w.patient, &w.l).unwrap();
    alert(&w.patient, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.patient, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["ann"]);
}
#[test]
fn turning_off_ones_own_alert_leaves_the_others() {
    let w = world();
    let bob = member(&w.l, &w.patient, &w.p, "bob");
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    alert(&bob, &w.p, &w.regimen, &[account(&bob)]);
    sync(&bob, &w.l).unwrap();
    no_alert(&w.ann, &w.p, &w.regimen);
    sync(&w.ann, &w.l).unwrap();
    // Even after Bob's phone synced again.
    sync(&bob, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["bob"]);
}
#[test]
fn a_dose_logged_by_mistake_and_taken_back_is_open_again() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    let id = add(&w.patient, &w.p, "DoseTaken", w.taken(&w.slot()));
    sync(&w.patient, &w.l).unwrap();
    w.patient.lock().unwrap().retract(&w.p, &parse_id(&id).unwrap(), None, "cli").unwrap();
    sync(&w.patient, &w.l).unwrap();
    // Even after the caregiver's phone synced and shows the slot as open.
    sync(&w.ann, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert_eq!(alerted(&w.l), ["ann"]);
}
#[test]
fn a_correction_that_logs_a_slot_stops_its_alert() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    // Logged for tomorrow by mistake, and corrected to today.
    let id = add(&w.patient, &w.p, "DoseTaken", w.taken(&format!("{}/2027-01-12T08:00", w.regimen)));
    let id = parse_id(&id).unwrap();
    w.patient.lock().unwrap().correct(&w.p, &id, &w.taken(&w.slot()), None, "cli").unwrap();
    sync(&w.patient, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert!(alerted(&w.l).is_empty(), "the dose is logged");
}
#[test]
fn an_alert_that_was_turned_off_after_a_lost_connection_stays_off() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    /// The timers are set, and the answer is lost.
    struct Lost<'a>(&'a Local<Memory>);
    impl Transport for Lost<'_> {
        fn send(&self, r: &Request) -> hl_sync::Result<Response> {
            let a = self.0.send(r)?;
            if r.path == "/v1/timers" { Err(hl_sync::Error::Offline) } else { Ok(a) }
        }
    }
    let cut = Lost(&w.l);
    assert!(matches!(sync(&w.ann, &cut), Err(Error::Offline)));
    no_alert(&w.ann, &w.p, &w.regimen);
    sync(&w.ann, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert!(alerted(&w.l).is_empty());
}
/// The caregiver downloads, the patient logs and cancels, the caregiver sets the timer.
#[test]
fn a_dose_logged_while_the_caregiver_syncs_makes_no_alert() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    let done = AtomicBool::new(false);
    let race = Hook(&w.l, |r: &Request| {
        if r.path == "/v1/timers" && !done.swap(true, Relaxed) {
            add(&w.patient, &w.p, "DoseTaken", w.taken(&w.slot()));
            sync(&w.patient, &w.l).unwrap();
        }
        true
    });
    sync(&w.ann, &race).unwrap();
    w.l.pass(2 * 3600);
    assert!(alerted(&w.l).is_empty(), "the dose is logged");
}
/// The patient logs every dose, so nothing wakes the caregiver's phone. On day 15 a dose is not logged.
#[test]
fn alerts_do_not_run_out_silently() {
    let w = world();
    alert(&w.ann, &w.p, &w.regimen, &[account(&w.ann)]);
    sync(&w.ann, &w.l).unwrap();
    for day in 11..=31 {
        w.l.clock
            .store(format!("2027-01-{day}T08:05:00Z").parse::<jiff::Timestamp>().unwrap().as_second() as u64, Relaxed);
        if day < 27 {
            add(&w.patient, &w.p, "DoseTaken", w.taken(&format!("{}/2027-01-{day}T08:00", w.regimen)));
        }
        sync(&w.patient, &w.l).unwrap();
        assert!(day >= 27 || alerted(&w.l).is_empty());
    }
    assert!(!alerted(&w.l).is_empty(), "five days without a log, and no word");
}

struct Flaky(AtomicBool, AtomicU64);
impl Sink for Flaky {
    fn send<'a>(
        &'a self,
        _: &'a PushRow,
        _: Push,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Outcome> + Send + 'a>> {
        Box::pin(async {
            if !self.0.swap(true, Relaxed) {
                return Outcome::Failed;
            }
            self.1.fetch_add(1, Relaxed);
            Outcome::Sent
        })
    }
}
/// Apple answers 503 once.
#[test]
fn a_push_that_failed_is_tried_again() {
    let l = table();
    let sink = Arc::new(Flaky(false.into(), 0.into()));
    let now = l.clock.clone();
    let config = Config {
        clock: Box::new(move || now.load(Relaxed)),
        requests_per_minute: 100_000,
        anonymous_per_minute: 100_000,
        ..Config::default()
    };
    let server = Server::new(Memory::default(), l.blobs.clone(), sink.clone(), config);
    let l = Local { server, ..l };
    let core = phone(&l);
    let p = person(&core, "Mum");
    let (_, regimen) = plan(&core, &p, "08:00");
    alert(&core, &p, &regimen, &[account(&core)]);
    set_push(&core, &l, Some(("apns", "x"))).unwrap();
    sync(&core, &l).unwrap();
    l.pass(2 * 3600);
    for _ in 0..5 {
        l.runtime.block_on(l.server.tick());
        l.pass(60);
    }
    assert_eq!(sink.1.load(Relaxed), 1, "the alert is gone for good");
}

// ---- Reminders

/// Two devices change a plan at the same time, one of them its zone. DECISIONS.md: "During a conflict the slots of
/// every version are shown".
#[test]
fn both_versions_of_a_contradicting_plan_are_reminded_of() {
    let l = table();
    let a = phone(&l);
    let p = person(&a, "Mum");
    let (_, regimen) = plan(&a, &p, "12:00");
    sync(&a, &l).unwrap();
    let b = pair(&l, &a);
    let change =
        |zone: &str| json!({"regimen": regimen, "effective": "2027-01-11", "schedule": schedule("12:00", zone)});
    add(&a, &p, "RegimenChanged", change("Europe/Berlin"));
    add(&b, &p, "RegimenChanged", change("America/New_York"));
    sync(&a, &l).unwrap();
    sync(&b, &l).unwrap();
    sync(&a, &l).unwrap();
    let mut core = a.lock().unwrap();
    assert_eq!(core.person_info(&p).unwrap().conflicts, 1);
    let list = core.reminders(IOS_LIMIT).unwrap().reminders;
    let at: Vec<&str> = list.iter().map(|r| r.instant.as_str()).take(2).collect();
    assert_eq!(at, ["2027-01-11T11:00:00Z", "2027-01-11T17:00:00Z"], "12:00 in Berlin and 12:00 in New York");
}

/// Two entries for tonight are set aside, then the medicine is stopped.
#[test]
fn a_stopped_medicine_is_not_reminded_of() {
    let l = table();
    let a = phone(&l);
    let p = person(&a, "Mum");
    let (medicine, regimen) = plan(&a, &p, "20:00");
    let slot = format!("{regimen}/2027-01-11T20:00");
    let one = add(&a, &p, "DoseTaken", json!({"medicine": medicine, "amount": "50", "unit": "mg", "slot": slot}));
    let two = add(&a, &p, "DoseSkipped", json!({"slot": slot}));
    let both = [parse_id(&one).unwrap(), parse_id(&two).unwrap()];
    let mut core = a.lock().unwrap();
    core.resolve(&p, &both, &[], None, "cli").unwrap();
    let stop = json!({"regimen": regimen, "effective": "2027-01-11"});
    core.add(&p, Draft::from_json("RegimenStopped", &stop, "cli").unwrap()).unwrap();
    let list = core.reminders(IOS_LIMIT).unwrap().reminders;
    assert!(list.is_empty(), "{}", list[0].text);
}
