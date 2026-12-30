use crate::{Error, Result, secrets::write_new};
use hl_crypto::{Hash, Secret, admin::SignedAdmin, entry::Entry};
use hl_schema::{Read, Value, cbor};
use std::{fs, path::Path};
use zeroize::Zeroizing;

const BACKUP: &str = "hl-backup-v1";
const RECOVERY: &str = "hl-recovery-v1";

/// Everything needed to start again, together with an unlocker. Holds no plaintext and no key.
#[derive(Default)]
pub struct Backup {
    pub account_log: Vec<SignedAdmin>,
    /// Logs of the other members. Without them the vault logs could not be checked.
    pub other_account_logs: Vec<Vec<SignedAdmin>>,
    pub vault_logs: Vec<Vec<SignedAdmin>>,
    pub entries: Vec<Entry>,
}

fn log_value(log: &[SignedAdmin]) -> Value {
    cbor::array(log.iter().map(SignedAdmin::to_value))
}
fn read_log(v: &Value) -> Result<Vec<SignedAdmin>> {
    v.as_list()?.iter().map(|e| Ok(SignedAdmin::from_value(e)?)).collect()
}

impl Backup {
    pub fn encode(&self) -> Vec<u8> {
        cbor::encode(&cbor::map([
            ("format", cbor::text(BACKUP)),
            ("account_log", log_value(&self.account_log)),
            ("other_account_logs", cbor::array(self.other_account_logs.iter().map(|l| log_value(l)))),
            ("vault_logs", cbor::array(self.vault_logs.iter().map(|l| log_value(l)))),
            ("entries", cbor::array(self.entries.iter().map(Entry::to_value))),
        ]))
    }
    /// Checks the shape only. Restoring checks every chain and signature.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let v = cbor::decode(bytes)?;
        check_format(v.get("format").and_then(Value::as_text), BACKUP)?;
        let logs = |v: &Value| v.as_list()?.iter().map(read_log).collect::<Result<_>>();
        Ok(Self {
            account_log: read_log(v.need("account_log")?)?,
            other_account_logs: v.get("other_account_logs").map(logs).transpose()?.unwrap_or_default(),
            vault_logs: logs(v.need("vault_logs")?)?,
            entries: v.need("entries")?.as_list()?.iter().map(|e| Ok(Entry::from_value(e)?)).collect::<Result<_>>()?,
        })
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        write_new(path, &self.encode())
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::decode(&fs::read(path)?)
    }
}

fn check_format(found: Option<&str>, expected: &str) -> Result<()> {
    let family = expected.trim_end_matches(|c: char| c.is_ascii_digit());
    match found {
        Some(f) if f == expected => Ok(()),
        Some(f) if f.starts_with(family) => Err(Error::NewerVersion),
        _ => Err(Error::Invalid("this is another kind of file")),
    }
}

/// Opens everything. Anyone who has this file and a backup can read the records.
pub struct RecoveryFile {
    pub account: Hash,
    pub secret: Secret,
}

impl RecoveryFile {
    pub fn save(&self, path: &Path) -> Result<()> {
        write_new(path, self.encode().as_bytes())
    }
    pub fn encode(&self) -> Zeroizing<String> {
        let secret = Zeroizing::new(hex::encode(self.secret.expose()));
        let account = hex::encode(self.account);
        Zeroizing::new(format!(
            "{{\n  \"format\": \"{RECOVERY}\",\n  \"account\": \"{account}\",\n  \"secret\": \"{}\"\n}}\n",
            *secret
        ))
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::decode(&Zeroizing::new(fs::read(path)?))
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        fn unhex(s: Option<&str>) -> Result<Zeroizing<Vec<u8>>> {
            let s = s.ok_or(Error::Invalid("this is another kind of file"))?;
            hex::decode(s).map(Zeroizing::new).map_err(|_| Error::Invalid("damaged"))
        }
        let mut v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid("not JSON"))?;
        check_format(v["format"].as_str(), RECOVERY)?;
        // Taken out, so that it is wiped.
        let secret = match v["secret"].take() {
            serde_json::Value::String(s) => Some(Zeroizing::new(s)),
            _ => None,
        };
        let account = unhex(v["account"].as_str())?;
        Ok(Self {
            account: account.as_slice().try_into().map_err(|_| Error::Invalid("damaged"))?,
            secret: Secret::from_slice(&unhex(secret.as_ref().map(|s| s.as_str()))?)?,
        })
    }
}
