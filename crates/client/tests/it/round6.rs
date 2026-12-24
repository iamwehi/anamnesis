//! The findings of the fourth security review, and attacks on their fixes. See docs/round-6.md.
use crate::round5::{false_copies, put_back, save, write};
use crate::stolen::account_key;
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

async fn delete_as(thief: &Rogue, record: &str) -> Value {
    let tombstone = crypto::sign_tombstone(&thief.account, "general", record, &thief.principal, &thief.secret);
    thief.call("POST", "/tombstones", Some(serde_json::to_value(&tombstone).unwrap())).await
}
fn late(d: &Device) -> Vec<LateEntry> {
    d.late_entries().unwrap()
}
fn late_names(d: &Device) -> Vec<String> {
    let mut all: Vec<_> = late(d).iter().map(|l| name_of(&l.entry).to_owned()).collect();
    all.sort();
    all
}
/// Signs everyone else out after the server was put back, as the app does it.
async fn end_all(a: &Device) {
    assert_restored(sign_in(a).await);
    a.check_sign_out_everywhere_else().await.unwrap();
    a.sign_out_everywhere_else().await.unwrap();
    let status = a.sync().await.unwrap();
    assert_eq!((status.waiting, a.phase()), (0, Phase::Open), "{status:?}");
}
const NONE: [&str; 0] = [];

// ---- signing everyone else out works from every state (d1) ----

