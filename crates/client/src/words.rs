//! Asking for the recovery words now and then, so that a loss is noticed in time.
//!
//! Always all 24 words: a hash of three or four of them could be guessed by whoever copies the device's
//! storage. All of them are compared with the account's public recovery key, so nothing is stored.
use crate::{Client, account::{recovery_cert, recovery_from}, client::now, db, sync::recovery_pin, types::*};
use anamnesis_protocol::PrincipalKind;

const DAY: i64 = 86_400_000;
const FIRST: i64 = 7 * DAY;
const AGAIN: i64 = 182 * DAY;
const SNOOZE: i64 = 7 * DAY;

impl Client {
    /// 7 days after the account or this device was added, then every 6 months. Never while the account is
    /// closed to this device: other things are more urgent then.
    pub fn words_check_due(&self, now: i64) -> Result<bool> {
        let me = self.me()?;
        if me.is_agent() || self.phase() != Phase::Open {
            return Ok(false);
        }
        self.with_db(|db| {
            if let Some(next) = db::meta_i64(db, "words_check")? {
                return Ok(now >= next);
            }
            let certs = db::certs(db)?;
            let start = certs.iter().filter(|c| c.principal == me.principal || c.kind == PrincipalKind::Recovery).map(|c| c.issued_at).max();
            Ok(start.is_some_and(|start| now >= start.saturating_add(FIRST)))
        })
    }
    /// Whether these are the account's recovery words. `Input` when they are no such words at all.
    pub fn check_words(&self, words: &str) -> Result<bool> {
        let me = self.me()?;
        me.device_key()?;
        let typed = recovery_pin(&recovery_cert(&me.account, &recovery_from(words)?));
        let right = self.with_db(|db| db::meta(db, "recovery"))?.is_some_and(|known| known == typed);
        if right {
            self.next_words_check(now().saturating_add(AGAIN))?;
        }
        Ok(right)
    }
    pub fn snooze_words_check(&self, now: i64) -> Result<()> {
        self.me()?.device_key()?;
        self.next_words_check(now.saturating_add(SNOOZE))
    }
    fn next_words_check(&self, at: i64) -> Result<()> {
        self.with_db_quietly(|db| db::set_meta(db, "words_check", Some(&at.to_string())))
    }
}
