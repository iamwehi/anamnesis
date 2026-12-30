//! Defects found in the audit of the keys of a vault. Every test states what must hold.
use hl_account::{build::*, *};
use hl_crypto::{
    Random, Secret,
    admin::SignedAdmin,
    keys,
    seal::{self, Purpose},
};
use hl_schema::{Id, Value, cbor};
use std::collections::BTreeMap;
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
const V: Id = [1; 16];
#[test]
fn time_to_open_after_many_useless_rotations() {
    let r = &mut Seeded(1);
    let dev = |s: u8| keys::unlocker(&Secret::new([s; 32]));
    let (ad, ed) = (dev(1), dev(2));
    let acc = |d: &keys::Unlocker, r: &mut Seeded| {
        Account::replay(&[create_account(vec![NewUnlocker::of(UnlockerKind::Device, d)], &d.sign, r).unwrap().0])
            .unwrap()
    };
    let (ann, eve) = (acc(&ad, r), acc(&ed, r));
    let a: BTreeMap<_, _> = [(ann.id, ann.clone()), (eve.id, eve.clone())].into();
    let (g, key) = create_vault(V, [2; 16], &ann, &ad.sign, r).unwrap();
    let mut v = Vault::replay(std::slice::from_ref(&g), &a).unwrap();
    v.apply(&add_member(&v, &key, &eve, Role::Viewer, &ad.sign, r).unwrap(), &a).unwrap();
    let mine = open_account(&ann, &ad).unwrap();
    let mut took = vec![];
    for (n, honest) in [(50u32, true), (50, false), (400, false)] {
        let mut entries = vec![];
        let mut head = v.head();
        let mut before = key.clone();
        for epoch in 2..=n {
            let new = Secret::random(r).unwrap();
            let wrong = Secret::random(r).unwrap();
            let chained = if honest { &before } else { &wrong };
            let chain = keys::chain(&keys::vault_chain_key(&new, &V), &V, epoch, chained, r).unwrap();
            let sealed = |m: &Member, r: &mut Seeded| {
                let key = seal::seal(&m.kem_pk, &Purpose::VaultKey { vault: &V, epoch }, &new, r).unwrap();
                Member { sealed_vault_key: key, ..m.clone() }.to_value()
            };
            let members = v.members.iter().map(|m| sealed(m, r)).collect();
            let p = cbor::map([
                ("epoch", cbor::uint(epoch.into())),
                ("chain", cbor::bytes(chain)),
                ("members", Value::Array(members)),
                ("apps", cbor::array([])),
                ("remove", cbor::array([])),
                ("closed", Value::Map(vec![])),
                ("commit", cbor::bytes(keys::vault_key_commit(&new, &V))),
            ]);
            let e = SignedAdmin::sign(head.seq + 1, head.hash, "rotate", &p, &ed.sign);
            head = Head { seq: head.seq + 1, hash: e.hash() };
            entries.push(e);
            before = new;
        }
        let full = v.clone().extend(&entries, &a).unwrap();
        let t = std::time::Instant::now();
        let k = open_vault(&full, &ann.id, &mine).unwrap();
        took.push(t.elapsed());
        assert_eq!(k.current().is_ok(), honest);
        assert!(k.get(1).is_some());
    }
    assert!(took[2] < took[1] * 30, "{took:?}: eight times the epochs must not take 64 times as long");
}
/// A key that is not the one that the log promises does not count, and neither does a rotation that promises none.
#[test]
fn a_rotation_says_which_key_it_is() {
    let r = &mut Seeded(9);
    let d = keys::unlocker(&Secret::new([1; 32]));
    let genesis = create_account(vec![NewUnlocker::of(UnlockerKind::Device, &d)], &d.sign, r).unwrap().0;
    let ann = Account::replay(&[genesis]).unwrap();
    let a: BTreeMap<_, _> = [(ann.id, ann.clone())].into();
    let (g, key) = create_vault(V, [2; 16], &ann, &d.sign, r).unwrap();
    let v = Vault::replay(&[g], &a).unwrap();
    let how = Rotation { remove: [].into(), retire: [].into(), last: &|_| -1, accounts: &a, me: ann.id };
    let (e, _) = rotate_vault(&v, &key, how, &d.sign, r).unwrap();
    let with = |commit: Option<[u8; 32]>| {
        let Value::Map(mut p) = e.open().unwrap().payload else { panic!() };
        p.retain(|(k, _)| k.as_text() != Some("commit"));
        p.extend(commit.map(|c| (cbor::text("commit"), cbor::bytes(c))));
        let e = SignedAdmin::sign(1, v.head().hash, "rotate", &Value::Map(p), &d.sign);
        v.clone().extend(&[e], &a)
    };
    assert!(with(None).is_err());
    let mine = open_account(&ann, &d).unwrap();
    assert!(open_vault(&with(Some([7; 32])).unwrap(), &ann.id, &mine).unwrap().current().is_err());
}
#[test]
fn a_low_order_x25519_half_can_still_be_sealed_to() {
    let r = &mut Seeded(3);
    let mut pk = keys::unlocker(&Secret::new([5; 32])).kem.public();
    for fill in [0u8, 0xff] {
        pk[1184..].fill(fill);
        assert!(hl_crypto::hash::is_kem_pk(&pk));
        assert!(seal::seal(&pk, &Purpose::AccountKey { epoch: 1 }, &Secret::new([1; 32]), r).is_ok());
    }
}