/// Small and repeatable.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}
const COLLECTIONS: [&str; 3] = ["general", "sensitive", "wearable_raw"];
fn stand_in(collection: &str, version: usize) -> [u8; 32] {
    Sha256::digest(format!("anamnesis/client/v1/lost/{collection}/{version}")).into()
}
/// One change of the account as only a holder of the account key can sign it. Returns whether the server took it.
async fn change_state(server: &TestServer, stolen: &Device, dice: &mut Dice) -> bool {
    let thief = Rogue::new(server, stolen).await;
    let key = account_key(stolen);
    let state = &thief.state;
    let mut manifest: Manifest = serde_json::from_str(&state.manifest.manifest).unwrap();
    (manifest.epoch, manifest.previous) = (manifest.epoch + 1, Some(crypto::manifest_hash(&state.manifest)));
    if dice.chance(5) {
        manifest.epoch += 7;
    }
    let mut certs: Vec<PrincipalCert> = state.certs.iter().map(|c| serde_json::from_str(&c.cert).unwrap()).collect();
    let ended: Vec<String> = state.revocations.iter().map(|r| serde_json::from_str::<Revocation>(&r.revocation).unwrap().principal).collect();
    let (mut new_certs, mut revocations, mut wrapped_keys) = (vec![], vec![], vec![]);
    let mut given: BTreeMap<(String, usize), [u8; 32]> = BTreeMap::new();
    if dice.chance(75) {
        for name in COLLECTIONS {
            for _ in 0..dice.below(3) {
                let version = manifest.keys[name].len() + 1;
                let fresh = || crypto::CollectionKey::generate();
                let named = match dice.below(8) {
                    0 => crypto::CollectionKey::from_bytes(stand_in(name, version + 1)),
                    1 => crypto::CollectionKey::from_bytes(stand_in(name, version)),
                    2 => crypto::CollectionKey::from_bytes([7; 32]),
                    3 => crypto::CollectionKey::from_bytes([0; 32]),
                    _ => fresh(),
                };
                let id = match dice.below(12) {
                    // The number of a key that is there already, in this or another collection, or none.
                    0 => manifest.keys[COLLECTIONS[dice.below(3)]].first().cloned().flatten(),
                    1 => None,
                    _ => Some(named.key_id()),
                };
                manifest.keys.get_mut(name).unwrap().push(id);
                let handed_out = if dice.chance(50) { named } else { fresh() };
                given.insert((name.into(), version), handed_out.to_bytes());
            }
        }
    }
    if dice.chance(30) {
        let secret = crypto::PrincipalSecret::generate();
        let agent = dice.chance(50);
        let access = if agent { Access::ReadAndPropose } else { Access::Full };
        let grants: Vec<_> = COLLECTIONS.iter().filter(|_| !agent || dice.chance(60)).map(|c| Grant { collection: (*c).into(), access }).collect();
        let cert = PrincipalCert {
            account: thief.account.clone(),
            principal: id(),
            kind: if agent { PrincipalKind::Agent } else { PrincipalKind::Device },
            name: if agent { "Odd".into() } else { String::new() },
            sign_public: secret.sign_public(),
            kem_public: secret.kem_public(),
            grants,
            issued_at: if dice.chance(50) { 0 } else { i64::MAX },
            expires_at: None,
        };
        if !agent {
            wrapped_keys.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, "account", &[3; 32]).unwrap());
        }
        // It gets old keys, too: other ones than are listed.
        for (name, ids) in &manifest.keys {
            for version in 1..=ids.len() {
                let purpose = format!("collection:{name}:{version}");
                if !given.contains_key(&(name.clone(), version)) && cert.grants.iter().any(|g| g.collection == *name) {
                    wrapped_keys.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &[4; 32]).unwrap());
                }
            }
        }
        new_certs.push(key.sign_cert(&cert));
        certs.push(cert);
    }
    if dice.chance(30)
        && let Some(gone) = certs.iter().find(|c| c.kind == PrincipalKind::Agent && !ended.contains(&c.principal))
    {
        let log = thief.log().await;
        let (seq, hash) = if dice.chance(70) { log.last().map_or((0, EMPTY.to_owned()), |e| (e.seq, e.hash.clone())) } else { (0, EMPTY.to_owned()) };
        let end = Revocation { account: thief.account.clone(), principal: gone.principal.clone(), revoked_at: -5, log_seq: seq, log_hash: hash };
        revocations.push(key.sign_revocation(&end));
    }
    let gone: Vec<String> = revocations.iter().map(|r| serde_json::from_str::<Revocation>(&r.revocation).unwrap().principal).collect();
    for ((name, version), bytes) in &given {
        let purpose = format!("collection:{name}:{version}");
        let copy = if dice.chance(50) { *bytes } else { [9; 32] };
        wrapped_keys.push(key.wrap_collection_key(&thief.account, &purpose, &copy).unwrap());
        for c in certs.iter().filter(|c| c.grants.iter().any(|g| g.collection == *name) && !ended.contains(&c.principal) && !gone.contains(&c.principal)) {
            wrapped_keys.push(key.wrap_key(&thief.account, &c.principal, &c.kem_public, &purpose, bytes).unwrap());
        }
    }
    manifest.certs = crypto::cert_hashes(&state.certs.iter().cloned().chain(new_certs.clone()).collect::<Vec<_>>());
    manifest.revocations = crypto::revocation_hashes(&state.revocations.iter().cloned().chain(revocations.clone()).collect::<Vec<_>>());
    let update = AccountUpdate { certs: new_certs, revocations, wrapped_keys, manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    if answer["account"] == json!(thief.account) {
        return true;
    }
    println!("refused: {}", answer["code"]);
    false
}
/// Something odd in the log, the files or the account copies.
async fn make_a_mess(server: &TestServer, stolen: &Device, dice: &mut Dice, records: &[Record]) {
    let thief = Rogue::new(server, stolen).await;
    let manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    let name = COLLECTIONS[dice.below(3)];
    let version = u32::try_from(1 + dice.below(manifest.keys[name].len() + 2)).unwrap();
    match dice.below(5) {
        0 | 1 => {
            let on = &records[dice.below(records.len())];
            let previous = (name == "general" && dice.chance(30)).then_some(on);
            let record = thief.record(Draft { collection: serde_json::from_value(json!(name)).unwrap(), ..condition("Odd") }, previous, RecordState::Confirmed);
            let header = crypto::VersionHeader { key_version: version, ..thief.header(&record) };
            thief.push(&thief.seal_as(header, &record, seen_nothing())).await;
        }
        2 => {
            thief.call("PUT", &format!("/blobs/{}?collection={name}&record={}&key_version={version}", id(), id()), Some(json!("junk"))).await;
        }
        3 => {
            let false_one = account_key(stolen).wrap_collection_key(&thief.account, &format!("collection:{name}:{version}"), &[5; 32]).unwrap();
            thief.call("POST", "/account/key-copies", Some(json!({ "wrapped_keys": [false_one] }))).await;
        }
        _ => {
            delete_as(&thief, &id()).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn everyone_can_be_signed_out_from_every_state() {
    let number = |name: &str, other: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(other);
    let (from, count) = (number("FROM_SEED", 0), number("SEEDS", 10));
    let mut taken = 0;
    for seed in from..from + count {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let stolen = join(&server, &a).await;
        connect(&server, &a, "Agent", &GENERAL).await;
        let records = [a.create(condition("One")).unwrap(), a.create(condition("Two")).unwrap()];
        a.create(sensitive("Three")).unwrap();
        attach(&a, "Scan", b"scan");
        a.sync().await.unwrap();
        // Several rounds: what one sign-out leaves behind is the old state of the next.
        let (mut phone, mut stolen) = (a, stolen);
        for round in 0..2 {
            if dice.chance(50) {
                no_repair(&phone);
            }
            for _ in 0..6 {
                if change_state(&server, &stolen, &mut dice).await {
                    taken += 1;
                }
                make_a_mess(&server, &stolen, &mut dice, &records).await;
                if dice.chance(40) {
                    println!("{:?}", phone.sync().await.map(|s| s.problem));
                }
            }
            phone.proxy.honest();
            let mine = names(&phone);
            let new = dice.chance(40);
            let by = if new { phone_of(&server, &phone).await } else { phone };
            let signed_in = sign_in(&by).await;
            let lost = by.check_sign_out_everywhere_else().await.unwrap_or_else(|e| panic!("seed {seed}, round {round}, new {new}: {e:?}, sign-in {signed_in:?}"));
            by.sign_out_everywhere_else().await.unwrap_or_else(|e| panic!("seed {seed}, round {round}, new {new}: {e:?}, sign-in {signed_in:?}"));
            by.sync().await.unwrap_or_else(|e| panic!("seed {seed}, round {round}, new {new}: {e:?}"));
            let state = Rogue::new(&server, &by).await.state;
            assert!(!state.wrapped_keys.iter().any(|w| w.principal == stolen.id()), "seed {seed}");
            assert!(stolen.sync().await.is_err());
            let next = join(&server, &by).await;
            assert_eq!(names(&next), names(&by), "seed {seed}, round {round}, new {new}");
            if !new && mine.iter().any(|n| n == "Three") {
                assert!(names(&next).iter().any(|n| n == "Three"), "seed {seed}, round {round}; {lost:?}");
            }
            // The thief may have changed them while it had access, but they are all there.
            for record in &records {
                let history = next.history(&record.envelope.id).unwrap();
                assert_eq!(name_of(&history[0]), name_of(record), "seed {seed}, round {round}, new {new}; {lost:?}");
                assert!(next.get(&record.envelope.id).unwrap().is_some());
            }
            (phone, stolen) = (by, next);
        }
    }
    println!("{taken} changes were taken");
    assert!(taken >= 3 * count, "{taken}");
}

/// The one from the review. A stand-in that everybody could compute was used twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_could_be_guessed_stops_nothing() {
    for collection in COLLECTIONS {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let stolen = join(&server, &a).await;
        a.create(condition("Before")).unwrap();
        a.sync().await.unwrap();
        let key = account_key(&stolen);
        for (version, listed, given) in [(2, stand_in(collection, 3), stand_in(collection, 3)), (3, [7; 32], [8; 32])] {
            let thief = Rogue::new(&server, &stolen).await;
            let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
            (manifest.epoch, manifest.previous) = (manifest.epoch + 1, Some(crypto::manifest_hash(&thief.state.manifest)));
            manifest.keys.get_mut(collection).unwrap().push(Some(crypto::CollectionKey::from_bytes(listed).key_id()));
            let purpose = format!("collection:{collection}:{version}");
            let certs = thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap());
            let mut wrapped_keys: Vec<_> = certs.map(|c| key.wrap_key(&thief.account, &c.principal, &c.kem_public, &purpose, &given).unwrap()).collect();
            wrapped_keys.push(key.wrap_collection_key(&thief.account, &purpose, &given).unwrap());
            let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys, manifest: key.sign_manifest_v1(&manifest) };
            let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
            assert_eq!(answer["account"], json!(thief.account), "{answer}");
            let _ = a.sync().await;
        }
        sign_out_others(&a).await;
        let state = Rogue::new(&server, &a).await.state;
        let keys = serde_json::from_str::<Manifest>(&state.manifest.manifest).unwrap().keys;
        assert_eq!(keys[collection].iter().map(Option::is_some).collect::<Vec<_>>(), [true, true, false, true], "the lost one is named as lost");
        assert!(!state.wrapped_keys.iter().any(|w| w.purpose == format!("collection:{collection}:3")));
        assert!(stolen.sync().await.is_err());
        assert_eq!(names_on_new_phone(&server, &a).await, ["Before"]);
    }
}

