use super::*;
use proptest::prelude::*;

const ACCOUNT: &str = "acc-1";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}
fn hex32(s: &str) -> [u8; 32] {
    hex(s).try_into().unwrap()
}
fn sha(bytes: &[u8]) -> B64 {
    b64(&Sha256::digest(bytes))
}
fn header() -> VersionHeader {
    VersionHeader {
        account: ACCOUNT.into(),
        collection: "general".into(),
        record: "rec-1".into(),
        version: 2,
        version_id: "ver-2".into(),
        previous: Some("ver-1".into()),
        key_version: 3,
        author: "dev-1".into(),
    }
}
fn key_ids(keys: &[u8]) -> Vec<B64> {
    keys.iter().map(|k| CollectionKey::from_bytes([*k; 32]).key_id()).collect()
}
fn manifest() -> Manifest {
    let a = account_key();
    let agent = PrincipalCert { principal: "agent-1".into(), kind: PrincipalKind::Agent, ..cert() };
    Manifest {
        account: ACCOUNT.into(),
        epoch: 4,
        certs: cert_hashes(&[a.sign_cert(&cert()), a.sign_cert(&agent)]),
        revocations: vec![],
        keys: [("general".to_string(), key_ids(&[10, 11, 12])), ("sensitive".to_string(), key_ids(&[20]))].into(),
        previous: Some(b64(&[3; 32])),
        log_seq: 7,
        log_hash: b64(&[7; 32]),
        issued_at: 1,
    }
}
fn purged(v: &SealedVersion) -> PurgedVersion {
    purge_version(v).unwrap()
}
/// Distinct fixed secrets.
fn account_key() -> AccountKey {
    AccountKey::from_bytes([1; 32])
}
fn new_account_key() -> AccountKey {
    AccountKey::from_bytes([5; 32])
}
fn collection_key() -> CollectionKey {
    CollectionKey::from_bytes([2; 32])
}
fn device() -> PrincipalSecret {
    let mut b = [3; 64];
    b[32..].fill(4);
    PrincipalSecret::from_bytes(b)
}
fn cert() -> PrincipalCert {
    PrincipalCert {
        account: ACCOUNT.into(),
        principal: "dev-1".into(),
        kind: PrincipalKind::Device,
        name: "Phone".into(),
        sign_public: device().sign_public(),
        kem_public: device().kem_public(),
        grants: vec![Grant { collection: "general".into(), access: Access::Full }],
        issued_at: 1,
        expires_at: None,
    }
}
fn flip(text: &B64, at: usize) -> B64 {
    let mut raw = unb64(text).unwrap();
    let at = at % raw.len();
    raw[at] ^= 1;
    b64(&raw)
}
/// One changed copy for every field of a sealed version.
fn tampered(v: &SealedVersion) -> Vec<SealedVersion> {
    let mut all = vec![v.clone(); 14];
    all[0].account.push('x');
    all[1].collection = "sensitive".into();
    all[2].record.push('x');
    all[3].version += 1;
    all[4].version_id.push('x');
    all[5].previous = None;
    all[6].previous = Some("ver-0".into());
    all[7].key_version += 1;
    all[8].author = "agent-1".into();
    all[9].ciphertext = flip(&v.ciphertext, 0); // format byte
    all[10].ciphertext = flip(&v.ciphertext, 5); // nonce
    all[11].ciphertext = flip(&v.ciphertext, 500);
    all[12].signature = flip(&v.signature, 3);
    // Moves a byte across a field boundary.
    all[13].account = "acc-1g".into();
    all[13].collection = "eneral".into();
    all
}

// ---- published vectors, through our own wrappers ----

