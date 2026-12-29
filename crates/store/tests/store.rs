use hl_crypto::{Secret, entry::Entry};
use hl_store::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

fn entry(seq: u64, body: &[u8]) -> StoredEntry {
    let e = Entry { header: seq.to_be_bytes().to_vec(), signature: [1; 64], body: Some(body.to_vec()) };
    StoredEntry { log: [2; 16], seq, entry: e, sent: false }
}
const V: [u8; 16] = [1; 16];

#[test]
fn the_file_is_encrypted_private_and_needs_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let key = Secret::new([7; 32]);
    let marker = b"MARKER-STRING-IN-PLAINTEXT";
    let mut db = Database::create(&data, &key, |tx| tx.set_meta("x", marker)).unwrap();
    db.write::<_, Error>(|tx| tx.add_entry(&V, &entry(0, marker))).unwrap();
    for f in std::fs::read_dir(&data).unwrap() {
        let f = f.unwrap();
        let bytes = std::fs::read(f.path()).unwrap();
        assert!(!bytes.windows(marker.len()).any(|w| w == marker), "{:?}", f.path());
        assert!(!bytes.starts_with(b"SQLite format 3"));
        #[cfg(unix)]
        assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{:?}", f.path());
    }
    #[cfg(unix)]
    assert_eq!(data.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    drop(db);
    assert!(matches!(Database::open(&data, &Secret::new([8; 32])), Err(Error::WrongKey)));
    assert!(matches!(Database::create(&data, &key, |_| Ok(())), Err(Error::Exists)));
    let mut db = Database::open(&data, &key).unwrap();
    assert_eq!(db.read::<_, Error>(|tx| tx.meta("x")).unwrap().unwrap(), marker);
}

#[test]
fn a_position_is_used_once_and_without_gaps() {
    let mut db = Database::in_memory(|_| Ok(())).unwrap();
    db.write::<_, Error>(|tx| {
        tx.add_entry(&V, &entry(0, b"a"))?;
        assert!(matches!(tx.add_entry(&V, &entry(0, b"b")), Err(Error::Position)));
        assert!(matches!(tx.add_entry(&V, &entry(2, b"b")), Err(Error::Position)));
        tx.add_entry(&V, &entry(1, b"b"))
    })
    .unwrap();
    // A failed transaction leaves nothing.
    let failed = db.write::<(), Error>(|tx| {
        tx.add_entry(&V, &entry(2, b"c"))?;
        Err(Error::Position)
    });
    assert!(failed.is_err());
    assert_eq!(db.read::<_, Error>(|tx| tx.entries(&V)).unwrap().len(), 2);
}

#[test]
fn key_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = KeyFile(dir.path().join("key"));
    assert!(matches!(file.load(), Err(Error::KeyMissing)));
    let secret = DeviceSecret { database: Secret::new([1; 32]), unlocker: Secret::new([2; 32]) };
    file.save(&secret).unwrap();
    assert!(file.save(&secret).is_err(), "never replaced");
    assert_eq!(file.load().unwrap().unlocker.expose(), &[2; 32]);
    #[cfg(unix)]
    assert_eq!(file.0.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn files_of_another_kind_or_version() {
    for bytes in [&b""[..], b"{}", b"[]", b"{\"format\":\"hl-recovery-v1\"}", b"{\"format\":5}"] {
        assert!(RecoveryFile::decode(bytes).is_err());
        assert!(Backup::decode(bytes).is_err());
    }
    let newer = b"{\"format\":\"hl-recovery-v2\"}";
    assert!(matches!(RecoveryFile::decode(newer), Err(Error::NewerVersion)));
    assert!(Backup::decode(&Backup::default().encode()).is_ok());
}