// ---- files that only older versions name (a1) ----

fn with_files(scan: &Record, files: Vec<FileRef>) -> Draft {
    let Body::Document { value } = scan.body.clone() else { panic!() };
    let value = Document { files, ..value };
    Draft { collection: Collection::General, source: scan.envelope.source.clone(), documents: vec![], note: None, body: Body::Document { value } }
}
fn files_of(scan: &Record) -> Vec<FileRef> {
    let Body::Document { value } = scan.body.clone() else { panic!() };
    value.files
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_decides_about_files_of_older_versions() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    let other = attach(&a, "Other", b"other");
    a.sync().await.unwrap();
    assert_eq!(a.older_files().await.unwrap(), []);
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    let ids: Vec<String> = (0..20).map(|_| id()).collect();
    let mut all = files_of(&scan);
    all.extend(ids.iter().map(|i| FileRef { blob_id: i.clone(), ..files_of(&scan)[0].clone() }));
    // It also names a file of another document.
    all.extend(files_of(&other));
    let second = thief.record(with_files(&scan, all), Some(&scan), RecordState::Confirmed);
    let third = thief.record(with_files(&scan, files_of(&scan)), Some(&second), RecordState::Confirmed);
    for r in [&second, &third] {
        assert_eq!(thief.push(&thief.seal(r, seen_nothing())).await["status"], "accepted");
    }
    for i in &ids {
        assert_eq!(thief.call("PUT", &format!("/blobs/{i}?collection=general&record={}&key_version=1", id()), Some(json!("x".repeat(1000)))).await, Value::Null);
    }
    for _ in 0..2 {
        // Without an answer they stay.
        sign_out_others(&a).await;
        assert_eq!(on_server(&server, &a).await.len(), 22);
        let old = a.older_files().await.unwrap();
        assert_eq!((old.len(), &old[0].document, old[0].title.as_deref(), old[0].files), (1, &scan.envelope.id, Some("Scan"), 20));
        assert!(old[0].bytes >= 20_000, "{}", old[0].bytes);
    }
    a.delete_older_files(&scan.envelope.id).await.unwrap();
    assert_eq!(a.older_files().await.unwrap(), []);
    let mut left = on_server(&server, &a).await;
    left.sort();
    let mut expected = vec![blob_of(&scan), blob_of(&other)];
    expected.sort();
    assert_eq!(left, expected);
    let fresh = join(&server, &a).await;
    for phone in [&a, &fresh] {
        phone.sync().await.unwrap();
        assert_eq!(phone.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
        assert_eq!(phone.document_file(&other.envelope.id, 0).await.unwrap(), b"other");
    }
    assert_eq!(on_server(&server, &a).await.len(), 2, "no phone brings them back");
}

/// A phone that still has such a file does not bring it back, and shows the document as it is now.
#[tokio::test(flavor = "multi_thread")]
async fn deleted_older_files_stay_deleted() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let (scan, better, third) = (attach(&a, "Scan", b"blurred"), attach(&a, "Better", b"sharp"), attach(&a, "Third", b"third"));
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    b.document_file(&scan.envelope.id, 0).await.unwrap();
    for old in [&scan, &third] {
        a.update(&old.envelope.id, &old.envelope.version_id, with_files(old, files_of(&better))).unwrap();
    }
    a.sync().await.unwrap();
    a.delete_older_files(&scan.envelope.id).await.unwrap();
    assert_eq!(a.older_files().await.unwrap().iter().map(|o| &o.document).collect::<Vec<_>>(), [&third.envelope.id], "only of the one that was asked for");
    a.delete_older_files(&third.envelope.id).await.unwrap();
    assert_eq!(on_server(&server, &a).await, [blob_of(&better)]);
    sign_out_others(&a).await;
    sign_in(&b).await.unwrap();
    let status = b.sync().await.unwrap();
    assert_eq!((status.waiting, status.problem), (0, None));
    assert_eq!(on_server(&server, &a).await, [blob_of(&better)]);
    assert_eq!(b.document_file(&scan.envelope.id, 0).await.unwrap(), b"sharp");
}

/// Files of a proposal that waits, or of a version that the user still has to choose, are not offered for deletion.
#[tokio::test(flavor = "multi_thread")]
async fn undecided_files_are_not_old() {
    for proposed in [true, false] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let b = join(&server, &a).await;
        let scan = attach(&a, "Scan", b"scan");
        a.sync().await.unwrap();
        b.sync().await.unwrap();
        let page = FileRef { blob_id: id(), ..files_of(&scan)[0].clone() };
        let by_b = Rogue::new(&server, &b).await;
        by_b.call("PUT", &format!("/blobs/{}?collection=general&record={}&key_version=1", page.blob_id, scan.envelope.id), Some(json!("page"))).await;
        let with_page = with_files(&scan, vec![page.clone()]);
        if proposed {
            let waits = by_b.record(with_page, Some(&scan), RecordState::Proposed);
            assert_eq!(by_b.push(&by_b.seal(&waits, seen_nothing())).await["status"], "accepted");
        } else {
            a.update(&scan.envelope.id, &scan.envelope.version_id, with_page).unwrap();
            let theirs = Draft { note: Some("Other note".into()), ..with_files(&scan, files_of(&scan)) };
            b.update(&scan.envelope.id, &scan.envelope.version_id, theirs).unwrap();
            b.sync().await.unwrap();
        }
        let status = a.sync().await.unwrap();
        assert_eq!((status.conflicts, a.proposals().unwrap().len()), if proposed { (0, 1) } else { (1, 0) });
        assert!(on_server(&server, &a).await.contains(&page.blob_id));
        assert_eq!(a.older_files().await.unwrap(), []);
    }
}

