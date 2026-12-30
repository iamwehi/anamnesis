use crate::{Failure, storage::*};
use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, RecyclingMethod};
use hl_crypto::{Hash, admin::SignedAdmin, entry::Entry, sign::SignPk};
use hl_schema::Id;
use tokio_postgres::{NoTls, Row, types::ToSql};

pub struct Postgres(Pool);

impl Postgres {
    /// Connects and creates missing tables. The database is expected on the same host or a private network.
    pub async fn connect(url: &str) -> Result<Self> {
        let config = url.parse().map_err(|_| Failure::storage("the database address is not valid"))?;
        // A connection whose transaction was dropped is rolled back before it is used again.
        let recycle = ManagerConfig { recycling_method: RecyclingMethod::Custom("rollback".into()) };
        let manager = Manager::from_config(config, NoTls, recycle);
        let pool = Pool::builder(manager).max_size(24).build().map_err(Failure::storage)?;
        let db = pool.get().await.map_err(Failure::storage)?;
        db.batch_execute(include_str!("schema.sql")).await?;
        Ok(Self(pool))
    }
}

impl From<tokio_postgres::Error> for Failure {
    fn from(e: tokio_postgres::Error) -> Self {
        // Two requests stood in each other's way: a deadlock, or both created the same thing. The client looks again.
        if e.code().is_some_and(|c| ["40001", "40P01", "23505"].contains(&c.code())) {
            return Failure::conflict("busy");
        }
        // The message can contain values, the code cannot.
        Failure::storage(e.code().map_or("connection", |c| c.code()))
    }
}

impl Postgres {
    async fn start(&self, sql: &str) -> Result<PostgresTx> {
        let db = self.0.get().await.map_err(|_| Failure::storage("no connection"))?;
        db.batch_execute(sql).await?;
        Ok(PostgresTx(db))
    }
}
impl Storage for Postgres {
    type Tx = PostgresTx;
    async fn begin(&self) -> Result<PostgresTx> {
        self.start("begin").await
    }
    async fn begin_read(&self) -> Result<PostgresTx> {
        self.start("begin isolation level repeatable read read only").await
    }
}

pub struct PostgresTx(Object);

type Args<'a> = &'a [&'a (dyn ToSql + Sync)];

impl PostgresTx {
    async fn run(&self, sql: &str, args: Args<'_>) -> Result<()> {
        let statement = self.0.prepare_cached(sql).await?;
        self.0.execute(&statement, args).await?;
        Ok(())
    }
    async fn rows(&self, sql: &str, args: Args<'_>) -> Result<Vec<Row>> {
        let statement = self.0.prepare_cached(sql).await?;
        Ok(self.0.query(&statement, args).await?)
    }
    async fn row(&self, sql: &str, args: Args<'_>) -> Result<Option<Row>> {
        Ok(self.rows(sql, args).await?.into_iter().next())
    }
}

fn big(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Failure::bad("number"))
}
fn small(row: &Row, i: usize) -> Result<u64> {
    u64::try_from(row.try_get::<_, i64>(i)?).map_err(|_| Failure::storage("negative number"))
}
fn fixed<const N: usize>(row: &Row, i: usize) -> Result<[u8; N]> {
    row.try_get::<_, &[u8]>(i)?.try_into().map_err(|_| Failure::storage("wrong length"))
}
fn admin(row: &Row) -> Result<SignedAdmin> {
    Ok(SignedAdmin { entry: row.try_get(0)?, signer: fixed(row, 1)?, signature: fixed(row, 2)? })
}
fn entry(row: &Row) -> Result<(u64, Entry)> {
    Ok((small(row, 0)?, Entry { header: row.try_get(1)?, signature: fixed(row, 2)?, body: row.try_get(3)? }))
}
fn timer(row: &Row) -> Result<TimerRow> {
    let accounts = row.try_get::<_, Vec<Vec<u8>>>(4)?.into_iter().map(|a| a.try_into());
    Ok(TimerRow {
        id: fixed(row, 0)?,
        vault: fixed(row, 1)?,
        fire: small(row, 2)?,
        cancel_hash: fixed(row, 3)?,
        accounts: accounts.collect::<std::result::Result<_, _>>().map_err(|_| Failure::storage("wrong length"))?,
        creator: fixed(row, 5)?,
        device: fixed(row, 6)?,
        tries: small(row, 7)?,
    })
}
fn passkey(row: &Row) -> Result<PasskeyRow> {
    Ok(PasskeyRow {
        credential_id: row.try_get(0)?,
        account: fixed(row, 1)?,
        user_id: row.try_get(2)?,
        data: row.try_get(3)?,
    })
}

