use crate::{
    entry::*,
    keys::*,
    request::Request,
    seal::{Purpose, SEALED_LEN, open},
    sign::SignKey,
    *,
};
use hl_schema::cbor;
use serde_json::Value as Json;

struct Counter(u8);
impl Random for Counter {
    fn fill(&mut self, out: &mut [u8]) -> Result<()> {
        out.iter_mut().for_each(|b| {
            self.0 = self.0.wrapping_mul(5).wrapping_add(1);
            *b = self.0;
        });
        Ok(())
    }
}

fn vectors() -> Json {
    serde_json::from_str(include_str!("../../../tests-data/vectors.json")).unwrap()
}
fn bytes(v: &Json) -> Vec<u8> {
    hex::decode(v.as_str().unwrap()).unwrap()
}
fn fixed<const N: usize>(v: &Json) -> [u8; N] {
    bytes(v).try_into().unwrap()
}
fn secret(v: &Json) -> Secret {
    Secret::new(fixed(v))
}
fn same(ours: impl AsRef<[u8]>, theirs: &Json) {
    assert_eq!(hex::encode(ours), theirs.as_str().unwrap());
}

/// Position 5 of a log, with the vector's keys.
fn setup() -> (Json, Position, Secret, SignKey, Vec<u8>) {
    let v = vectors();
    let i = &v["inputs"];
    let at = Position { log: fixed(&i["log_id"]), seq: i["seq"].as_u64().unwrap(), prev: fixed(&i["prev"]) };
    let key = collection_key(&secret(&i["vault_key"]), &fixed(&i["vault_id"]), "medicines", 1);
    let sign = unlocker(&secret(&i["unlocker_secret"])).sign;
    let event = bytes(&v["entry"]["event_cbor"]);
    (v, at, key, sign, event)
}

#[test]
fn derived_keys_match() {
    let v = vectors();
    let (i, d) = (&v["inputs"], &v["derived"]);
    let (us, ak) = (secret(&i["unlocker_secret"]), secret(&i["account_key"]));
    same(kdf(us.expose(), b"", b"hl/v1/unlocker/kem").expose(), &d["unlocker_kem_seed"]);
    same(kdf(us.expose(), b"", b"hl/v1/unlocker/sign").expose(), &d["unlocker_sign_seed"]);
    same(kdf(ak.expose(), b"", b"hl/v1/account/kem").expose(), &d["account_kem_seed"]);
    let u = unlocker(&us);
    same(u.sign.public(), &d["unlocker_sign_public"]);
    same(sha256(&u.kem.public()), &d["unlocker_kem_public_sha256"]);
    same(sha256(&account_kem(&ak).public()), &d["account_kem_public_sha256"]);
    let (_, _, key, ..) = setup();
    same(key.expose(), &d["collection_key"]);
    same(key_id(&key), &d["key_id"]);
}

#[test]
fn entry_matches() {
    let (v, at, key, sign, event) = setup();
    let e = &v["entry"];
    let entry = seal_with(at, &key, &sign, &event, &fixed(&v["inputs"]["nonce"])).unwrap();
    same(&entry.header, &e["header_cbor"]);
    same(entry.signature, &e["signature"]);
    same(header_hash(&entry.header), &e["header_hash"]);
    let body = entry.body.as_ref().unwrap();
    same(body_hash(body), &e["body_hash"]);
    assert_eq!(body.len() as u64, e["body_len"].as_u64().unwrap());
    assert_eq!(pad(&event).unwrap().len() as u64, e["padded_len"].as_u64().unwrap());
    let header = Header::decode(&entry.header).unwrap();
    assert!(open_body(&header, body, &key).unwrap() == event);
}

