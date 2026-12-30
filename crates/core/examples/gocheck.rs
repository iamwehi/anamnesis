//! The Rust side of `tools/gocheck`: seals keys and entries for the Go program, and opens what it sealed.
//!
//!     cargo run -p hl-core --example gocheck seal > FILE
//!     cargo run -p hl-core --example gocheck open < FILE
use hl_core::{AppRequest, Secret, SystemRandom};
use hl_crypto::{
    Random,
    entry::{self, Entry, Position},
    files::{self, FileKey},
    keys,
    seal::{Purpose, open, seal},
    sha256,
};
use hl_schema::{Id, cbor};
use serde_json::{Value as Json, json};
use std::{env, error::Error, io};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const EPOCH: u32 = 2;
const COLLECTION: &str = "symptoms";

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some("seal") => println!("{}", sealed(&mut SystemRandom)?),
        Some("open") => {
            check(&serde_json::from_reader(io::stdin())?)?;
            println!("Rust opened everything");
        }
        _ => return Err("gocheck seal | open".into()),
    }
    Ok(())
}

fn sealed(random: &mut dyn Random) -> Result<Json> {
    let mut secret = || Secret::random(random);
    let (unlocker_secret, account_key, vault_key, old) = (secret()?, secret()?, secret()?, secret()?);
    let mut vault = Id::default();
    random.fill(&mut vault)?;
    let me = keys::unlocker(&unlocker_secret);
    let key = keys::collection_key(&vault_key, &vault, COLLECTION, EPOCH);
    let kem = me.kem.public();
    let app = Purpose::AppKey { vault: &vault, epoch: EPOCH, collection: COLLECTION };
    let event = cbor::encode(&cbor::array([cbor::text("Grüße aus Rust"), cbor::uint(1 << 40)]));
    let entry = entry::seal(Position { log: vault, seq: 300, prev: [9; 32] }, &key, &me.sign, &event, random)?;
    let file: Vec<u8> = (0..150_000u32).map(|i| (i % 251) as u8).collect();
    let (blob, file_key) = files::encrypt(&file, random)?;
    let link = AppRequest {
        name: "Rust check".into(),
        server: "https://example.org".into(),
        sign_pk: me.sign.public(),
        kem_pk: kem.clone(),
        collections: ["notes", "symptoms"].map(str::to_owned).into(),
        write: true,
    };
    Ok(json!({
        "unlocker_secret": hex::encode(unlocker_secret.expose()),
        "account_key": hex::encode(account_key.expose()),
        "vault_key": hex::encode(vault_key.expose()),
        "old_vault_key": hex::encode(old.expose()),
        "vault": hex::encode(vault),
        "epoch": EPOCH,
        "collection": COLLECTION,
        "sealed_account_key": hex::encode(seal(&kem, &Purpose::AccountKey { epoch: EPOCH }, &account_key, random)?),
        "sealed_vault_key": hex::encode(seal(
            &keys::account_kem(&account_key).public(),
            &Purpose::VaultKey { vault: &vault, epoch: EPOCH },
            &vault_key,
            random,
        )?),
        "sealed_collection_key": hex::encode(seal(&kem, &app, &key, random)?),
        "chain": hex::encode(keys::chain(&keys::vault_chain_key(&vault_key, &vault), &vault, EPOCH, &old, random)?),
        "event": hex::encode(event),
        "header": hex::encode(entry.header),
        "signature": hex::encode(entry.signature),
        "body": hex::encode(entry.body.unwrap_or_default()),
        "file": hex::encode(file),
        "file_key": hex::encode(file_key.key.expose()),
        "blob": hex::encode(blob),
        "link": link.link(),
    }))
}

fn check(v: &Json) -> Result<()> {
    let bytes = |name: &str| -> Result<Vec<u8>> { Ok(hex::decode(v[name].as_str().ok_or(name)?)?) };
    let secret = |name: &str| -> Result<Secret> { Ok(Secret::from_slice(&bytes(name)?)?) };
    let same = |name: &str, ours: &[u8], theirs: &[u8]| -> Result<()> {
        if ours == theirs { Ok(()) } else { Err(format!("{name}: something else came out").into()) }
    };
    let epoch = v["epoch"].as_u64().ok_or("epoch")?.try_into()?;
    let collection = v["collection"].as_str().ok_or("collection")?;
    let vault: Id = bytes("vault")?.as_slice().try_into()?;
    let (account_key, vault_key) = (secret("account_key")?, secret("vault_key")?);
    let me = keys::unlocker(&secret("unlocker_secret")?);
    let key = keys::collection_key(&vault_key, &vault, collection, epoch);

    let opened = open(&me.kem, &Purpose::AccountKey { epoch }, &bytes("sealed_account_key")?)?;
    same("account key", opened.expose(), account_key.expose())?;
    let purpose = Purpose::VaultKey { vault: &vault, epoch };
    let opened = open(&keys::account_kem(&account_key), &purpose, &bytes("sealed_vault_key")?)?;
    same("vault key", opened.expose(), vault_key.expose())?;
    let purpose = Purpose::AppKey { vault: &vault, epoch, collection };
    let opened = open(&me.kem, &purpose, &bytes("sealed_collection_key")?)?;
    same("collection key", opened.expose(), key.expose())?;
    let opened = keys::open_chain(&keys::vault_chain_key(&vault_key, &vault), &vault, epoch, &bytes("chain")?)?;
    same("chain", opened.expose(), secret("old_vault_key")?.expose())?;

    let signature = bytes("signature")?.as_slice().try_into()?;
    let entry = Entry { header: bytes("header")?, signature, body: Some(bytes("body")?) };
    let header = entry::Header::decode(&entry.header)?;
    entry.verify_signature(&me.sign.public())?;
    entry.verify_body(&header)?;
    same("key ID", &header.key_id, &keys::key_id(&key))?;
    same("entry", &entry::open_body(&header, &bytes("body")?, &key)?, &bytes("event")?)?;

    let file = bytes("file")?;
    let file_key = FileKey { key: secret("file_key")?, size: file.len() as u64, sha256: sha256(&file) };
    same("file", &files::decrypt(&bytes("blob")?, &file_key)?, &file)?;

    let link = AppRequest::read(v["link"].as_str().ok_or("link")?)?;
    same("link", &link.sign_pk, &me.sign.public())?;
    same("link", &link.kem_pk, &me.kem.public())
}