impl Tx for PostgresTx {
    async fn commit(self) -> Result<()> {
        Ok(self.0.batch_execute("commit").await?)
    }
    async fn rollback(self) {
        let _ = self.0.batch_execute("rollback").await;
    }

    async fn account_log(&mut self, id: &Hash, from: u64) -> Result<Option<Vec<SignedAdmin>>> {
        let sql = "select entry, signer, signature from account_log where account = $1 and seq >= $2 order by seq";
        let list = self.rows(sql, &[&&id[..], &big(from)?]).await?;
        if list.is_empty() && self.row("select 1 from accounts where id = $1", &[&&id[..]]).await?.is_none() {
            return Ok(None);
        }
        list.iter().map(admin).collect::<Result<_>>().map(Some)
    }
    async fn account_page(&mut self, id: &Hash, from: u64, bytes: u64) -> Result<Option<Vec<SignedAdmin>>> {
        let sql = "select entry, signer, signature from
                       (select *, sum(length(entry)) over (order by seq) - length(entry) as before
                        from account_log where account = $1 and seq >= $2) as log
                   where before < $3::bigint order by seq";
        let list = self.rows(sql, &[&&id[..], &big(from)?, &big(bytes)?]).await?;
        if list.is_empty() && self.row("select 1 from accounts where id = $1", &[&&id[..]]).await?.is_none() {
            return Ok(None);
        }
        list.iter().map(admin).collect::<Result<_>>().map(Some)
    }
    async fn is_deleted(&mut self, id: &Hash) -> Result<bool> {
        Ok(self.row("select 1 from accounts where id = $1 and deleted", &[&&id[..]]).await?.is_some())
    }
    async fn lock_account(&mut self, id: &Hash) -> Result<()> {
        self.rows("select 1 from accounts where id = $1 for update", &[&&id[..]]).await.map(drop)
    }
    async fn create_account(&mut self, id: &Hash) -> Result<()> {
        self.run("insert into accounts (id) values ($1)", &[&&id[..]]).await
    }
    async fn append_account(&mut self, id: &Hash, seq: u64, e: &SignedAdmin) -> Result<()> {
        let sql = "insert into account_log (account, seq, entry, signer, signature) values ($1, $2, $3, $4, $5)";
        self.run(sql, &[&&id[..], &big(seq)?, &e.entry, &&e.signer[..], &&e.signature[..]]).await
    }
    async fn delete_account(&mut self, id: &Hash) -> Result<()> {
        self.run("delete from devices where account = $1", &[&&id[..]]).await?;
        self.run("delete from passkeys where account = $1", &[&&id[..]]).await?;
        self.run("delete from usage where account = $1", &[&&id[..]]).await?;
        self.run("insert into deleted (hash) values (sha256($1)) on conflict do nothing", &[&&id[..]]).await?;
        self.run("update accounts set deleted = true where id = $1", &[&&id[..]]).await
    }
    async fn purge_accounts(&mut self) -> Result<()> {
        let sql =
            "delete from accounts a where deleted and not exists (select 1 from vault_members m where m.id = a.id)";
        self.run(sql, &[]).await
    }
    async fn was_deleted(&mut self, id: &[u8]) -> Result<bool> {
        Ok(self.row("select 1 from deleted where hash = sha256($1)", &[&id]).await?.is_some())
    }