/// The thief was faster with the name of a file that still waits. The user hears of it, and the file stays here.
#[tokio::test(flavor = "multi_thread")]
async fn another_file_under_the_same_name() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let scan = attach(&a, "Scan", b"scan");
    a.proxy.refuse(&format!("PUT /blobs/{}", blob_of(&scan)), 507, json!({ "code": "storage_full", "message": "" }), 1);
    a.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let path = format!("/blobs/{}?collection=general&record={}&key_version=1", blob_of(&scan), scan.envelope.id);
    assert_eq!(thief.call("PUT", &path, Some(json!("junk"))).await, Value::Null);
    for _ in 0..2 {
        let status = a.sync().await.unwrap();
        println!("{status:?}");
        assert!(status.problem.unwrap().contains("another file of that name"));
        assert_eq!(status.waiting, 1);
    }
    assert_eq!(a.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
}

/// Two pages were one document. The version that names both files breaks a rule, so only the first one is seen.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_version_keeps_its_file() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let page = FileRef { blob_id: id(), ..files_of(&scan)[0].clone() };
    let mut refused = thief.record(with_files(&scan, vec![page.clone()]), Some(&scan), RecordState::Confirmed);
    // The date of the first entry must not change.
    refused.envelope.first_recorded_at += 1;
    assert_eq!(thief.push(&thief.seal(&refused, seen_nothing())).await["status"], "accepted");
    thief.call("PUT", &format!("/blobs/{}?collection=general&record={}&key_version=1", page.blob_id, scan.envelope.id), Some(json!("page"))).await;
    a.sync().await.unwrap();
    assert_eq!(a.problems().unwrap().len(), 1, "{:?}", a.problems());
    sign_out_others(&a).await;
    assert!(on_server(&server, &a).await.contains(&page.blob_id));
    let old = a.older_files().await.unwrap();
    assert_eq!((old.len(), old[0].files), (1, 1));
}

// ---- a restored server (b1 to b4) ----

/// The thief deletes a record after the restore, or writes one under the same name. It comes back under its own ID.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_comes_back_under_its_own_id() {
    for again in [false, true] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let stolen = join(&server, &a).await;
        let old = a.create(condition("Penicillin allergy")).unwrap().envelope;
        let scan = attach(&a, "Scan", b"scan");
        a.create(condition("Other")).unwrap();
        a.sync().await.unwrap();
        save(&server).await;
        let thief = Rogue::new(&server, &stolen).await;
        sign_out_others(&a).await;
        put_back(&server).await;
        for id in [&old.id, &scan.envelope.id] {
            assert!(delete_as(&thief, id).await["seq"].is_number());
        }
        write(&thief, "Nothing").await;
        assert!(a.sync().await.is_err());
        end_all(&a).await;
        if again {
            // What came back is an ordinary record, and a deletion before the last position counts for good.
            sign_out_others(&a).await;
        }
        let fresh = join(&server, &a).await;
        for phone in [&a, &fresh] {
            assert_eq!(names(phone), ["Other", "Penicillin allergy"]);
            assert_eq!(name_of(&phone.get(&old.id).unwrap().unwrap()), "Penicillin allergy");
            assert_eq!(phone.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
            assert_eq!(late_names(phone), ["Nothing"]);
            assert_eq!(phone.problems().unwrap().len(), 1, "only the late entry: {:?}", phone.problems());
        }
        // It can be deleted for good, and stays deleted.
        fresh.delete_forever(&old.id).await.unwrap();
        a.sync().await.unwrap();
        assert_eq!(names(&a), ["Other"]);
        sign_out_others(&a).await;
        assert_eq!(names_on_new_phone(&server, &a).await, ["Other"]);
    }
}

/// The server alone, with an old state and any log that it can show. What this phone has checked stays, also when its
/// author is a phone that no longer exists.
#[tokio::test(flavor = "multi_thread")]
async fn a_short_log_takes_nothing_away() {
    // Back to before everything, to the middle, and with a lie about the log on top.
    for (stage, lies) in [(0, false), (1, false), (2, false), (2, true)] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let earlier = join(&server, &a).await;
        if stage == 0 {
            save(&server).await;
        }
        let wrong = a.create(condition("Entered by mistake")).unwrap().envelope;
        a.sync().await.unwrap();
        earlier.create(condition("Written on the old phone")).unwrap();
        earlier.sync().await.unwrap();
        if stage == 1 {
            save(&server).await;
        }
        earlier.mark_error(&wrong.id, &wrong.version_id).unwrap();
        earlier.sync().await.unwrap();
        a.sync().await.unwrap();
        if stage == 2 {
            save(&server).await;
        }
        earlier.sign_out(false).await.unwrap();
        a.sync().await.unwrap();
        put_back(&server).await;
        assert!(a.sync().await.is_err());
        if lies {
            a.proxy.lie(|route, value| {
                if route == "GET /versions" {
                    value["entries"] = json!([]);
                }
            });
            assert_restored(sign_in(&a).await);
            assert!(a.sign_out_everywhere_else().await.is_err());
            a.proxy.honest();
        }
        end_all(&a).await;
        let fresh = join(&server, &a).await;
        for phone in [&a, &fresh] {
            assert_eq!(names(phone), ["Written on the old phone"], "stage {stage}, lies {lies}");
            assert_eq!(late_names(phone), NONE);
            assert_eq!(phone.problems().unwrap(), [], "stage {stage}, lies {lies}");
        }
    }
}