#[test]
fn sealed_key_opens() {
    let v = vectors();
    let (i, s) = (&v["inputs"], &v["sealed_vault_key"]);
    let kem = account_kem(&secret(&i["account_key"]));
    let vault = fixed(&i["vault_id"]);
    let purpose = Purpose::VaultKey { vault: &vault, epoch: 1 };
    same(purpose.aad(&kem.public()), &s["aad"]);
    assert_eq!(purpose.info(), s["info"]);
    let opened = open(&kem, &purpose, &bytes(&s["enc_and_ct"])).unwrap();
    same(opened.expose(), &i["vault_key"]);

    let again = seal::seal(&kem.public(), &purpose, &opened, &mut Counter(7)).unwrap();
    assert_eq!(again.len(), SEALED_LEN);
    assert!(open(&kem, &purpose, &again).unwrap().expose() == opened.expose());
    assert!(open(&kem, &Purpose::VaultKey { vault: &vault, epoch: 2 }, &again).is_err());
    let app = Purpose::AppKey { vault: &vault, epoch: 1, collection: "care" };
    assert!(open(&kem, &app, &again).is_err());
}

#[test]
fn extra_values_match() {
    let v = vectors();
    let (i, x) = (&v["inputs"], &v["extra"]);
    let (vk, vault) = (secret(&i["vault_key"]), fixed(&i["vault_id"]));
    same(account_chain_key(&secret(&i["account_key"])).expose(), &x["account_chain_key"]);
    same(vault_chain_key(&vk, &vault).expose(), &x["vault_chain_key"]);
    same(prf_input(), &x["prf_salt"]);
    let p = &x["pairing"];
    same(pairing_key(&secret(&p["secret"]), &fixed(&p["pairing_id"])).expose(), &p["key"]);
    let t = &x["timer"];
    same(timer_id(&vk, &vault, t["slot"].as_str().unwrap()), &t["timer_id"]);
    same(timer_cancel(&vk, &vault, t["slot"].as_str().unwrap()).expose(), &t["cancel_token"]);
    let r = &x["request"];
    let body = bytes(&r["body"]);
    let request = Request {
        method: r["method"].as_str().unwrap(),
        path: r["path"].as_str().unwrap(),
        body: &body,
        time: r["time"].as_u64().unwrap(),
        nonce: fixed(&r["nonce"]),
    };
    let (_, _, _, sign, _) = setup();
    let signature = request.sign(&sign);
    same(signature, &r["signature"]);
    request.verify(&sign.public(), &signature).unwrap();
}

/// The checks of section 4.5 that this crate does, for an entry expected at `at`.
fn read(entry: &Entry, at: Position, pk: &[u8; 32], key: &Secret) -> Result<Vec<u8>> {
    let header = Header::decode(&entry.header)?;
    if (header.log, header.seq, header.prev) != (at.log, at.seq, at.prev) || header.key_id != key_id(key) {
        return Err(Error::Hash);
    }
    entry.verify_signature(pk)?;
    entry.verify_body(&header)?;
    open_body(&header, entry.body.as_ref().unwrap(), key)
}

#[test]
fn every_changed_byte_is_detected() {
    let (_, at, key, sign, event) = setup();
    let entry = seal(at, &key, &sign, &event, &mut Counter(1)).unwrap();
    let pk = sign.public();
    assert!(read(&entry, at, &pk, &key).is_ok());
    for i in 0..entry.header.len() {
        let mut e = entry.clone();
        e.header[i] ^= 1;
        assert!(read(&e, at, &pk, &key).is_err(), "header byte {i}");
    }
    for i in 0..64 {
        let mut e = entry.clone();
        e.signature[i] ^= 1;
        assert!(read(&e, at, &pk, &key).is_err(), "signature byte {i}");
    }
    for i in 0..entry.body.as_ref().unwrap().len() {
        let mut e = entry.clone();
        e.body.as_mut().unwrap()[i] ^= 1;
        assert!(read(&e, at, &pk, &key).is_err(), "body byte {i}");
    }
}

#[test]
fn a_moved_entry_is_detected() {
    let (_, at, key, sign, event) = setup();
    let pk = sign.public();
    let entry = seal(at, &key, &sign, &event, &mut Counter(1)).unwrap();
    assert!(read(&entry, Position { seq: 6, ..at }, &pk, &key).is_err());
    assert!(read(&entry, Position { log: [9; 16], ..at }, &pk, &key).is_err());
    let other_vault = collection_key(&Secret::new([1; 32]), &[2; 16], "medicines", 1);
    assert!(read(&entry, at, &pk, &other_vault).is_err());
    // Even signed again by the same device, the ciphertext does not open in another place.
    let mut header = Header::decode(&entry.header).unwrap();
    header.seq = 6;
    assert!(open_body(&header, entry.body.as_ref().unwrap(), &key).is_err());
}

