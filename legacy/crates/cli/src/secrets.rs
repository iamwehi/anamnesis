//! Where the agent's keys live: the OS keychain, or files readable only by this user.
use anamnesis_client::SecureStore;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

type R<T> = Result<T, String>;
const SERVICE: &str = "anamnesis-cli";

struct Keychain {
    /// Tells apart several data folders on one computer.
    folder: String,
}
impl Keychain {
    /// None when there is no such entry. Runs on a thread of its own: on Linux the keychain library
    /// may not block inside an async runtime.
    fn run<T: Send>(&self, name: &str, f: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send) -> R<Option<T>> {
        let user = format!("{}:{name}", self.folder);
        let work = move || keyring::Entry::new(SERVICE, &user).and_then(f);
        match std::thread::scope(|s| s.spawn(work).join()) {
            Ok(Ok(v)) => Ok(Some(v)),
            Ok(Err(keyring::Error::NoEntry)) => Ok(None),
            // The error itself is not shown: some kinds carry the stored bytes.
            _ => Err("the keychain is locked, missing or refused access".into()),
        }
    }
    fn works(&self) -> bool {
        let test = b"test".as_slice();
        self.set("test", test).is_ok() && self.get("test").is_ok_and(|v| v.as_deref() == Some(test)) && self.remove("test").is_ok()
    }
}
impl SecureStore for Keychain {
    fn get(&self, name: &str) -> R<Option<Vec<u8>>> {
        self.run(name, |e| e.get_secret())
    }
    fn set(&self, name: &str, value: &[u8]) -> R<()> {
        self.run(name, |e| e.set_secret(value))?.ok_or_else(|| "the keychain did not keep a key".into())
    }
    fn remove(&self, name: &str) -> R<()> {
        self.run(name, |e| e.delete_credential()).map(|_| ())
    }
}

struct Files(PathBuf);
impl Files {
    fn path(&self, name: &str) -> R<PathBuf> {
        let ok = !name.is_empty() && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if ok { Ok(self.0.join(name)) } else { Err("a key has an unusable name".into()) }
    }
}
/// Creates a folder that only this user can open.
fn private_folder(path: &Path) -> R<()> {
    let failed = |e: std::io::Error| format!("the data folder cannot be used ({})", e.kind());
    fs::create_dir_all(path).map_err(failed)?;
    #[cfg(unix)]
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(failed)?;
    Ok(())
}
impl SecureStore for Files {
    fn get(&self, name: &str) -> R<Option<Vec<u8>>> {
        match fs::read(self.path(name)?) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("a key file cannot be read ({})", e.kind())),
        }
    }
    fn set(&self, name: &str, value: &[u8]) -> R<()> {
        let path = self.path(name)?;
        private_folder(&self.0)?;
        let new = self.0.join(format!(".new-{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            let _ = fs::remove_file(&new);
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&new)?;
            file.write_all(value)?;
            file.sync_all()?;
            fs::rename(&new, &path)
        };
        write().map_err(|e| format!("a key file cannot be written ({})", e.kind()))
    }
    fn remove(&self, name: &str) -> R<()> {
        match fs::remove_file(self.path(name)?) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("a key file cannot be removed ({})", e.kind())),
            _ => Ok(()),
        }
    }
}

pub const FILE_WARNING: &str = "This computer's keychain is not used. The agent's keys are in a file that any program running as this user can read.";

/// The store, and whether it is files. Chosen once and remembered, so that a locked keychain is an error
/// and never a silent new start.
pub fn open(data_dir: &Path) -> R<(Arc<dyn SecureStore>, bool)> {
    private_folder(data_dir)?;
    let marker = data_dir.join("key-store");
    let folder = fs::canonicalize(data_dir).map_err(|e| format!("the data folder cannot be used ({})", e.kind()))?;
    let keychain = Keychain { folder: folder.to_string_lossy().into_owned() };
    let in_files = match fs::read_to_string(&marker) {
        Ok(s) if s.trim() == "file" => true,
        Ok(s) if s.trim() == "keychain" => false,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let asked = std::env::var("ANAMNESIS_KEY_STORE").is_ok_and(|v| v == "file");
            let in_files = asked || !keychain.works();
            fs::write(&marker, if in_files { "file" } else { "keychain" }).map_err(|e| format!("the data folder cannot be written ({})", e.kind()))?;
            in_files
        }
        _ => return Err("the file key-store in the data folder is damaged".into()),
    };
    Ok(if in_files { (Arc::new(Files(data_dir.join("keys"))), true) } else { (Arc::new(keychain), false) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_files_are_private_and_names_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let store = Files(dir.path().join("keys"));
        assert_eq!(store.get("a").unwrap(), None);
        store.set("a", b"one").unwrap();
        store.set("a", b"two").unwrap();
        assert_eq!(store.get("a").unwrap().unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.path().join("keys/a")).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(dir.path().join("keys")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert!(store.set("../b", b"x").is_err() && store.get("").is_err());
        store.remove("a").unwrap();
        store.remove("a").unwrap();
        assert_eq!(store.get("a").unwrap(), None);
    }
}