/// Who wrote it and when is there to see. The user keeps one of them, and drops another.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_entry_says_what_it_is() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let first = a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    agent.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    b.update(&first.envelope.id, &first.envelope.version_id, condition("Before, changed")).unwrap();
    let two = b.create(condition("Second")).unwrap().envelope;
    b.update(&two.id, &two.version_id, condition("Second, changed")).unwrap();
    let scan = attach(&b, "Scan", b"scan");
    b.create(condition("Unwanted")).unwrap();
    b.sync().await.unwrap();
    agent.sync().await.unwrap();
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    let writer = b.id();
    // B is lost now: the list is the only way back.
    drop(b);
    end_all(&a).await;
    let fresh = join(&server, &a).await;
    for phone in [&a, &fresh] {
        assert_eq!((names(phone), phone.list(RecordKind::Document).unwrap().len(), phone.proposals().unwrap().len()), (vec!["Before".to_owned()], 0, 0));
        let all = late(phone);
        assert_eq!(all.len(), 5, "{all:?}");
        assert!(all.iter().all(|l| l.at.is_some()));
        for l in &all {
            let from_agent = matches!(&l.entry.body, Body::Condition { .. }) && name_of(&l.entry) == "Idea";
            assert_eq!(l.agent_name.as_deref(), from_agent.then_some("Helper"));
            assert_eq!(l.entry.envelope.recorded_by == writer, !from_agent);
            assert_eq!(l.current.as_ref().map(name_of), (l.entry.envelope.id == first.envelope.id).then_some("Before"));
        }
        let version = all.iter().find(|l| l.entry.envelope.id == scan.envelope.id).unwrap().entry.envelope.version_id.clone();
        assert_eq!(phone.late_entry_file(&version, 0).await.unwrap(), b"scan", "it can be opened before the decision");
    }
    let find = |phone: &Device, id: &str| late(phone).into_iter().find(|l| l.entry.envelope.id == id).unwrap().entry.envelope.version_id;
    for id in [&first.envelope.id, &two.id, &scan.envelope.id] {
        let version = find(&a, id);
        assert_eq!(a.keep_late_entry(&version).unwrap().envelope.recorded_by, a.id());
        assert!(matches!(a.keep_late_entry(&version), Err(ClientError::Conflict)), "once");
    }
    a.sync().await.unwrap();
    let unwanted = late(&a).into_iter().find(|l| name_of(&l.entry) == "Unwanted").unwrap().entry.envelope;
    a.discard_late_entry(&unwanted.version_id).await.unwrap();
    fresh.sync().await.unwrap();
    let next = join(&server, &a).await;
    for phone in [&a, &fresh, &next] {
        assert_eq!(names(phone), ["Before, changed", "Second, changed"]);
        assert_eq!(late_names(phone), ["Idea"]);
        assert_eq!(phone.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
    }
    // They stay as decided at the next sign-out.
    sign_out_others(&a).await;
    let next = join(&server, &a).await;
    assert_eq!((names(&next), late_names(&next)), (vec!["Before, changed".to_owned(), "Second, changed".to_owned()], vec!["Idea".to_owned()]));
}

/// What another late entry names has to be kept first.
#[tokio::test(flavor = "multi_thread")]
async fn late_entries_that_need_each_other() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let reason = b.create(condition("Reason")).unwrap().envelope;
    let treated = b.create(course(Some(&reason.id))).unwrap().envelope;
    b.sync().await.unwrap();
    end_all(&a).await;
    assert_eq!(late(&a).len(), 2);
    assert!(matches!(a.keep_late_entry(&treated.version_id), Err(ClientError::NotAllowed(_))));
    a.keep_late_entry(&reason.version_id).unwrap();
    a.keep_late_entry(&treated.version_id).unwrap();
    a.sync().await.unwrap();
    let fresh = join(&server, &a).await;
    assert!(fresh.get(&treated.id).unwrap().is_some());
    assert_eq!((late(&fresh).len(), fresh.problems().unwrap().len()), (0, 0));
}

/// Dropping a late change of a record that counts leaves the record as it is, on all phones.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_change_is_dropped() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let first = a.create(condition("Old")).unwrap();
    let wrong = a.create(condition("Wrong")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    let changed = thief.record(condition("Changed"), Some(&first), RecordState::Confirmed);
    let marked = thief.record(condition("Wrong"), Some(&wrong), RecordState::EnteredInError);
    for r in [&changed, &marked] {
        assert_eq!(thief.push(&thief.seal(r, seen_nothing())).await["status"], "accepted");
    }
    end_all(&a).await;
    assert_eq!((names(&a), late(&a).len()), (vec!["Old".to_owned(), "Wrong".to_owned()], 2));
    a.discard_late_entry(&changed.envelope.version_id).await.unwrap();
    // Taking something back can be right.
    a.keep_late_entry(&marked.envelope.version_id).unwrap();
    a.sync().await.unwrap();
    let fresh = join(&server, &a).await;
    for phone in [&a, &fresh] {
        assert_eq!((names(phone), late(phone).len()), (vec!["Old".to_owned()], 0));
    }
}

/// A thief wrote over what the user's other phone had made after the restore. Dropping the thief's version does not take
/// the real one with it.
#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_thiefs_version_keeps_the_real_one() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    let known = a.create(condition("Known")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let mut real = Vec::new();
    for name in ["Kept", "Dropped", "Back in time", "Back during the decision"] {
        real.push(b.create(condition(name)).unwrap());
    }
    real.push(b.update(&known.envelope.id, &known.envelope.version_id, condition("Known, changed")).unwrap());
    b.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let mut over = Vec::new();
    for r in &real {
        let mut last = r.clone();
        // Two of them, one after the other.
        for name in ["Junk 1", "Junk 2"] {
            last = thief.record(condition(name), Some(&last), RecordState::Confirmed);
            assert_eq!(thief.push(&thief.seal(&last, seen_nothing())).await["status"], "accepted");
            over.push(last.envelope.version_id.clone());
        }
    }
    end_all(&a).await;
    assert_eq!(late_names(&a), ["Junk 2"; 5]);
    let drop_junk = async |n: usize| {
        for version in [&over[2 * n + 1], &over[2 * n]] {
            a.discard_late_entry(version).await.unwrap();
            assert!(matches!(a.discard_late_entry(version).await, Err(ClientError::Conflict)), "once");
        }
    };
    for n in [0, 1, 4] {
        drop_junk(n).await;
    }
    assert_eq!(late_names(&a), ["Dropped", "Junk 2", "Junk 2", "Kept", "Known, changed"]);
    let problems = a.problems().unwrap();
    assert!(!problems.iter().any(|p| [0, 1, 2, 3, 8, 9].iter().any(|n| over[*n] == p.version_id)), "{problems:?}");
    a.keep_late_entry(&real[0].envelope.version_id).unwrap();
    a.discard_late_entry(&real[1].envelope.version_id).await.unwrap();
    a.discard_late_entry(&real[4].envelope.version_id).await.unwrap();
    a.sync().await.unwrap();
    let fresh = join(&server, &a).await;
    for phone in [&a, &fresh] {
        assert_eq!((names(phone), late_names(phone)), (vec!["Kept".to_owned(), "Known".to_owned()], vec!["Junk 2".to_owned(); 2]));
        assert!(phone.history(&real[1].envelope.id).unwrap().is_empty(), "deleted for good");
    }

    // The thief's are dropped, and the real one waits when the phone that wrote it is back.
    drop_junk(2).await;
    assert_eq!(late_names(&a), ["Back in time", "Junk 2"]);
    sign_in(&b).await.unwrap();
    b.sync().await.unwrap();
    // This phone does not know that yet, and the user drops everything it shows.
    a.discard_late_entry(&real[2].envelope.version_id).await.unwrap();
    assert_eq!(late_names(&a), NONE, "the real ones count now");
    assert!(matches!(a.discard_late_entry(&over[7]).await, Err(ClientError::Conflict)));
    for d in [&b, &a, &b, &fresh] {
        d.sync().await.unwrap();
    }
    for phone in [&a, &b, &fresh, &join(&server, &a).await] {
        for n in [0, 2, 3] {
            assert_eq!(phone.get(&real[n].envelope.id).unwrap().map(|r| name_of(&r).to_owned()), Some(name_of(&real[n]).to_owned()));
        }
        assert_eq!(late_names(phone), NONE);
        assert!(!names(phone).iter().any(|n| n.starts_with("Junk")));
    }
}