    async fn add_nonce(&mut self, key: &SignPk, nonce: &[u8; 16], until: u64) -> Result<()> {
        let sql = "insert into nonces (key, nonce, until) values ($1, $2, $3) on conflict do nothing";
        self.run(sql, &[&&key[..], &&nonce[..], &big(until)?]).await
    }
    async fn has_nonce(&mut self, key: &SignPk, nonce: &[u8; 16]) -> Result<bool> {
        let sql = "select 1 from nonces where key = $1 and nonce = $2";
        Ok(self.row(sql, &[&&key[..], &&nonce[..]]).await?.is_some())
    }
    async fn delete_old_nonces(&mut self, now: u64) -> Result<()> {
        self.run("delete from nonces where until < $1", &[&big(now)?]).await
    }

    async fn vaults_of(&mut self, id: &Hash) -> Result<Vec<(Id, bool)>> {
        let sql = "select vault, accepted from vault_members where id = $1 and current order by 1";
        self.rows(sql, &[&&id[..]]).await?.iter().map(|r| Ok((fixed(r, 0)?, r.try_get(1)?))).collect()
    }
    async fn app_key(&mut self, id: &Hash) -> Result<Option<SignPk>> {
        let sql = "select app_key from vault_members where id = $1 and app_key is not null limit 1";
        self.row(sql, &[&&id[..]]).await?.map(|r| fixed(&r, 0)).transpose()
    }
    async fn members(&mut self, vault: &Id) -> Result<Vec<MemberRow>> {
        let rows = self
            .rows("select id, app_key, current, accepted from vault_members where vault = $1", &[&&vault[..]])
            .await?;
        let read = |r: &Row| {
            let app_key = r.try_get::<_, Option<&[u8]>>(1)?.map(SignPk::try_from).transpose();
            let app_key = app_key.map_err(|_| Failure::storage("wrong length"))?;
            Ok(MemberRow { id: fixed(r, 0)?, app_key, current: r.try_get(2)?, accepted: r.try_get(3)? })
        };
        rows.iter().map(read).collect()
    }
    async fn create_vault(&mut self, id: &Id) -> Result<()> {
        self.run("insert into vaults (id) values ($1)", &[&&id[..]]).await
    }
    async fn vault_cursor(&mut self, id: &Id, lock: bool) -> Result<Option<u64>> {
        let sql = if lock {
            "select cursor from vaults where id = $1 for update"
        } else {
            "select cursor from vaults where id = $1"
        };
        self.row(sql, &[&&id[..]]).await?.map(|r| small(&r, 0)).transpose()
    }
    async fn set_vault_cursor(&mut self, id: &Id, cursor: u64) -> Result<()> {
        self.run("update vaults set cursor = $2 where id = $1", &[&&id[..], &big(cursor)?]).await
    }
    async fn vault_log(&mut self, id: &Id, from: u64) -> Result<Vec<SignedAdmin>> {
        let sql = "select entry, signer, signature from vault_log where vault = $1 and seq >= $2 order by seq";
        self.rows(sql, &[&&id[..], &big(from)?]).await?.iter().map(admin).collect()
    }
    async fn vault_page(&mut self, id: &Id, from: u64, bytes: u64) -> Result<Vec<SignedAdmin>> {
        let sql = "select entry, signer, signature from
                       (select *, sum(length(entry)) over (order by seq) - length(entry) as before
                        from vault_log where vault = $1 and seq >= $2) as log
                   where before < $3::bigint order by seq";
        self.rows(sql, &[&&id[..], &big(from)?, &big(bytes)?]).await?.iter().map(admin).collect()
    }
    async fn append_vault(&mut self, id: &Id, seq: u64, e: &SignedAdmin) -> Result<()> {
        let sql = "insert into vault_log (vault, seq, entry, signer, signature) values ($1, $2, $3, $4, $5)";
        self.run(sql, &[&&id[..], &big(seq)?, &e.entry, &&e.signer[..], &&e.signature[..]]).await
    }
    async fn set_members(&mut self, vault: &Id, rows: &[MemberRow]) -> Result<()> {
        self.run("update vault_members set current = false where vault = $1", &[&&vault[..]]).await?;
        for m in rows {
            let sql = "insert into vault_members (vault, id, app_key, current, accepted) values ($1, $2, $3, $4, $5)
                       on conflict (vault, id) do update set app_key = excluded.app_key, current = excluded.current,
                           accepted = excluded.accepted";
            let app_key = m.app_key.as_ref().map(|k| &k[..]);
            self.run(sql, &[&&vault[..], &&m.id[..], &app_key, &m.current, &m.accepted]).await?;
        }
        Ok(())
    }
    async fn delete_vault(&mut self, id: &Id) -> Result<()> {
        self.run("insert into deleted (hash) values (sha256($1)) on conflict do nothing", &[&&id[..]]).await?;
        self.run("delete from vaults where id = $1", &[&&id[..]]).await
    }