#[test]
fn rfc8032_public_key_and_signature() {
    let s = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    assert_eq!(unb64(&sign_public(&s)).unwrap(), hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"));
    let signature = sign(&s, b"");
    assert_eq!(
        unb64(&signature).unwrap(),
        hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
    );
    verify(&sign_public(&s), b"", &signature).unwrap();
}

#[test]
fn rfc7748_public_key() {
    let mut b = [0; 64];
    b[32..].copy_from_slice(&hex32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a"));
    assert_eq!(
        unb64(&PrincipalSecret::from_bytes(b).kem_public()).unwrap(),
        hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
    );
}

#[test]
fn rfc9180_a2_base_mode() {
    let sk = KemPrivate::from_bytes(&hex("8057991eef8f1f1af18f4a9491d16a1ce333f695d4db8e38da75975c4478e0fb")).unwrap();
    let encapped = KemEncapped::from_bytes(&hex("1afa08d3dec047a643885163f1180476fa7ddb54c6a8029ea33f95796bf2ac4a")).unwrap();
    let plain = hpke::single_shot_open::<HpkeAead, Kdf, Kem>(
        &OpModeR::Base,
        &sk,
        &encapped,
        &hex("4f6465206f6e2061204772656369616e2055726e"),
        &hex("1c5250d8034ec2b784ba2cfd69dbdb8af406cfe3ff938e131f0def8c8b60b4db21993c62ce81883d2dd1b51a28"),
        &hex("436f756e742d30"),
    );
    assert_eq!(plain.unwrap(), b"Beauty is truth, truth beauty");
}

#[test]
fn xchacha_draft_vector() {
    let key = hex32("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce = hex("404142434445464748494a4b4c4d4e4f5051525354555657").try_into().unwrap();
    let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let aad = hex("50515253c0c1c2c3c4c5c6c7");
    let sealed = aead_seal_with(1, &key, &aad, text, nonce).unwrap();
    assert_eq!(sealed[25..41], hex("bd6d179d3e83d43b9576579493c0e939"));
    assert_eq!(sealed[sealed.len() - 16..], hex("c0875924c1c7987947deafd8780acf49"));
    assert_eq!(*aead_open(1, &key, &aad, &sealed).unwrap(), text);
}

#[test]
fn rfc5869_case_3() {
    assert_eq!(*derive(&[0x0b; 22], b""), hex32("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d"));
}

// ---- our formats, fixed ----

#[test]
fn known_answers() {
    let sealed = seal_version_with(header(), &collection_key(), &device(), b"{\"a\":1}", [5; 24]).unwrap();
    let item = LogItem::Version { sealed: sealed.clone() };
    let tombstone = sign_tombstone(ACCOUNT, "general", "rec-1", "dev-1", &device());
    let words = format!("{}art", "abandon ".repeat(23));
    let got = [
        ("account public", account_key().sign_public()),
        ("cert", account_key().sign_cert(&cert()).signature),
        ("revocation", account_key().sign_revocation(&Revocation { account: ACCOUNT.into(), principal: "dev-1".into(), revoked_at: 9, log_seq: 4, log_hash: b64(&[4; 32]) }).signature),
        ("cert hash", cert_hash(&account_key().sign_cert(&cert()))),
        ("key id", collection_key().key_id()),
        ("manifest hash", manifest_hash(&account_key().sign_manifest_v1(&manifest()))),
        ("manifest text", account_key().sign_manifest_v1(&manifest()).manifest),
        ("manifest", account_key().sign_manifest_v1(&manifest()).signature),
        ("login", device().sign_challenge(&b64(&[7; 32])).unwrap()),
        ("replace key", device().sign_key_replacement(ACCOUNT, &account_key().sign_public(), &new_account_key().sign_public(), &new_account_key().sign_manifest_v1(&manifest())).unwrap()),
        ("version text", sha(sealed.ciphertext.as_bytes())),
        ("version signature", sealed.signature.clone()),
        ("purged", serde_json::to_string(&LogItem::Purged { purged: purged(&sealed) }).unwrap()),
        ("version digest", item_digest(&item).unwrap()),
        ("chain", chain_hash(None, &item_digest(&item).unwrap()).unwrap()),
        ("tombstone", tombstone.signature),
        ("blob", sha(&seal_blob_with(ACCOUNT, "blob-1", &collection_key(), b"scan", [6; 24]).unwrap())),
        ("recovery sign", recovery_from_words(&words).unwrap().sign_public()),
        ("recovery kem", recovery_from_words(&words).unwrap().kem_public()),
        ("pairing", pairing_code(PrincipalKind::Agent, &device().sign_public(), &device().kem_public())),
        ("fingerprint", account_fingerprint(&account_key().sign_public())),
    ];
    let got: Vec<_> = got.iter().map(|(name, value)| format!("{name}: {value}")).collect();
    assert_eq!(got.join("\n"), include_str!("known_answers.txt").trim_end());
}

/// Values sealed once and stored: they must open for ever.
#[test]
fn stored_values_still_open() {
    let mut lines = include_str!("stored_values.txt").lines();
    let mut next = |purpose: &str| WrappedKey { principal: "dev-1".into(), purpose: purpose.into(), sealed: lines.next().unwrap().into() };
    let (signed, own, prf, copy) = (next("collection:general:3"), next("account"), next(""), next("collection:general:3"));
    let copy = WrappedKey { principal: "account".into(), ..copy };
    assert_eq!(account_key().unwrap_collection_key(ACCOUNT, &copy).unwrap(), [2; 32]);
    assert_eq!(device().unwrap_signed_key(ACCOUNT, &account_key().sign_public(), &signed).unwrap(), [2; 32]);
    assert_eq!(device().self_unwrap_key(ACCOUNT, &own).unwrap(), [1; 32]);
    let prf = PrfWrap { credential_id: "cred".into(), sealed: prf.sealed };
    assert_eq!(prf_unwrap(ACCOUNT, &[8; 32], &prf).unwrap().to_bytes(), [1; 32]);
}

#[test]
#[ignore = "prints new stored values, only for a deliberate format change"]
fn print_stored_values() {
    let d = device();
    println!("{}", account_key().wrap_key(ACCOUNT, "dev-1", &d.kem_public(), "collection:general:3", &[2; 32]).unwrap().sealed);
    println!("{}", d.self_wrap_key(ACCOUNT, "dev-1", "account", &[1; 32]).unwrap().sealed);
    println!("{}", prf_wrap(ACCOUNT, "cred", &[8; 32], &account_key()).unwrap().sealed);
    println!("{}", account_key().wrap_collection_key(ACCOUNT, "collection:general:3", &[2; 32]).unwrap().sealed);
}

// ---- versions ----

#[test]
fn version_round_trip_and_wrong_keys() {
    let v = seal_version(header(), &collection_key(), &device(), b"text").unwrap();
    assert_eq!(open_version(&v, &collection_key(), &device().sign_public()).unwrap(), b"text");
    verify_version(&v, &device().sign_public()).unwrap();
    assert!(matches!(open_version(&v, &CollectionKey::generate(), &device().sign_public()), Err(CryptoError::Decrypt)));
    let other = PrincipalSecret::generate().sign_public();
    assert!(matches!(open_version(&v, &collection_key(), &other), Err(CryptoError::Signature)));
    let again = seal_version(header(), &collection_key(), &device(), b"text").unwrap();
    assert_ne!(v.ciphertext, again.ciphertext);
}

#[test]
fn version_signature_covers_every_field() {
    let v = seal_version(header(), &collection_key(), &device(), b"text").unwrap();
    for t in tampered(&v) {
        assert!(matches!(verify_version(&t, &device().sign_public()), Err(CryptoError::Signature)), "{t:?}");
        assert!(open_version(&t, &collection_key(), &device().sign_public()).is_err());
    }
}

/// An insider with the collection key and a signing key still cannot reuse a ciphertext elsewhere.
#[test]
fn version_encryption_binds_every_field() {
    let v = seal_version(header(), &collection_key(), &device(), b"text").unwrap();
    for mut t in tampered(&v).into_iter().filter(|t| t.signature == v.signature) {
        let raw = unb64(&t.ciphertext).unwrap();
        t.signature = sign(&device().sign, &VersionHeader::from(&t).signing_bytes(&raw));
        verify_version(&t, &device().sign_public()).unwrap();
        assert!(open_version(&t, &collection_key(), &device().sign_public()).is_err(), "{t:?}");
    }
}

#[test]
fn no_previous_differs_from_an_empty_one() {
    let mut h = header();
    h.previous = None;
    let none = h.aad();
    h.previous = Some(String::new());
    assert_ne!(none, h.aad());
}

#[test]
fn padding_buckets() {
    let sizes = |p| move |n: usize| bucket(p, n).unwrap();
    let (v, b) = (sizes(Padding::Version), sizes(Padding::Blob));
    let k = 1024;
    for (total, want) in [(OVERHEAD, k), (k, k), (k + 1, 2 * k), (33 * k, 64 * k), (64 * k, 64 * k), (64 * k + 1, 128 * k), (128 * k + 1, 192 * k)] {
        assert_eq!(v(total - OVERHEAD), want, "version {total}");
    }
    for (total, want) in [(OVERHEAD, 64 * k), (64 * k, 64 * k), (64 * k + 1, 72 * k), (128 * k, 128 * k), (128 * k + 1, 144 * k), (MAX_SEALED, MAX_SEALED)] {
        assert_eq!(b(total - OVERHEAD), want, "blob {total}");
    }
    assert_eq!(v(MAX_PLAINTEXT), MAX_SEALED);
    assert!(bucket(Padding::Version, MAX_PLAINTEXT + 1).is_err() && bucket(Padding::Blob, MAX_PLAINTEXT + 1).is_err());
}

#[test]
fn sealed_sizes_are_the_buckets() {
    for len in [0, 1, 1024 - OVERHEAD, 1025 - OVERHEAD, 70_000] {
        let data = vec![9; len];
        let v = seal_version(header(), &collection_key(), &device(), &data).unwrap();
        assert_eq!(unb64(&v.ciphertext).unwrap().len(), bucket(Padding::Version, len).unwrap());
        assert_eq!(open_version(&v, &collection_key(), &device().sign_public()).unwrap(), data);
        let b = seal_blob(ACCOUNT, "b", &collection_key(), &data).unwrap();
        assert_eq!(b.len(), bucket(Padding::Blob, len).unwrap());
        assert_eq!(open_blob(ACCOUNT, "b", &collection_key(), &b).unwrap(), data);
    }
}

#[test]
fn bad_padding_is_refused() {
    let good = pad(Padding::Version, b"abc").unwrap();
    assert_eq!(unpad(Padding::Version, &good).unwrap(), b"abc");
    let mut dirty = good.clone();
    *dirty.last_mut().unwrap() = 1;
    let mut long = good.clone();
    long[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    let mut short = good.clone();
    short.truncate(good.len() - 1);
    for bad in [&dirty[..], &long, &short, &[], &[0; 3]] {
        assert!(unpad(Padding::Version, bad).is_err());
    }
}

// ---- wrapped keys ----

#[test]
fn wrapped_keys_bind_account_principal_and_purpose() {
    let (d, a) = (device(), account_key());
    let public = a.sign_public();
    let key = [9; 32];
    let signed = a.wrap_key(ACCOUNT, "dev-1", &d.kem_public(), "account", &key).unwrap();
    let own = d.self_wrap_key(ACCOUNT, "dev-1", "account", &key).unwrap();
    type Open<'a> = Box<dyn Fn(&PrincipalSecret, &str, &WrappedKey) -> R<[u8; 32]> + 'a>;
    let cases: [(WrappedKey, Open); 2] = [
        (signed, Box::new(|s, acc, w| s.unwrap_signed_key(acc, &public, w))),
        (own, Box::new(|s, acc, w| s.self_unwrap_key(acc, w))),
    ];
    for (i, (w, open)) in cases.iter().enumerate() {
        assert_eq!(open(&d, ACCOUNT, w).unwrap(), key);
        assert!(open(&PrincipalSecret::generate(), ACCOUNT, w).is_err());
        assert!(open(&d, "acc-2", w).is_err());
        assert!(open(&d, ACCOUNT, &WrappedKey { principal: "dev-2".into(), ..w.clone() }).is_err());
        assert!(open(&d, ACCOUNT, &WrappedKey { purpose: "collection:general:1".into(), ..w.clone() }).is_err());
        for at in 0..unb64(&w.sealed).unwrap().len() {
            assert!(open(&d, ACCOUNT, &WrappedKey { sealed: flip(&w.sealed, at), ..w.clone() }).is_err(), "case {i} byte {at}");
        }
        for (j, (other, _)) in cases.iter().enumerate() {
            assert_eq!(open(&d, ACCOUNT, other).is_ok(), i == j, "formats are not interchangeable");
        }
    }
}

#[test]
fn the_server_cannot_substitute_a_signed_or_self_wrapped_key() {
    let d = device();
    let mallory = AccountKey::generate();
    let forged = mallory.wrap_key(ACCOUNT, "dev-1", &d.kem_public(), "collection:general:4", &[0; 32]).unwrap();
    assert!(matches!(d.unwrap_signed_key(ACCOUNT, &account_key().sign_public(), &forged), Err(CryptoError::Signature)));
    // The old unsigned form, which anyone can make.
    let body = hpke_seal(ACCOUNT, "dev-1", &d.kem_public(), "account", &[0; 32]).unwrap();
    let unsigned = WrappedKey { principal: "dev-1".into(), purpose: "account".into(), sealed: b64(&[&[FORMAT], body.as_slice()].concat()) };
    assert!(d.unwrap_signed_key(ACCOUNT, &account_key().sign_public(), &unsigned).is_err());
    assert!(d.self_unwrap_key(ACCOUNT, &unsigned).is_err());
}

#[test]
fn account_copies_of_collection_keys_bind_everything() {
    let (a, d) = (account_key(), device());
    let purpose = "collection:general:3";
    let w = a.wrap_collection_key(ACCOUNT, purpose, &[9; 32]).unwrap();
    assert_eq!(w.principal, ACCOUNT_PRINCIPAL);
    assert_eq!(a.unwrap_collection_key(ACCOUNT, &w).unwrap(), [9; 32]);
    assert!(AccountKey::generate().unwrap_collection_key(ACCOUNT, &w).is_err());
    assert!(a.unwrap_collection_key("acc-2", &w).is_err());
    for other in ["collection:general:2", "collection:sensitive:3", "account", ""] {
        assert!(a.unwrap_collection_key(ACCOUNT, &WrappedKey { purpose: other.into(), ..w.clone() }).is_err());
    }
    assert!(a.unwrap_collection_key(ACCOUNT, &WrappedKey { principal: "dev-1".into(), ..w.clone() }).is_err());
    for at in 0..unb64(&w.sealed).unwrap().len() {
        assert!(a.unwrap_collection_key(ACCOUNT, &WrappedKey { sealed: flip(&w.sealed, at), ..w.clone() }).is_err(), "byte {at}");
    }
    assert!(a.wrap_collection_key(ACCOUNT, "account", &[9; 32]).is_err(), "only for collection keys");

    // Other formats under the reserved name, and this format where another is expected.
    let signed = a.wrap_key(ACCOUNT, ACCOUNT_PRINCIPAL, &d.kem_public(), purpose, &[9; 32]).unwrap();
    let own = d.self_wrap_key(ACCOUNT, ACCOUNT_PRINCIPAL, purpose, &[9; 32]).unwrap();
    assert!(a.unwrap_collection_key(ACCOUNT, &signed).is_err() && a.unwrap_collection_key(ACCOUNT, &own).is_err());
    assert!(d.unwrap_signed_key(ACCOUNT, &a.sign_public(), &w).is_err() && d.self_unwrap_key(ACCOUNT, &w).is_err());
}

#[test]
fn low_order_and_short_public_keys_are_refused() {
    for bad in [b64(&[0; 32]), b64(&[1; 31]), String::new(), "!".into()] {
        assert!(account_key().wrap_key(ACCOUNT, "p", &bad, "account", &[1; 32]).is_err());
    }
}

#[test]
fn prf_wrap_binds_everything() {
    let w = prf_wrap(ACCOUNT, "cred", &[8; 32], &account_key()).unwrap();
    assert_eq!(prf_unwrap(ACCOUNT, &[8; 32], &w).unwrap().to_bytes(), account_key().to_bytes());
    assert!(prf_unwrap("acc-2", &[8; 32], &w).is_err());
    assert!(prf_unwrap(ACCOUNT, &[9; 32], &w).is_err());
    assert!(prf_unwrap(ACCOUNT, &[8; 32], &PrfWrap { credential_id: "other".into(), ..w.clone() }).is_err());
    assert!(prf_unwrap(ACCOUNT, &[8; 32], &PrfWrap { sealed: flip(&w.sealed, 30), ..w }).is_err());
    assert!(prf_wrap(ACCOUNT, "cred", &[8; 31], &account_key()).is_err());
}

// ---- recovery ----

#[test]
fn recovery_words() {
    let (words, secret) = new_recovery_key();
    assert_eq!(words.split(' ').count(), 24);
    let messy = format!("\n {}\t", words.to_uppercase().replace(' ', "  \n"));
    assert_eq!(recovery_from_words(&messy).unwrap().to_bytes(), secret.to_bytes());
    assert_ne!(new_recovery_key().0, words);

    let zeros = "abandon ".repeat(23);
    recovery_from_words(&format!("{zeros}art")).unwrap();
    let twelve = format!("{}about", "abandon ".repeat(11)); // valid BIP-39, but too short
    for bad in [format!("{zeros}abandon"), format!("{zeros}arx"), zeros.clone(), format!("{zeros}art art"), twelve, String::new()] {
        assert!(matches!(recovery_from_words(&bad), Err(CryptoError::Recovery)));
    }
}

// ---- statements ----

#[test]
fn certs_and_revocations() {
    let a = account_key();
    let c = a.sign_cert(&cert());
    assert_eq!(verify_cert(&a.sign_public(), &c).unwrap(), cert());
    assert!(matches!(verify_cert(&AccountKey::generate().sign_public(), &c), Err(CryptoError::Signature)));
    let widened = SignedCert { cert: c.cert.replace("device", "agent"), ..c.clone() };
    assert!(matches!(verify_cert(&a.sign_public(), &widened), Err(CryptoError::Signature)));
    let spaced = SignedCert { cert: format!("{} ", c.cert), ..c };
    assert!(matches!(verify_cert(&a.sign_public(), &spaced), Err(CryptoError::Signature)), "the exact text is signed");

    let r = Revocation { account: ACCOUNT.into(), principal: "dev-1".into(), revoked_at: 5, log_seq: 4, log_hash: b64(&[4; 32]) };
    let s = a.sign_revocation(&r);
    assert_eq!(verify_revocation(&a.sign_public(), &s).unwrap(), r);
    let moved = SignedRevocation { revocation: s.revocation.replace("dev-1", "dev-2"), ..s };
    assert!(matches!(verify_revocation(&a.sign_public(), &moved), Err(CryptoError::Signature)));
}

#[test]
fn manifests() {
    let a = account_key();
    let signed = a.sign_manifest_v1(&manifest());
    assert_eq!(verify_signed_manifest(&a.sign_public(), &signed).unwrap(), manifest());
    let fails = |m: &SignedManifest| matches!(verify_signed_manifest(&a.sign_public(), m), Err(CryptoError::Signature));
    assert!(matches!(verify_signed_manifest(&AccountKey::generate().sign_public(), &signed), Err(CryptoError::Signature)));
    let edits: [fn(&mut Manifest); 9] = [
        |m| m.account.push('x'),
        |m| m.epoch += 1,
        |m| drop(m.certs.pop()),
        |m| m.revocations.push(b64(&[1; 32])),
        |m| drop(m.keys.get_mut("general").unwrap().pop()),
        |m| m.previous = Some(b64(&[2; 32])),
        |m| m.log_seq -= 1,
        |m| m.log_hash = b64(&[8; 32]),
        |m| m.issued_at += 1,
    ];
    for edit in edits {
        let mut m = manifest();
        edit(&mut m);
        assert!(fails(&SignedManifest { manifest: serde_json::to_string(&m).unwrap(), ..signed.clone() }));
    }
    assert!(fails(&SignedManifest { manifest: format!("{} ", signed.manifest), ..signed }), "the exact text is signed");
}

#[test]
fn malformed_manifests_are_refused_even_when_signed() {
    let a = account_key();
    let accepted = |edit: fn(&mut Manifest)| {
        let mut m = manifest();
        edit(&mut m);
        verify_signed_manifest(&a.sign_public(), &a.sign_manifest_v1(&m)).is_ok()
    };
    assert!(accepted(|_| {}));
    assert!(accepted(|m| (m.log_seq, m.log_hash) = (0, b64(&[0; 32]))));
    assert!(accepted(|m| (m.epoch, m.previous) = (1, None)));
    assert!(!accepted(|m| (m.epoch, m.previous) = (0, None)));
    assert!(!accepted(|m| m.epoch = 1), "the first has no previous");
    assert!(!accepted(|m| m.previous = None), "later ones have");
    assert!(!accepted(|m| m.previous = Some("AA".into())));
    assert!(!accepted(|m| drop(m.keys.insert("empty".into(), vec![]))));
    assert!(!accepted(|m| drop(m.keys.insert("bad".into(), vec!["AA".into()]))));
    assert!(!accepted(|m| m.keys.get_mut("general").unwrap().extend(key_ids(&[10]))), "a key used twice");
    assert!(!accepted(|m| m.keys.get_mut("general").unwrap().extend(key_ids(&[20]))), "a key shared by two collections");
    assert!(!accepted(|m| m.certs.reverse()));
    assert!(!accepted(|m| m.certs.push(m.certs.last().unwrap().clone())));
    assert!(!accepted(|m| m.revocations.push("AA".into())));
    assert!(!accepted(|m| m.log_seq = 0));
    assert!(!accepted(|m| m.log_hash = b64(&[0; 32])));
    assert!(!accepted(|m| m.log_hash = "x".into()));
}

#[test]
fn a_manifest_must_follow_the_last_one() {
    let a = account_key();
    let known = a.sign_manifest_v1(&manifest());
    let check = |steps: u64, edit: fn(&mut Manifest)| {
        let mut m = Manifest { epoch: 4 + steps, previous: Some(manifest_hash(&known)), ..manifest() };
        edit(&mut m);
        verify_next_manifest(&a.sign_public(), &known, &a.sign_manifest_v1(&m))
    };
    let refused = |steps, edit| matches!(check(steps, edit), Err(CryptoError::History));

    assert_eq!(verify_next_manifest(&a.sign_public(), &known, &known).unwrap(), manifest(), "unchanged");
    assert_eq!(check(1, |_| {}).unwrap().epoch, 5);
    let grown: fn(&mut Manifest) = |m| {
        m.certs.push(b64(&[0xff; 32]));
        m.certs.sort();
        m.revocations.push(b64(&[1; 32]));
        m.keys.get_mut("general").unwrap().extend(key_ids(&[13]));
        m.keys.insert("wearable_raw".into(), key_ids(&[30]));
        (m.log_seq, m.log_hash) = (9, b64(&[9; 32]));
    };
    check(1, grown).unwrap();
    check(3, grown).unwrap();
    check(3, |m| m.previous = Some(b64(&[2; 32]))).unwrap(); // cannot be checked over a gap

    assert!(refused(0, |m| m.issued_at += 1), "two manifests with one epoch");
    assert!(refused(1, |m| m.epoch = 3), "rollback");
    assert!(refused(1, |m| m.previous = Some(b64(&[2; 32]))));
    let never: [fn(&mut Manifest); 8] = [
        |m| m.account.push('x'),
        |m| drop(m.certs.pop()),
        |m| drop(m.keys.remove("sensitive")),
        |m| drop(m.keys.get_mut("general").unwrap().pop()),
        |m| m.keys.get_mut("general").unwrap()[2] = key_ids(&[13]).remove(0),
        |m| m.keys.get_mut("general").unwrap().swap(0, 1),
        |m| m.log_seq = 6,
        |m| m.log_hash = b64(&[8; 32]),
    ];
    for (i, edit) in never.into_iter().enumerate() {
        assert!(refused(1, edit) && refused(3, edit), "case {i}");
    }

    let with_revocation = a.sign_manifest_v1(&Manifest { revocations: vec![b64(&[1; 32])], ..manifest() });
    let without = a.sign_manifest_v1(&Manifest { epoch: 5, previous: Some(manifest_hash(&with_revocation)), ..manifest() });
    assert!(matches!(verify_next_manifest(&a.sign_public(), &with_revocation, &without), Err(CryptoError::History)), "a dropped revocation");

    let forged = AccountKey::generate().sign_manifest_v1(&Manifest { epoch: 5, previous: Some(manifest_hash(&known)), ..manifest() });
    assert!(matches!(verify_next_manifest(&a.sign_public(), &known, &forged), Err(CryptoError::Signature)));
}

#[test]
fn key_ids_name_one_key_and_reveal_none() {
    let k = collection_key();
    assert_eq!(k.key_id(), collection_key().key_id());
    assert_ne!(k.key_id(), CollectionKey::generate().key_id());
    for info in [&b"anamnesis/v1/key/record"[..], b"anamnesis/v1/key/blob"] {
        assert_ne!(k.key_id(), b64(&*derive(&k.0, info)));
    }
    assert_ne!(k.key_id(), b64(&k.0));
}

#[test]
fn hash_lists_ignore_order_and_duplicates() {
    let a = account_key();
    let certs: Vec<_> = (0..5).map(|n| a.sign_cert(&PrincipalCert { principal: format!("p{n}"), ..cert() })).collect();
    let mut shuffled: Vec<_> = certs.iter().rev().cloned().collect();
    shuffled.push(certs[2].clone());
    assert_eq!(cert_hashes(&certs), cert_hashes(&shuffled));
    assert_eq!(cert_hashes(&certs).len(), 5);
    assert_ne!(cert_hashes(&certs), cert_hashes(&certs[1..]));
    assert_eq!(cert_hash(&certs[0]), sha(certs[0].cert.as_bytes()));
    let r = a.sign_revocation(&Revocation { account: ACCOUNT.into(), principal: "p1".into(), revoked_at: 1, log_seq: 0, log_hash: b64(&[0; 32]) });
    assert_eq!(revocation_hashes(&[r.clone(), r.clone()]), [sha(r.revocation.as_bytes())]);
}

/// Unsigned garbage must fail on the signature, not in the parser.
#[test]
fn verification_comes_before_parsing() {
    let a = account_key();
    let garbage = SignedCert { cert: "{".into(), signature: b64(&[0; 64]) };
    assert!(matches!(verify_cert(&a.sign_public(), &garbage), Err(CryptoError::Signature)));
    let signed = SignedCert { signature: sign(&a.signing_secret(), &encode("anamnesis/v1/sig/cert", &[b"{"])), ..garbage };
    assert!(matches!(verify_cert(&a.sign_public(), &signed), Err(CryptoError::Invalid)));
}

#[test]
fn certs_with_unusable_keys_are_refused() {
    let a = account_key();
    let mut identity = [0; 32];
    identity[0] = 1;
    for (sign_public, kem_public) in [(b64(&identity), device().kem_public()), ("x".into(), device().kem_public()), (device().sign_public(), b64(&[1; 5]))] {
        let c = a.sign_cert(&PrincipalCert { sign_public, kem_public, ..cert() });
        assert!(matches!(verify_cert(&a.sign_public(), &c), Err(CryptoError::Invalid)));
    }
}

/// Accepted by lenient Ed25519 verification: the identity key with R = identity and S = 0.
#[test]
fn small_order_keys_are_refused() {
    let mut identity = [0; 32];
    identity[0] = 1;
    let mut signature = [0; 64];
    signature[0] = 1;
    assert!(verify(&b64(&identity), b"anything", &b64(&signature)).is_err());
}

#[test]
fn key_replacements_bind_every_field() {
    let recovery = device();
    let public = recovery.sign_public();
    let (old, new) = (account_key().sign_public(), new_account_key().sign_public());
    let m = new_account_key().sign_manifest_v1(&manifest());
    let signature = recovery.sign_key_replacement(ACCOUNT, &old, &new, &m).unwrap();
    verify_key_replacement(&public, ACCOUNT, &old, &new, &m, &signature).unwrap();

    let refused = |public: &str, account: &str, old: &str, new: &str, m: &SignedManifest, signature: &str| {
        matches!(verify_key_replacement(public, account, old, new, m, signature), Err(CryptoError::Signature))
    };
    let other = AccountKey::generate().sign_public();
    assert!(refused(&PrincipalSecret::generate().sign_public(), ACCOUNT, &old, &new, &m, &signature));
    assert!(refused(&public, "acc-2", &old, &new, &m, &signature));
    assert!(refused(&public, ACCOUNT, &other, &new, &m, &signature));
    assert!(refused(&public, ACCOUNT, &old, &other, &m, &signature));
    assert!(refused(&public, ACCOUNT, &new, &old, &m, &signature), "swapped keys");
    let changed = SignedManifest { manifest: format!("{} ", m.manifest), ..m.clone() };
    assert!(refused(&public, ACCOUNT, &old, &new, &changed, &signature), "the exact text is signed");
    assert!(refused(&public, ACCOUNT, &old, &new, &m, &flip(&signature, 9)));

    assert!(matches!(recovery.sign_key_replacement(ACCOUNT, &old, &old, &m), Err(CryptoError::Invalid)), "nothing replaced");
    assert!(verify_key_replacement(&public, ACCOUNT, &old, &old, &m, &signature).is_err());
    assert!(recovery.sign_key_replacement(ACCOUNT, "AA", &new, &m).is_err() && recovery.sign_key_replacement(ACCOUNT, &old, "!", &m).is_err());
}

/// The recovery key also signs login challenges, whose bytes a server chooses, and the account key
/// signs the same manifest. Neither signature authorises a replacement, nor the other way round.
#[test]
fn key_replacements_do_not_cross_domains() {
    let recovery = device();
    let public = recovery.sign_public();
    let (old, new) = (account_key().sign_public(), new_account_key().sign_public());
    let m = new_account_key().sign_manifest_v1(&manifest());
    let accepted = |signature: &str| verify_key_replacement(&public, ACCOUNT, &old, &new, &m, signature).is_ok();
    let bytes = replacement_bytes(ACCOUNT, &old, &new, &m).unwrap();
    let genuine = sign(&recovery.sign, &bytes);
    assert!(accepted(&genuine));

    assert!(!accepted(&recovery.sign_challenge(&b64(&bytes)).unwrap()));
    assert!(!accepted(&m.signature));
    for label in ["cert", "revocation", "manifest", "version", "tombstone", "login", "wrapped-key"] {
        let fields = [ACCOUNT.as_bytes(), &unb64(&old).unwrap(), &unb64(&new).unwrap(), &Sha256::digest(m.manifest.as_bytes())];
        assert!(!accepted(&sign(&recovery.sign, &encode(&format!("anamnesis/v1/sig/{label}"), &fields))), "{label}");
    }
    assert!(verify_challenge(&public, &b64(&bytes), &genuine).is_err());
    assert!(verify_signed_manifest(&public, &SignedManifest { signature: genuine, ..m.clone() }).is_err());
}

#[test]
fn login_challenges() {
    let challenge = b64(&[7; 32]);
    let signature = device().sign_challenge(&challenge).unwrap();
    verify_challenge(&device().sign_public(), &challenge, &signature).unwrap();
    assert!(verify_challenge(&device().sign_public(), &b64(&[6; 32]), &signature).is_err());
    assert!(verify_challenge(&PrincipalSecret::generate().sign_public(), &challenge, &signature).is_err());
    assert!(device().sign_challenge(&b64(&[7; 15])).is_err());
    assert!(device().sign_challenge("not base64!").is_err());
}

#[test]
fn tombstones_bind_every_field() {
    let t = sign_tombstone(ACCOUNT, "general", "rec-1", "dev-1", &device());
    let public = device().sign_public();
    verify_tombstone(&t, &public).unwrap();
    let mut bad = vec![t.clone(); 5];
    bad[0].account.push('x');
    bad[1].collection.push('x');
    bad[2].record.push('x');
    bad[3].author.push('x');
    bad[4].signature = flip(&t.signature, 40);
    for t in bad {
        assert!(matches!(verify_tombstone(&t, &public), Err(CryptoError::Signature)));
    }
}

/// The same key signs the same payload in two domains: neither signature works in the other.
#[test]
fn signatures_do_not_cross_domains() {
    let a = account_key();
    let public = a.sign_public();
    let cert_text = a.sign_cert(&cert()).cert;
    let as_cert = |signature: B64| verify_cert(&public, &SignedCert { cert: cert_text.clone(), signature });
    as_cert(a.sign_cert(&cert()).signature).unwrap();
    assert!(as_cert(sign(&a.signing_secret(), &encode("anamnesis/v1/sig/manifest", &[cert_text.as_bytes()]))).is_err());
    assert!(as_cert(sign(&a.signing_secret(), &encode("anamnesis/v1/sig/revocation", &[cert_text.as_bytes()]))).is_err());
    assert!(as_cert(sign(&a.signing_secret(), cert_text.as_bytes())).is_err());

    // A server that chooses the challenge cannot obtain a signature for anything else.
    let d = device();
    let v = seal_version(header(), &collection_key(), &d, b"x").unwrap();
    let message = VersionHeader::from(&v).signing_bytes(&unb64(&v.ciphertext).unwrap());
    let signature = d.sign_challenge(&b64(&message)).unwrap();
    assert!(verify_version(&SealedVersion { signature, ..v.clone() }, &d.sign_public()).is_err());
    let message = tombstone_bytes(ACCOUNT, "general", "rec-1", "dev-1");
    let signature = d.sign_challenge(&b64(&message)).unwrap();
    let t = Tombstone { account: ACCOUNT.into(), collection: "general".into(), record: "rec-1".into(), author: "dev-1".into(), signature };
    assert!(verify_tombstone(&t, &d.sign_public()).is_err());
}

// ---- log ----

#[test]
fn chain_survives_a_purge() {
    let versions: Vec<_> = (0..3u32)
        .map(|n| {
            let h = VersionHeader { version: n + 1, version_id: format!("ver-{n}"), ..header() };
            LogItem::Version { sealed: seal_version(h, &collection_key(), &device(), b"x").unwrap() }
        })
        .collect();
    let deleted = LogItem::Deleted { tombstone: sign_tombstone(ACCOUNT, "general", "rec-1", "dev-1", &device()) };
    let chain = |items: &[LogItem]| {
        items.iter().fold(None, |prev: Option<B64>, item| Some(chain_hash(prev.as_deref(), &item_digest(item).unwrap()).unwrap()))
    };
    let mut log = versions.clone();
    log.push(deleted);
    let before = chain(&log);
    for item in &mut log {
        if let LogItem::Version { sealed } = item {
            *item = LogItem::Purged { purged: purged(sealed) };
        }
    }
    assert_eq!(chain(&log), before);

    log.swap(0, 1);
    assert_ne!(chain(&log), before, "order matters");
    log.swap(0, 1);
    assert_ne!(chain(&log[1..]), before, "a dropped entry shows");
    if let LogItem::Purged { purged } = &mut log[0] {
        purged.record = "rec-2".into(); // relabelling a purge now breaks the chain
    }
    assert_ne!(chain(&log), before);
    assert!(chain_hash(Some("short"), &sha(b"")).is_err());
}

#[test]
fn purged_versions_still_prove_their_author_and_header() {
    let v = seal_version(header(), &collection_key(), &device(), b"text").unwrap();
    let public = device().sign_public();
    let p = purged(&v);
    verify_purged(&p, &public).unwrap();
    assert!(matches!(verify_purged(&p, &PrincipalSecret::generate().sign_public()), Err(CryptoError::Signature)));
    for t in tampered(&v) {
        assert!(matches!(verify_purged(&purged(&t), &public), Err(CryptoError::Signature)), "{t:?}");
    }
    let short = PurgedVersion { ciphertext_sha256: "AA".into(), ..p.clone() };
    assert!(verify_purged(&short, &public).is_err() && item_digest(&LogItem::Purged { purged: short }).is_err());
    let json = serde_json::to_string(&LogItem::Purged { purged: p.clone() }).unwrap();
    assert_eq!(serde_json::from_str::<LogItem>(&json).unwrap(), LogItem::Purged { purged: p });
}

#[test]
fn the_first_link_uses_a_zero_hash() {
    let digest = sha(b"x");
    assert_eq!(chain_hash(None, &digest).unwrap(), chain_hash(Some(&b64(&[0; 32])), &digest).unwrap());
}

// ---- blobs ----

#[test]
fn blobs_bind_account_id_and_key() {
    let k = collection_key();
    let sealed = seal_blob(ACCOUNT, "b1", &k, b"scan").unwrap();
    assert_eq!(open_blob(ACCOUNT, "b1", &k, &sealed).unwrap(), b"scan");
    assert!(open_blob("acc-2", "b1", &k, &sealed).is_err());
    assert!(open_blob(ACCOUNT, "b2", &k, &sealed).is_err());
    assert!(open_blob(ACCOUNT, "b1", &CollectionKey::generate(), &sealed).is_err());
    for at in [0, 1, 25, sealed.len() - 1] {
        let mut bad = sealed.clone();
        bad[at] ^= 1;
        assert!(open_blob(ACCOUNT, "b1", &k, &bad).is_err());
    }
    assert!(open_blob(ACCOUNT, "b1", &k, &sealed[..sealed.len() - 1]).is_err());
}

#[test]
fn the_largest_blob_fits_the_upload_limit() {
    let data = vec![1; MAX_PLAINTEXT];
    let sealed = seal_blob(ACCOUNT, "b", &collection_key(), &data).unwrap();
    assert_eq!(sealed.len(), 64 << 20);
    assert!(open_blob(ACCOUNT, "b", &collection_key(), &sealed).unwrap() == data);
    assert!(seal_blob(ACCOUNT, "b", &collection_key(), &vec![1; MAX_PLAINTEXT + 1]).is_err());
}

// ---- pairing ----

#[test]
fn pairing_codes() {
    let (s, k) = (device().sign_public(), device().kem_public());
    let code = pairing_code(PrincipalKind::Agent, &s, &k);
    assert_eq!(code.split('-').map(str::len).collect::<Vec<_>>(), [4; 4]);
    let matches = |typed: &str| pairing_code_matches(typed, PrincipalKind::Agent, &s, &k);
    assert!(matches(&code) && matches(&code.to_lowercase().replace('-', " ")));
    assert!(!matches(&code[..7]), "the prefix alone is not enough");
    assert!(!matches(""));
    assert!(!pairing_code_matches(&code, PrincipalKind::Device, &s, &k));
    assert!(!pairing_code_matches(&code, PrincipalKind::Agent, &k, &s));
    assert!(!pairing_code_matches(&code, PrincipalKind::Agent, &s, &PrincipalSecret::generate().kem_public()));
    assert_eq!(pairing_prefix(&code).unwrap(), code.replace('-', "")[..6]);
    assert_eq!(normalize_pairing_code("oOiI-lL00-ABCD-EFGH").unwrap(), "00111100ABCDEFGH");
    assert!(normalize_pairing_code("U234-5678-9ABC-DEFG").is_none());
    assert!(normalize_pairing_code("é234-5678-9ABC-DEF").is_none());
}

#[test]
fn fingerprints() {
    let one = account_fingerprint(&account_key().sign_public());
    assert_eq!(one.split(' ').count(), 6);
    assert_ne!(one, account_fingerprint(&AccountKey::generate().sign_public()));
}

#[test]
fn secrets_stay_out_of_debug() {
    assert_eq!(format!("{:?} {:?} {:?}", account_key(), collection_key(), device()), "AccountKey(redacted) CollectionKey(redacted) PrincipalSecret(redacted)");
}

#[test]
fn principal_bytes_round_trip() {
    let s = PrincipalSecret::generate();
    let again = PrincipalSecret::from_bytes(s.to_bytes());
    assert_eq!((s.sign_public(), s.kem_public()), (again.sign_public(), again.kem_public()));
}

// ---- hostile input ----

/// Half free text, half base64url of random bytes, so that decoding often succeeds.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![any::<String>(), proptest::collection::vec(any::<u8>(), 0..160).prop_map(|b| b64(&b)), any::<[u8; 32]>().prop_map(|b| b64(&b)), any::<[u8; 64]>().prop_map(|b| b64(&b))]
}

proptest! {
    #[test]
    fn hostile_text_never_panics(a in text(), b in text(), c in text(), d in text()) {
        let secret = device();
        let w = WrappedKey { principal: a.clone(), purpose: b.clone(), sealed: c.clone() };
        prop_assert!(secret.unwrap_signed_key(&d, &a, &w).is_err());
        prop_assert!(secret.self_unwrap_key(&d, &w).is_err());
        let copy = WrappedKey { principal: ACCOUNT_PRINCIPAL.into(), purpose: format!("collection:{b}"), sealed: c.clone() };
        prop_assert!(account_key().unwrap_collection_key(&d, &w).is_err() && account_key().unwrap_collection_key(&d, &copy).is_err());
        let p = PrfWrap { credential_id: b.clone(), sealed: c.clone() };
        prop_assert!(prf_unwrap(&a, d.as_bytes(), &p).is_err());
        let s = SignedCert { cert: b.clone(), signature: c.clone() };
        prop_assert!(verify_cert(&a, &s).is_err());
        let r = SignedRevocation { revocation: b.clone(), signature: c.clone() };
        prop_assert!(verify_revocation(&a, &r).is_err());
        let m = SignedManifest { manifest: b.clone(), signature: c.clone() };
        prop_assert!(verify_signed_manifest(&a, &m).is_err() && verify_next_manifest(&a, &m, &m).is_err());
        let p = PurgedVersion { ciphertext_sha256: c.clone(), signature: d.clone(), ..purged(&seal_version(header(), &collection_key(), &secret, b"").unwrap()) };
        prop_assert!(verify_purged(&p, &a).is_err() && verify_purged(&p, &secret.sign_public()).is_err());
        let _ = item_digest(&LogItem::Purged { purged: p });
        prop_assert!(verify_key_replacement(&a, &b, &c, &d, &m, &c).is_err());
        let _ = secret.sign_key_replacement(&a, &b, &c, &m);
        prop_assert!(verify_challenge(&a, &b, &c).is_err());
        prop_assert!(recovery_from_words(&a).is_err());
        let _ = (secret.sign_challenge(&a), account_key().wrap_key(&a, &b, &c, &d, &[0; 32]), chain_hash(Some(&a), &b));
        let _ = (pairing_code(PrincipalKind::Device, &a, &b), normalize_pairing_code(&a), pairing_prefix(&b), account_fingerprint(&a));
        let v = SealedVersion { ciphertext: c.clone(), signature: d.clone(), ..seal_version(header(), &collection_key(), &secret, b"").unwrap() };
        prop_assert!(open_version(&v, &collection_key(), &a).is_err());
        prop_assert!(open_version(&v, &collection_key(), &secret.sign_public()).is_err());
        let _ = item_digest(&LogItem::Version { sealed: v });
        let t = Tombstone { account: a.clone(), collection: b, record: c, author: a.clone(), signature: d };
        prop_assert!(verify_tombstone(&t, &a).is_err());
        let _ = item_digest(&LogItem::Deleted { tombstone: t });
    }

    /// Correctly signed and encrypted, but the inner bytes are hostile.
    #[test]
    fn hostile_sealed_bytes_never_panic(raw in proptest::collection::vec(any::<u8>(), 0..200)) {
        prop_assert!(open_blob(ACCOUNT, "b", &collection_key(), &raw).is_err());
        prop_assert!(unpad(Padding::Version, &raw).is_err());
        let h = header();
        let signature = sign(&device().sign, &h.signing_bytes(&raw));
        let mut v = seal_version(h, &collection_key(), &device(), b"").unwrap();
        v.ciphertext = b64(&raw);
        v.signature = signature;
        prop_assert!(open_version(&v, &collection_key(), &device().sign_public()).is_err());
    }

    #[test]
    fn padding_round_trips(data in proptest::collection::vec(any::<u8>(), 0..5000)) {
        for p in [Padding::Version, Padding::Blob] {
            let padded = pad(p, &data).unwrap();
            prop_assert_eq!(padded.len() + OVERHEAD - LEN, bucket(p, data.len()).unwrap());
            prop_assert_eq!(unpad(p, &padded).unwrap(), data.clone());
        }
    }

    #[test]
    fn buckets_are_monotone_and_tight(len in 0..MAX_PLAINTEXT) {
        for p in [Padding::Version, Padding::Blob] {
            let size = bucket(p, len).unwrap();
            prop_assert!(size >= len + OVERHEAD && size <= MAX_SEALED);
            prop_assert!(bucket(p, len.saturating_sub(1)).unwrap() <= size);
            prop_assert_eq!(bucket(p, size - OVERHEAD).unwrap(), size);
        }
        let blob = bucket(Padding::Blob, len).unwrap();
        prop_assert!(blob == 64 << 10 || (blob - len - OVERHEAD) * 8 <= len + OVERHEAD);
    }

    #[test]
    fn encoding_is_injective(a in proptest::collection::vec("[ab]{0,3}", 3), b in proptest::collection::vec("[ab]{0,3}", 3)) {
        let e = |v: &[String]| encode("l", &v.iter().map(String::as_bytes).collect::<Vec<_>>());
        prop_assert_eq!(e(&a) == e(&b), a == b);
    }
}