/// The other phone is back before the user has decided anything, and before this phone knows of it.
#[tokio::test(flavor = "multi_thread")]
async fn dropping_after_the_other_phone_is_back() {
    for this_phone_knows in [false, true] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
        save(&server).await;
        sign_out_others(&a).await;
        put_back(&server).await;
        b.sync().await.unwrap();
        let real = b.create(condition("Penicillin allergy")).unwrap();
        b.sync().await.unwrap();
        let thief = Rogue::new(&server, &stolen).await;
        let over = thief.record(condition("Junk"), Some(&real), RecordState::Confirmed);
        assert_eq!(thief.push(&thief.seal(&over, seen_nothing())).await["status"], "accepted");
        end_all(&a).await;
        sign_in(&b).await.unwrap();
        b.sync().await.unwrap();
        if this_phone_knows {
            a.sync().await.unwrap();
            assert!(matches!(a.discard_late_entry(&over.envelope.version_id).await, Err(ClientError::Conflict)));
        } else {
            a.discard_late_entry(&over.envelope.version_id).await.unwrap();
            assert_eq!(late_names(&a), ["Penicillin allergy"]);
            a.discard_late_entry(&real.envelope.version_id).await.unwrap();
        }
        for d in [&b, &a, &b] {
            d.sync().await.unwrap();
        }
        for phone in [&a, &b, &join(&server, &a).await] {
            assert_eq!((names(phone), late_names(phone)), (vec!["Penicillin allergy".to_owned()], vec![]));
        }
    }
}

/// A late version of a document shows its own pages, and the document that counts shows the right ones.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_version_has_its_own_pages() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let scan = attach(&a, "Scan", b"real");
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let false_one = attach(&stolen, "Other", b"false");
    stolen.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let changed = thief.record(with_files(&scan, files_of(&false_one)), Some(&scan), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&changed, seen_nothing())).await["status"], "accepted");
    end_all(&a).await;
    for phone in [&a, &join(&server, &a).await] {
        assert_eq!(phone.older_files().await.unwrap(), [], "the user still has to decide");
        assert_eq!(phone.late_entry_file(&changed.envelope.version_id, 0).await.unwrap(), b"false");
        assert_eq!(phone.document_file(&scan.envelope.id, 0).await.unwrap(), b"real");
        assert!(matches!(phone.late_entry_file(&scan.envelope.version_id, 0).await, Err(ClientError::Conflict)));
    }
}

/// What breaks a rule, cannot be read, or takes back something that is not there is not offered.
#[tokio::test(flavor = "multi_thread")]
async fn what_nobody_can_keep_is_not_offered() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let first = a.create(condition("Old")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    let scan = Body::Document { value: serde_json::from_value(json!({ "title": "Changed", "kind": "letter", "files": [] })).unwrap() };
    let other_type = thief.record(Draft { body: scan, ..condition("") }, Some(&first), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&other_type, seen_nothing())).await["status"], "accepted");
    let new = write(&thief, "New").await;
    let back = thief.record(condition("New"), Some(&new), RecordState::EnteredInError);
    assert_eq!(thief.push(&thief.seal(&back, seen_nothing())).await["status"], "accepted");
    let idea = thief.record(condition("Idea"), None, RecordState::Proposed);
    let no = thief.record(condition("Idea"), Some(&idea), RecordState::Rejected);
    for r in [&idea, &no] {
        assert_eq!(thief.push(&thief.seal(r, seen_nothing())).await["status"], "accepted");
    }
    thief.keys.clear();
    write(&thief, "Junk").await;
    end_all(&a).await;
    for phone in [&a, &join(&server, &a).await] {
        assert_eq!((names(phone), late(phone).len(), phone.proposals().unwrap().len()), (vec!["Old".to_owned()], 0, 0));
        // Nothing is dropped without a word.
        let problems = phone.problems().unwrap();
        assert_eq!(problems.len(), 6, "{problems:?}");
        let junk = problems.iter().find(|p| phone.history(&p.record).unwrap().is_empty()).unwrap();
        assert!(matches!(phone.update(&junk.record, &junk.version_id, condition("x")), Err(ClientError::NotAllowed(_))));
    }
}