    async fn entries(&mut self, vault: &Id, after: u64, limit: u64) -> Result<Vec<(u64, Entry)>> {
        let sql = "select cursor, header, signature, body from entries where vault = $1 and cursor > $2
                   order by cursor limit $3";
        self.rows(sql, &[&&vault[..], &big(after)?, &big(limit)?]).await?.iter().map(entry).collect()
    }
    async fn entry(&mut self, vault: &Id, log: &Id, seq: u64) -> Result<Option<Entry>> {
        let sql = "select seq, header, signature, body from entries where vault = $1 and log = $2 and seq = $3";
        let row = self.row(sql, &[&&vault[..], &&log[..], &big(seq)?]).await?;
        Ok(row.map(|r| entry(&r)).transpose()?.map(|e| e.1))
    }
    async fn last_entry(&mut self, vault: &Id, log: &Id) -> Result<Option<(u64, Entry)>> {
        let sql = "select seq, header, signature, body from entries where vault = $1 and log = $2
                   order by seq desc limit 1";
        self.row(sql, &[&&vault[..], &&log[..]]).await?.map(|r| entry(&r)).transpose()
    }
    async fn add_entry(&mut self, vault: &Id, log: &Id, seq: u64, cursor: u64, e: &Entry) -> Result<()> {
        let sql = "insert into entries (vault, log, seq, cursor, header, signature, body)
                   values ($1, $2, $3, $4, $5, $6, $7)";
        let (seq, cursor) = (big(seq)?, big(cursor)?);
        self.run(sql, &[&&vault[..], &&log[..], &seq, &cursor, &e.header, &&e.signature[..], &e.body]).await
    }
    async fn delete_body(&mut self, vault: &Id, log: &Id, seq: u64, cursor: u64) -> Result<()> {
        let sql = "update entries set body = null, cursor = $4 where vault = $1 and log = $2 and seq = $3";
        self.run(sql, &[&&vault[..], &&log[..], &big(seq)?, &big(cursor)?]).await
    }

    async fn log_bytes(&mut self, vault: &Id) -> Result<Vec<(Id, u64)>> {
        let rows = self.rows("select log, bytes from log_bytes where vault = $1", &[&&vault[..]]).await?;
        rows.iter().map(|r| Ok((fixed(r, 0)?, small(r, 1)?))).collect()
    }
    async fn set_log_bytes(&mut self, vault: &Id, log: &Id, bytes: u64) -> Result<()> {
        let sql = "insert into log_bytes (vault, log, bytes) values ($1, $2, $3)
                   on conflict (vault, log) do update set bytes = excluded.bytes";
        self.run(sql, &[&&vault[..], &&log[..], &big(bytes)?]).await
    }

    async fn blob(&mut self, vault: &Id, id: &Id) -> Result<Option<BlobRow>> {
        let sql = "select account, size, hash, object from blobs where vault = $1 and id = $2";
        let read = |r: Row| {
            let (account, size, hash) = (fixed(&r, 0)?, small(&r, 1)?, fixed(&r, 2)?);
            Ok(BlobRow { account, size, hash, object: r.try_get(3)? })
        };
        self.row(sql, &[&&vault[..], &&id[..]]).await?.map(read).transpose()
    }
    async fn blobs(&mut self, vault: &Id) -> Result<Vec<String>> {
        let rows = self.rows("select object from blobs where vault = $1", &[&&vault[..]]).await?;
        rows.iter().map(|r| Ok(r.try_get(0)?)).collect()
    }
    async fn blob_bytes(&mut self, account: &Hash) -> Result<u64> {
        let sql = "select coalesce(sum(size), 0)::bigint from blobs where account = $1";
        self.row(sql, &[&&account[..]]).await?.map_or(Ok(0), |r| small(&r, 0))
    }
    async fn add_blob(&mut self, vault: &Id, id: &Id, row: &BlobRow) -> Result<()> {
        let sql = "insert into blobs (vault, id, account, size, hash, object) values ($1, $2, $3, $4, $5, $6)";
        let size = big(row.size)?;
        self.run(sql, &[&&vault[..], &&id[..], &&row.account[..], &size, &&row.hash[..], &row.object]).await
    }
    async fn delete_blob(&mut self, vault: &Id, id: &Id) -> Result<()> {
        self.run("delete from blobs where vault = $1 and id = $2", &[&&vault[..], &&id[..]]).await
    }

