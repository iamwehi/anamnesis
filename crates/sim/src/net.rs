use crate::{Evil, World, free, lock};
use hl_core::parse_id;
use hl_crypto::entry::Entry;
use hl_schema::{Read, Value, cbor};
use hl_server::{Request as ServerRequest, Server, Signature, storage::Storage};
use hl_sync::{Error, Request, Response, Result, Transport};
use std::{net::IpAddr, sync::atomic::Ordering::Relaxed};

/// The connection of one device.
pub struct Link<'a> {
    pub world: &'a World,
    pub device: usize,
}

impl Transport for Link<'_> {
    fn send(&self, r: &Request) -> Result<Response> {
        let w = self.world;
        self.check_keys(r);
        w.clock.fetch_add(20 + w.below(3000) as u64, Relaxed);
        let trouble = w.trouble.load(Relaxed);
        let roll = || w.chance(trouble);
        if trouble > 0 {
            // Others are faster.
            if w.depth.load(Relaxed) < 2 && roll() {
                w.depth.fetch_add(1, Relaxed);
                w.act();
                w.depth.fetch_sub(1, Relaxed);
            }
            if roll() {
                w.deliver_late();
            }
            if roll() && roll() {
                w.note(|| format!("  {} {} lost", self.device, r.method));
                return Err(Error::Offline);
            }
            if roll() && roll() {
                lock(&w.late).push(r.clone());
                w.note(|| format!("  {} {} delayed", self.device, r.method));
                return Err(Error::Offline);
            }
        }
        let answer = w.deliver(self.device, r);
        if answer.status == 401 && r.method == "POST" && r.path.ends_with("/entries") {
            lock(&w.refused_clock).insert((self.device, r.body.clone()));
        }
        if trouble > 0 {
            if roll() {
                // The network sends it twice.
                w.deliver(self.device, r);
            }
            if roll() && roll() {
                w.note(|| format!("  {} {} answer lost", self.device, r.method));
                return Err(Error::Offline);
            }
        }
        Ok(answer)
    }
}

impl Link<'_> {
    /// Nothing leaves a device under a key that it knows to be replaced: whoever was removed has that key.
    fn check_keys(&self, r: &Request) {
        let vault = r.path.strip_prefix("/v1/vaults/").and_then(|p| p.strip_suffix("/entries"));
        let (Some(vault), "POST") = (vault, r.method) else { return };
        let Some(device) = self.world.who(self.device) else { return };
        let vault = parse_id(vault).expect("an ID");
        // The one repeat right after the server refused the clock: it was shown these very bytes a moment ago, so this
        // gives nothing away, even if another sync of this device learned of a new key in between.
        if lock(&self.world.refused_clock).remove(&(self.device, r.body.clone())) {
            return;
        }
        let body = cbor::decode(&r.body).expect("a request");
        let core = free(&device.core);
        for e in body.need("entries").and_then(Value::as_list).expect("entries") {
            let header = &Entry::from_value(e).expect("an entry").header;
            let newest = core.under_newest_key(&vault, header).expect("a header");
            assert!(newest, "device {} sends an entry under an old key", self.device);
        }
    }
}

/// Hands a client's request to a server, as HTTP would.
pub async fn carry<S: Storage>(server: &Server<S>, r: &Request, ip: Option<IpAddr>) -> Response {
    let signature = r.signature.map(|s| Signature {
        account: s.account,
        key: s.key,
        time: s.time,
        nonce: s.nonce,
        signature: s.signature,
    });
    let body = r.body.clone().into();
    let request = ServerRequest { method: r.method.into(), path: r.path.clone(), signature, body, ip };
    let answer = server.handle(request).await;
    Response { status: answer.status, body: answer.body.to_vec() }
}

impl World {
    fn deliver(&self, device: usize, r: &Request) -> Response {
        let evil = lock(&self.evil);
        let server = evil.as_ref().and_then(|e| e.server(device, r.method)).unwrap_or(&self.server);
        let answer = self.runtime.block_on(carry(server, r, None));
        assert_ne!(answer.status, 500, "{} {}", r.method, r.path);
        let mut answer = answer;
        if answer.status >= 400 {
            self.note(|| format!("  {device} {} {} refused: {}", r.method, r.path, answer.status));
        }
        if let Some(e) = &*evil {
            Evil::change(e, device, r, &mut answer);
        }
        answer
    }

    pub(crate) fn deliver_late(&self) {
        let r = {
            let mut late = lock(&self.late);
            if late.is_empty() {
                return;
            }
            let i = self.below(late.len());
            late.swap_remove(i)
        };
        self.note(|| format!("  a delayed {} arrives", r.method));
        self.deliver(usize::MAX, &r);
    }
}