/// An honest phone went on after the restore and obeyed the thief. When it signs in again, its own entries and its own
/// deletion count, and the thief's do not.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_obeyed_the_thief() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    let [erased, dropped] = ["Erased by the thief", "Deleted on B"].map(|n| a.create(condition(n)).unwrap().envelope.id);
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    let known = a.create(condition("Deleted on A")).unwrap().envelope.id;
    a.sync().await.unwrap();
    a.delete_forever(&known).await.unwrap();
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    assert!(delete_as(&thief, &erased).await["seq"].is_number());
    write(&thief, "From the thief").await;
    b.sync().await.unwrap();
    b.delete_forever(&dropped).await.unwrap();
    b.create(condition("By B")).unwrap();
    let mine = b.create(condition("By B, erased")).unwrap().envelope.id;
    let hidden = write(&thief, "Erased again").await.envelope.id;
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["By B", "By B, erased", "Erased again", "From the thief"]);
    // B does not hear of this until everyone is signed out.
    for id in [&mine, &hidden] {
        assert!(delete_as(&thief, id).await["seq"].is_number());
    }

    end_all(&a).await;
    assert_eq!(names(&a), ["Deleted on B", "Erased by the thief"]);
    assert_eq!(late_names(&a), ["By B", "From the thief"]);
    assert!(b.sync().await.is_err());
    sign_in(&b).await.unwrap();
    for phone in [&b, &a, &b] {
        assert_eq!(phone.sync().await.unwrap().waiting, 0);
    }
    for phone in [&a, &b, &join(&server, &a).await] {
        assert_eq!(names(phone), ["By B", "By B, erased", "Erased by the thief"]);
        assert_eq!(phone.problems().unwrap().len(), 1, "only the late entry: {:?}", phone.problems());
        assert_eq!(late_names(phone), ["From the thief"]);
    }
}

/// What was deleted before the restore stays deleted, also when the server shows it again.
#[tokio::test(flavor = "multi_thread")]
async fn deleted_before_stays_deleted() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let [one, two, _] = ["By A", "By B", "Stays"].map(|n| a.create(condition(n)).unwrap().envelope.id);
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    // One deletion is in the backup, the others are not.
    a.delete_forever(&one).await.unwrap();
    save(&server).await;
    b.sync().await.unwrap();
    b.delete_forever(&two).await.unwrap();
    a.sync().await.unwrap();
    put_back(&server).await;
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    sign_in(&b).await.unwrap();
    for phone in [&b, &a, &b, &join(&server, &a).await] {
        phone.sync().await.unwrap();
        assert_eq!(names(phone), ["Stays"]);
        assert_eq!(phone.problems().unwrap(), []);
    }
}

/// The thief deletes after the restore what the user had deleted before it. That does not undo the user's deletion, and a
/// phone that never heard of it does not bring the record back.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_deletion_does_not_undo_a_real_one() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, c, stolen) = (join(&server, &a).await, join(&server, &a).await, join(&server, &a).await);
    let [by_a, by_b, by_both, _] = ["Deleted on A", "Deleted on B", "Deleted by the same twice", "Stays"].map(|n| a.create(condition(n)).unwrap().envelope.id);
    for phone in [&a, &b, &c] {
        phone.sync().await.unwrap();
    }
    save(&server).await;
    a.delete_forever(&by_a).await.unwrap();
    b.sync().await.unwrap();
    b.delete_forever(&by_b).await.unwrap();
    // While it had access, this counted, and A knows it.
    assert!(delete_as(&Rogue::new(&server, &stolen).await, &by_both).await["seq"].is_number());
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Stays"]);
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    for id in [&by_a, &by_b, &by_both] {
        assert!(delete_as(&thief, id).await["seq"].is_number());
    }
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    // C still has them. It and B come back at the same time.
    assert_eq!(names(&c).len(), 4);
    let (x, y) = tokio::join!(sign_in(&b), sign_in(&c));
    println!("{x:?} {y:?}");
    for phone in [&b, &c] {
        sign_in(phone).await.unwrap();
    }
    for _ in 0..3 {
        let _ = tokio::join!(a.sync(), b.sync(), c.sync());
    }
    for phone in [&a, &b, &c, &join(&server, &a).await] {
        phone.sync().await.unwrap();
        assert_eq!((names(phone), phone.sync_status().conflicts), (vec!["Stays".to_owned()], 0));
    }
}

/// Only one phone of the user knows of the real deletion, and it is not the one that signs everyone else out.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_that_only_another_phone_knows() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, d, stolen) = (join(&server, &a).await, join(&server, &a).await, join(&server, &a).await);
    let gone = a.create(condition("Deleted on D")).unwrap().envelope.id;
    a.sync().await.unwrap();
    save(&server).await;
    a.create(condition("Stays")).unwrap();
    a.sync().await.unwrap();
    d.sync().await.unwrap();
    d.delete_forever(&gone).await.unwrap();
    d.sign_out(false).await.unwrap();
    b.sync().await.unwrap();
    put_back(&server).await;
    assert!(delete_as(&Rogue::new(&server, &stolen).await, &gone).await["seq"].is_number());
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    // For this phone only the thief deleted it.
    assert_eq!(names(&a), ["Deleted on D", "Stays"]);
    assert!(b.sync().await.is_err());
    sign_in(&b).await.unwrap();
    for phone in [&b, &a, &b, &join(&server, &a).await] {
        phone.sync().await.unwrap();
        assert_eq!(names(phone), ["Stays"]);
    }
}

/// Two phones have what the thief deleted, and both write it again at the same moment. Each also deleted something itself
/// after the restore.
#[tokio::test(flavor = "multi_thread")]
async fn two_phones_bring_the_same_back_at_once() {
    for _ in 0..3 {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let (b, c, stolen) = (join(&server, &a).await, join(&server, &a).await, join(&server, &a).await);
        let [one, two, on_b] = ["One", "Two", "Deleted on B"].map(|n| a.create(condition(n)).unwrap().envelope.id);
        for phone in [&a, &b, &c] {
            phone.sync().await.unwrap();
        }
        save(&server).await;
        sign_out_others(&c).await;
        put_back(&server).await;
        let thief = Rogue::new(&server, &stolen).await;
        for id in [&one, &two] {
            assert!(delete_as(&thief, id).await["seq"].is_number());
        }
        b.offline(true);
        b.create(condition("By B")).unwrap();
        b.offline(false);
        // B has not heard of the restore, nor of the deletions.
        let deletion = Rogue::new(&server, &b).await;
        assert!(delete_as(&deletion, &on_b).await["seq"].is_number());
        a.offline(true);
        end_all(&c).await;
        a.offline(false);
        for phone in [&a, &b] {
            assert!(phone.sync().await.is_err());
            sign_in(phone).await.unwrap();
        }
        for _ in 0..3 {
            let (x, y, z) = tokio::join!(a.sync(), b.sync(), c.sync());
            println!("{x:?} {y:?} {z:?}");
        }
        for phone in [&a, &b, &c, &join(&server, &a).await] {
            phone.sync().await.unwrap();
            let found = names(phone);
            assert_eq!(found.iter().filter(|n| *n != "Deleted on B").collect::<Vec<_>>(), ["By B", "One", "Two"]);
            assert_eq!((phone.sync_status().waiting, phone.sync_status().conflicts), (0, 0));
            assert_eq!(phone.history(&one).unwrap().len(), 1, "written once");
        }
    }
}

