//! Replayed logs. A cached state is used only if its last entry is still the stored one at that place.
use crate::{
    Failure, Server,
    storage::{Result, Storage, Tx},
};
use hl_account::{Account, AccountSource, Vault};
use hl_crypto::{Hash, admin::SignedAdmin};
use hl_schema::Id;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

/// More than this many are forgotten and read again.
const MAX: usize = 10_000;

#[derive(Default)]
pub struct Cache {
    accounts: Mutex<HashMap<Hash, Arc<Account>>>,
    vaults: Mutex<HashMap<Id, Arc<Vault>>>,
}

fn get<K: std::hash::Hash + Eq, V: Clone>(map: &Mutex<HashMap<K, V>>, key: &K) -> Option<V> {
    map.lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()
}
fn put<K: std::hash::Hash + Eq, V>(map: &Mutex<HashMap<K, V>>, key: K, value: Option<V>) {
    let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
    if map.len() >= MAX {
        map.clear();
    }
    match value {
        Some(v) => drop(map.insert(key, v)),
        None => drop(map.remove(&key)),
    }
}

#[derive(Default)]
pub struct Accounts(HashMap<Hash, Arc<Account>>);
impl AccountSource for Accounts {
    fn account(&self, id: &Hash) -> Option<&Account> {
        self.0.get(id).map(Arc::as_ref)
    }
}

/// What a transaction wrote and then took back can get into the cache. The hash shows it.
impl<S: Storage> Server<S> {
    /// Also returns deleted accounts, whose logs are still needed to check vaults.
    pub(crate) async fn account(&self, tx: &mut S::Tx, id: &Hash) -> Result<Option<Arc<Account>>> {
        let broken = |_| Failure::storage("stored account log");
        if let Some(a) = get(&self.cache.accounts, id)
            && let Some(list) = tx.account_log(id, a.head.seq).await?
            && let Some((last, new)) = list.split_first()
            && last.hash() == a.head.hash
        {
            if new.is_empty() {
                return Ok(Some(a));
            }
            let mut a = (*a).clone();
            new.iter().try_for_each(|e| a.apply(e)).map_err(broken)?;
            let a = Arc::new(a);
            put(&self.cache.accounts, *id, Some(a.clone()));
            return Ok(Some(a));
        }
        let Some(log) = tx.account_log(id, 0).await? else {
            put(&self.cache.accounts, *id, None);
            return Ok(None);
        };
        let account = Account::replay(&log).map_err(broken)?;
        let account = Arc::new(account);
        put(&self.cache.accounts, *id, Some(account.clone()));
        Ok(Some(account))
    }

    /// Everyone who is or was in the vault.
    pub(crate) async fn accounts_of(&self, tx: &mut S::Tx, vault: &Id) -> Result<Accounts> {
        let mut accounts = Accounts::default();
        for m in tx.members(vault).await? {
            if m.app_key.is_none() {
                self.need_account(tx, &mut accounts, &m.id).await?;
            }
        }
        Ok(accounts)
    }
    async fn need_account(&self, tx: &mut S::Tx, accounts: &mut Accounts, id: &Hash) -> Result<()> {
        let account = self.account(tx, id).await?.ok_or(Failure::new(404, "no_such_account"))?;
        accounts.0.insert(*id, account);
        Ok(())
    }

    /// Applies entries that a client sent, fetching accounts as they are named.
    pub(crate) async fn apply(
        &self,
        tx: &mut S::Tx,
        vault: Option<Vault>,
        accounts: &mut Accounts,
        entry: &SignedAdmin,
    ) -> Result<Vault> {
        loop {
            let result = match &vault {
                None => Vault::replay(std::slice::from_ref(entry), accounts),
                Some(v) => {
                    let mut v = v.clone();
                    v.apply(entry, accounts).map(|()| v)
                }
            };
            match result {
                Err(hl_account::Error::NeedAccount(id)) if accounts.account(&id).is_none() => {
                    self.need_account(tx, accounts, &id).await?;
                }
                other => return Ok(other?),
            }
        }
    }

    pub(crate) async fn vault(&self, tx: &mut S::Tx, id: &Id) -> Result<Arc<Vault>> {
        let broken = || Failure::storage("stored vault log");
        if tx.vault_cursor(id, false).await?.is_none() {
            put(&self.cache.vaults, *id, None);
            return Err(Failure::not_found());
        }
        let mut known = get(&self.cache.vaults, id);
        let mut new = Vec::new();
        if let Some(v) = &known {
            let list = tx.vault_log(id, v.head().seq).await?;
            match list.split_first() {
                Some((last, [])) if last.hash() == v.head().hash => return Ok(v.clone()),
                Some((last, rest)) if last.hash() == v.head().hash => new = rest.to_vec(),
                _ => known = None,
            }
        }
        if known.is_none() {
            new = tx.vault_log(id, 0).await?;
        }
        let mut accounts = self.accounts_of(tx, id).await?;
        let vault = loop {
            let result = match &known {
                None => Vault::replay(&new, &accounts),
                Some(v) => (**v).clone().extend(&new, &accounts),
            };
            match result {
                Ok(v) => break Arc::new(v),
                Err(hl_account::Error::NeedAccount(a)) if accounts.account(&a).is_none() => {
                    self.need_account(tx, &mut accounts, &a).await.map_err(|_| broken())?;
                }
                Err(_) => return Err(broken()),
            }
        };
        put(&self.cache.vaults, *id, Some(vault.clone()));
        Ok(vault)
    }
}