    async fn set_push(&mut self, row: &PushRow) -> Result<()> {
        let sql = "delete from devices where (account = $1 and key = $2) or token = $3";
        self.run(sql, &[&&row.account[..], &&row.key[..], &row.token]).await?;
        let sql = "insert into devices (key, account, platform, token) values ($1, $2, $3, $4)";
        self.run(sql, &[&&row.key[..], &&row.account[..], &row.platform, &row.token]).await
    }
    async fn push_of(&mut self, accounts: &[Hash]) -> Result<Vec<PushRow>> {
        let ids: Vec<&[u8]> = accounts.iter().map(|a| &a[..]).collect();
        let sql = "select account, key, platform, token from devices where account = any($1)";
        let read = |r: &Row| {
            Ok(PushRow { account: fixed(r, 0)?, key: fixed(r, 1)?, platform: r.try_get(2)?, token: r.try_get(3)? })
        };
        self.rows(sql, &[&ids]).await?.iter().map(read).collect()
    }
    async fn delete_push(&mut self, account: &Hash, key: &SignPk) -> Result<()> {
        self.run("delete from devices where account = $1 and key = $2", &[&&account[..], &&key[..]]).await
    }

    async fn add_timer(&mut self, t: &TimerRow) -> Result<()> {
        let accounts: Vec<&[u8]> = t.accounts.iter().map(|a| &a[..]).collect();
        let sql = "insert into timers (id, vault, fire, cancel_hash, accounts, creator, device, tries)
                   values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict do nothing";
        let (fire, tries) = (big(t.fire)?, big(t.tries)?);
        let (id, vault, hash) = (&t.id[..], &t.vault[..], &t.cancel_hash[..]);
        self.run(sql, &[&id, &vault, &fire, &hash, &accounts, &&t.creator[..], &&t.device[..], &tries]).await
    }
    async fn timers(&mut self, id: &Id) -> Result<Vec<TimerRow>> {
        let sql = "select id, vault, fire, cancel_hash, accounts, creator, device, tries from timers where id = $1";
        self.rows(sql, &[&&id[..]]).await?.iter().map(timer).collect()
    }
    async fn timer_count(&mut self, vault: &Id, creator: &Hash) -> Result<u64> {
        let sql = "select count(*) from timers where vault = $1 and creator = $2";
        let row = self.row(sql, &[&&vault[..], &&creator[..]]).await?;
        row.map_or(Ok(0), |r| small(&r, 0))
    }
    async fn delete_timer(&mut self, id: &Id, cancel_hash: &Hash) -> Result<()> {
        self.run("delete from timers where id = $1 and cancel_hash = $2", &[&&id[..], &&cancel_hash[..]]).await
    }
    async fn delete_timers_by(&mut self, vault: &Id, device: &SignPk, now: u64) -> Result<()> {
        let sql = "delete from timers where vault = $1 and device = $2 and fire > $3 and tries = 0";
        self.run(sql, &[&&vault[..], &&device[..], &big(now)?]).await
    }
    async fn delete_timers_of(&mut self, vault: &Id) -> Result<()> {
        self.run("delete from timers where vault = $1", &[&&vault[..]]).await
    }
    async fn take_due_timers(&mut self, now: u64, limit: u64) -> Result<Vec<TimerRow>> {
        let sql = "select id, vault, fire, cancel_hash, accounts, creator, device, tries from timers
                   where fire <= $1 order by fire limit $2 for update skip locked";
        let mut due: Vec<TimerRow> =
            self.rows(sql, &[&big(now)?, &big(limit)?]).await?.iter().map(timer).collect::<Result<_>>()?;
        for t in &mut due {
            t.fire = now + wait_after(t.tries);
            t.tries += 1;
            let sql = "update timers set fire = $3, tries = $4 where id = $1 and device = $2";
            self.run(sql, &[&&t.id[..], &&t.device[..], &big(t.fire)?, &big(t.tries)?]).await?;
        }
        Ok(due)
    }
    async fn finish_timer(&mut self, id: &Id, device: &SignPk, failed: &[Hash]) -> Result<()> {
        if failed.is_empty() {
            return self.run("delete from timers where id = $1 and device = $2", &[&&id[..], &&device[..]]).await;
        }
        let failed: Vec<&[u8]> = failed.iter().map(|a| &a[..]).collect();
        let sql = "update timers set accounts = $3 where id = $1 and device = $2";
        self.run(sql, &[&&id[..], &&device[..], &failed]).await
    }