// ---- when an earlier end is used ----

fn ends_sent(a: &Device) -> (u64, BTreeSet<u64>) {
    let sent = a.proxy.sent_to("POST /account/sign-out-others").pop().unwrap();
    let body: SignOutOthers = serde_json::from_str(&sent[sent.find('{').unwrap()..]).unwrap();
    let manifest: Manifest = serde_json::from_str(&body.manifest.manifest).unwrap();
    (manifest.log_seq, body.revocations.iter().map(|r| serde_json::from_str::<Revocation>(&r.revocation).unwrap().log_seq).collect())
}
/// Offline for months: all that the other phones wrote counts.
#[tokio::test(flavor = "multi_thread")]
async fn an_ordinary_sign_out_ends_everyone_at_the_end() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let old = a.create(condition("Old")).unwrap().envelope;
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    for n in 0..5 {
        b.create(condition(&format!("New {n}"))).unwrap();
    }
    b.delete_forever(&old.id).await.unwrap();
    let head = Rogue::new(&server, &b).await.log().await.len() as u64;
    a.create(condition("Written offline")).unwrap();
    sign_out_others(&a).await;
    assert_eq!(ends_sent(&a), (head, BTreeSet::from([head])));
    a.sync().await.unwrap();
    for phone in [&a, &join(&server, &a).await] {
        assert_eq!(names(phone), ["New 0", "New 1", "New 2", "New 3", "New 4", "Written offline"]);
        assert_eq!(late(phone), []);
    }
}
/// After a restore the end is where the two logs part, and an earlier end stays.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_restore_the_end_is_where_the_logs_part() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    a.create(condition("Two")).unwrap();
    a.sync().await.unwrap();
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    write(&thief, "Late").await;
    write(&thief, "Later").await;
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    assert_eq!(ends_sent(&a), (3, BTreeSet::from([1])));
    assert_eq!((names(&a), late_names(&a)), (vec!["One".to_owned(), "Two".to_owned()], vec!["Late".to_owned(), "Later".to_owned()]));
}

/// Restored twice. The second time the log is the one that this phone knows, but the old state no longer says that the thief
/// was out when it wrote there.
#[tokio::test(flavor = "multi_thread")]
async fn a_known_end_is_not_moved_later() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    write(&Rogue::new(&server, &stolen).await, "Late").await;
    save(&server).await;
    end_all(&a).await;
    assert_eq!((names(&a), late_names(&a)), (vec!["One".to_owned()], vec!["Late".to_owned()]));
    put_back(&server).await;
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    for phone in [&a, &join(&server, &a).await] {
        assert_eq!((names(phone), late_names(phone)), (vec!["One".to_owned()], vec!["Late".to_owned()]));
    }
}

/// Only the account went back, not the log. What the phone had read for the sign-out before that is not used.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_from_before_the_restore_is_not_used() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    a.end_agent_access(&agent.id()).await.unwrap();
    sign_in(&a).await.unwrap();
    a.check_sign_out_everywhere_else().await.unwrap();
    a.cancel_sign_out_everywhere_else().await.unwrap();
    put_back(&server).await;
    assert!(a.sync().await.is_err());
    end_all(&a).await;
    assert_eq!(ends_sent(&a), (1, BTreeSet::from([1])));
    assert_eq!(names_on_new_phone(&server, &a).await, ["One"]);
}

/// A thief without the passkey can neither end somebody earlier nor free an ID.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_passkey_ends_somebody_earlier() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let stolen = join(&server, &a).await;
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let key = account_key(&stolen);
    let end = Revocation { account: thief.account.clone(), principal: agent.id(), revoked_at: 0, log_seq: 0, log_hash: EMPTY.into() };
    let revocation = key.sign_revocation(&end);
    let next = crate::stolen::next_state(&key, &thief.state, vec![], vec![revocation.clone()]);
    let update = AccountUpdate { certs: vec![], revocations: vec![revocation], wrapped_keys: vec![], manifest: next.manifest };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["code"], "stale_revocation", "{answer}");
    let answer = thief.call("POST", "/account/hold", None).await;
    assert_eq!(answer["code"], "passkey_needed", "{answer}");
}

/// After a sign-out with a lost key, another one: a lost version stays named as lost.
#[tokio::test(flavor = "multi_thread")]
async fn lost_versions_stay_lost() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    no_repair(&a);
    false_copies(&server, &stolen).await;
    a.sync().await.unwrap();
    let hidden = a.create(condition("Hidden")).unwrap().envelope;
    a.sync().await.unwrap();
    let mut by = phone_of(&server, &a).await;
    sign_in(&by).await.unwrap_err();
    for _ in 0..2 {
        assert_eq!(by.check_sign_out_everywhere_else().await.unwrap().len(), 1);
        by.sign_out_everywhere_else().await.unwrap();
        // The user can write on, and delete what nobody can read.
        assert_eq!(by.unreadable_records().unwrap()[0].record, hidden.id);
        assert_eq!(by.sync().await.unwrap().waiting, 0);
        let next = join(&server, &by).await;
        next.create(condition("After")).unwrap();
        next.sync().await.unwrap();
        sign_in(&next).await.unwrap();
        by = next;
    }
    by.delete_forever(&hidden.id).await.unwrap();
    assert_eq!(by.unreadable_records().unwrap(), []);
    assert_eq!(names_on_new_phone(&server, &by).await, ["After", "After"]);
}
