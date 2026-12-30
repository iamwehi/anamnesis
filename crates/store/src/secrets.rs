use crate::{Error, Result};
use hl_crypto::Secret;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

/// The database key and the device's unlocker secret: one item of 64 bytes.
#[derive(Clone)]
pub struct DeviceSecret {
    pub database: Secret,
    pub unlocker: Secret,
}

impl DeviceSecret {
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new([&self.database.expose()[..], self.unlocker.expose()].concat())
    }
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let (database, unlocker) = bytes.split_at_checked(32).ok_or(Error::Invalid("the stored key is damaged"))?;
        Ok(Self { database: Secret::from_slice(database)?, unlocker: Secret::from_slice(unlocker)? })
    }
}

/// Where the 64 bytes are kept. Phones bring their own: the Keychain, or a file wrapped by the Android Keystore.
pub trait SecretStore: Send + Sync {
    /// `Err(KeyMissing)` if there is none.
    fn load(&self) -> Result<DeviceSecret>;
    /// Never replaces a secret: it may be the only key to somebody's data.
    fn save(&self, secret: &DeviceSecret) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// The system keyring. Every database has its own item, so a new one cannot overwrite the key of an old one.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub struct Keyring {
    id_file: PathBuf,
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl Keyring {
    pub fn new(directory: &Path) -> Self {
        Self { id_file: directory.join("keyring-item") }
    }
    fn entry(&self, id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new("hl health record", id.trim()).map_err(|_| Error::NoKeyring)
    }
    fn id(&self) -> Result<String> {
        fs::read_to_string(&self.id_file).map_err(|_| Error::KeyMissing)
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl SecretStore for Keyring {
    fn load(&self) -> Result<DeviceSecret> {
        match self.entry(&self.id()?)?.get_secret() {
            Ok(bytes) => DeviceSecret::from_bytes(&Zeroizing::new(bytes)),
            Err(keyring::Error::NoEntry) => Err(Error::KeyMissing),
            Err(_) => Err(Error::NoKeyring),
        }
    }
    fn save(&self, secret: &DeviceSecret) -> Result<()> {
        // A hash, so the item's name says nothing about the key.
        let id = hex::encode(&hl_crypto::h("hl/keyring-item", secret.database.expose())[..16]);
        let item = self.entry(&id)?;
        item.set_secret(&secret.to_bytes()).map_err(|_| Error::NoKeyring)?;
        // Never over an existing pointer: it may be the only way to the key of another database.
        write_new(&self.id_file, id.as_bytes()).inspect_err(|_| drop(item.delete_credential()))
    }
    fn delete(&self) -> Result<()> {
        match self.entry(&self.id()?)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(Error::NoKeyring),
        }
    }
}

/// Only with `--key-file`: whoever can read this file and the database can read everything.
pub struct KeyFile(pub PathBuf);

impl SecretStore for KeyFile {
    fn load(&self) -> Result<DeviceSecret> {
        let mut bytes = Zeroizing::new(Vec::new());
        match fs::File::open(&self.0) {
            Ok(file) => file.take(65).read_to_end(&mut bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::KeyMissing),
            Err(e) => return Err(e.into()),
        };
        DeviceSecret::from_bytes(&bytes)
    }
    fn save(&self, secret: &DeviceSecret) -> Result<()> {
        write_new(&self.0, &secret.to_bytes())
    }
    fn delete(&self) -> Result<()> {
        Ok(fs::remove_file(&self.0)?)
    }
}

/// Creates a file only its owner can read. Refuses to replace one.
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Error::FileExists(path.into()),
        _ => e.into(),
    })?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    if written.is_err() {
        // A file that ends in the middle must not look like a finished backup.
        let _ = fs::remove_file(path);
    }
    written?;
    sync_directory(path)
}

/// The name of a new file survives a power loss only if its directory was written too.
pub(crate) fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    if let Some(directory) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