    async fn add_pairing(&mut self, id: &Id, p: &PairingRow) -> Result<bool> {
        let sql = "insert into pairings (id, kem_pk, reply, expires) values ($1, $2, $3, $4)
                   on conflict do nothing returning 1";
        Ok(self.row(sql, &[&&id[..], &p.kem_pk, &p.reply, &big(p.expires)?]).await?.is_some())
    }
    async fn pairing(&mut self, id: &Id) -> Result<Option<PairingRow>> {
        let sql = "select kem_pk, reply, expires from pairings where id = $1 for update";
        let read = |r: Row| Ok(PairingRow { kem_pk: r.try_get(0)?, reply: r.try_get(1)?, expires: small(&r, 2)? });
        self.row(sql, &[&&id[..]]).await?.map(read).transpose()
    }
    async fn set_pairing_reply(&mut self, id: &Id, reply: &[u8]) -> Result<()> {
        self.run("update pairings set reply = $2 where id = $1", &[&&id[..], &reply]).await
    }
    async fn delete_pairing(&mut self, id: &Id) -> Result<()> {
        self.run("delete from pairings where id = $1", &[&&id[..]]).await
    }
    async fn delete_old_pairings(&mut self, now: u64) -> Result<()> {
        self.run("delete from pairings where expires <= $1", &[&big(now)?]).await
    }

    async fn add_passkey(&mut self, p: &PasskeyRow) -> Result<()> {
        let sql = "insert into passkeys (credential_id, account, user_id, data) values ($1, $2, $3, $4)";
        self.run(sql, &[&p.credential_id, &&p.account[..], &p.user_id, &p.data]).await
    }
    async fn passkey(&mut self, credential_id: &[u8]) -> Result<Option<PasskeyRow>> {
        let sql = "select credential_id, account, user_id, data from passkeys where credential_id = $1 for update";
        self.row(sql, &[&credential_id]).await?.map(|r| passkey(&r)).transpose()
    }
    async fn passkeys_of(&mut self, account: &Hash) -> Result<Vec<PasskeyRow>> {
        let sql = "select credential_id, account, user_id, data from passkeys where account = $1";
        self.rows(sql, &[&&account[..]]).await?.iter().map(passkey).collect()
    }
    async fn set_passkey_data(&mut self, credential_id: &[u8], data: &str) -> Result<()> {
        self.run("update passkeys set data = $2 where credential_id = $1", &[&credential_id, &data]).await
    }
    async fn delete_passkey(&mut self, account: &Hash, credential_id: &[u8]) -> Result<()> {
        self.run("delete from passkeys where account = $1 and credential_id = $2", &[&&account[..], &credential_id])
            .await
    }

    async fn add_usage(&mut self, account: &Hash, month: &str, amount: u64) -> Result<u64> {
        let sql = "insert into usage (account, month, amount) values ($1, $2, $3)
                   on conflict (account, month) do update set amount = usage.amount + excluded.amount returning amount";
        self.row(sql, &[&&account[..], &month, &big(amount)?]).await?.map_or(Ok(0), |r| small(&r, 0))
    }
}