#[test]
fn padding_hides_the_size() {
    for (len, size) in [(0, 512), (511, 512), (512, 2048), (2047, 2048), (2048, 8192), (8191, 8192)] {
        let plain = vec![0x80; len];
        let padded = pad(&plain).unwrap();
        assert_eq!(padded.len(), size);
        assert_eq!(unpad(&padded).unwrap(), plain);
    }
    assert_eq!(pad(&vec![0; 8192]), Err(Error::TooLarge));
    assert!(unpad(&[0; 512]).is_err());
    let mut too_big = vec![1, 0x80];
    too_big.resize(2048, 0);
    assert!(unpad(&too_big).is_err(), "only the smallest size is valid");
}

#[test]
fn files() {
    for len in [0, 1, 65_535, 65_536, 65_537, 200_000] {
        let plain: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let (blob, key) = files::encrypt(&plain, &mut Counter(3)).unwrap();
        assert_eq!((blob.len() - 19) % (65_536 + 16), 0);
        assert!(files::decrypt(&blob, &key).unwrap() == plain);
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(files::decrypt(&bad, &key).is_err());
        assert!(files::decrypt(&blob[..blob.len() - 1], &key).is_err());
        if len == 200_000 {
            // Two chunks swapped, and the last chunk cut off with a matching size.
            let c = 65_536 + 16;
            let swapped = [&blob[..19], &blob[19 + c..19 + 2 * c], &blob[19..19 + c], &blob[19 + 2 * c..]].concat();
            assert!(files::decrypt(&swapped, &key).is_err());
            let cut = files::FileKey { key: key.key.clone(), size: 65_536 * 3, sha256: sha256(&plain[..65_536 * 3]) };
            assert!(files::decrypt(&blob[..19 + 3 * c], &cut).is_err());
        }
    }
    assert!(files::encrypt(&vec![0; files::MAX_FILE + 1], &mut Counter(3)).is_err());
}

#[test]
fn epoch_chain_and_admin_entries() {
    let (old, new) = (Secret::new([1; 32]), Secret::new([2; 32]));
    let ck = vault_chain_key(&new, &[3; 16]);
    let sealed = chain(&ck, &[3; 16], 2, &old, &mut Counter(1)).unwrap();
    assert!(open_chain(&ck, &[3; 16], 2, &sealed).unwrap().expose() == old.expose());
    assert!(open_chain(&ck, &[3; 16], 3, &sealed).is_err());

    let key = SignKey::from_seed(&[5; 32]);
    let signed = admin::SignedAdmin::sign(0, [0; 32], "genesis", &cbor::map([("epoch", cbor::uint(1))]), &key);
    let back = admin::SignedAdmin::from_value(&signed.to_value()).unwrap();
    assert_eq!(back.open().unwrap().operation, "genesis");
    for i in 0..signed.entry.len() {
        let mut bad = signed.clone();
        bad.entry[i] ^= 1;
        assert!(bad.open().is_err());
    }
}

#[test]
fn a_public_key_that_passes_the_check_can_be_sealed_to() {
    let mut random = Fixed(7);
    let good = keys::account_kem(&Secret::new([3; 32])).public();
    let mut tries = vec![good.clone(), vec![0xff; 1216], vec![0; 1216], good[1..].to_vec()];
    for at in [0, 1, 2, 575, 1149, 1150, 1151, 1152, 1215] {
        let mut k = good.clone();
        k[at] = 0xff;
        tries.push(k.clone());
        k[at] = 0x0d;
        tries.push(k);
    }
    for k in tries {
        let sealed = seal::seal(&k, &seal::Purpose::AccountKey { epoch: 1 }, &Secret::new([1; 32]), &mut random);
        assert_eq!(hash::is_kem_pk(&k), sealed.is_ok(), "{}", hex::encode(&k[..8]));
    }
}
struct Fixed(u8);
impl Random for Fixed {
    fn fill(&mut self, out: &mut [u8]) -> Result<()> {
        out.iter_mut().for_each(|b| *b = self.0);
        Ok(())
    }
}
