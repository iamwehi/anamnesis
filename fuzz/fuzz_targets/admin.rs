#![no_main]
//! The payload is signed here: otherwise nothing would get past the signature. The first byte chooses the operation.
use hl_account::{Account, UnlockerKind, Vault, build};
use hl_crypto::{Random, Secret, admin::SignedAdmin, keys};
use hl_schema::cbor;
use std::{collections::BTreeMap, sync::LazyLock};

struct Zero(u8);
impl Random for Zero {
    fn fill(&mut self, out: &mut [u8]) -> hl_crypto::Result<()> {
        self.0 = self.0.wrapping_add(1);
        out.fill(self.0);
        Ok(())
    }
}
static WORLD: LazyLock<(keys::Unlocker, Account, Vault)> = LazyLock::new(|| {
    let (device, r) = (keys::unlocker(&Secret::new([1; 32])), &mut Zero(0));
    let first = vec![build::NewUnlocker::of(UnlockerKind::Device, &device)];
    let (genesis, _) = build::create_account(first, &device.sign, r).unwrap();
    let account = Account::replay(&[genesis]).unwrap();
    let (genesis, _) = build::create_vault([1; 16], [2; 16], &account, &device.sign, r).unwrap();
    let vault = Vault::replay(&[genesis], &BTreeMap::from([(account.id, account.clone())])).unwrap();
    (device, account, vault)
});
const ACCOUNT: [&str; 3] = ["genesis", "add_unlocker", "rotate"];
const VAULT: [&str; 8] =
    ["genesis", "add_log", "add_member", "set_role", "rotate", "leave", "grant_app", "revoke_app"];

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((op, data)) = data.split_first() else { return };
    let Ok(payload) = cbor::decode(data) else { return };
    let (device, account, vault) = &*WORLD;
    let accounts = BTreeMap::from([(account.id, account.clone())]);
    let (op, first) = (usize::from(*op), op % 2 == 0);
    let place = |head: hl_account::Head| if first { (0, [0; 32]) } else { (head.seq + 1, head.hash) };
    let (seq, prev) = place(account.head);
    let e = SignedAdmin::sign(seq, prev, ACCOUNT[op / 2 % ACCOUNT.len()], &payload, &device.sign);
    let _ = Account::replay(std::slice::from_ref(&e));
    let _ = account.clone().apply(&e);
    let (seq, prev) = place(vault.head());
    let e = SignedAdmin::sign(seq, prev, VAULT[op / 2 % VAULT.len()], &payload, &device.sign);
    let _ = Vault::replay(std::slice::from_ref(&e), &accounts);
    let _ = vault.clone().apply(&e, &accounts);
    let _ = SignedAdmin::from_value(&payload).map(|a| a.open().is_ok());
});
