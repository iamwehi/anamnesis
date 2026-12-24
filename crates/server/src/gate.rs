//! Keeps one account from using up what all accounts share: database connections, memory, sockets.
//!
//! Requests of one account wait here for each other, in memory, before they take a connection from
//! the pool. Without this, they would wait inside the pool for the account's row lock, each with a
//! connection in hand, and everyone else would find the pool empty. An account holds at most one
//! connection for writing and two for reading on each instance, and its passkey sessions as many again.
use crate::error::{AppError, AppResult};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Open requests of one account, waiting ones included. More are refused.
const MAX_OPEN: usize = 64;
const MAX_WAIT: Duration = Duration::from_secs(20);

/// Take them in this order, so that two requests never wait for each other.
#[derive(Clone, Copy)]
pub enum Lane {
    /// Pushes, whose bodies are large and held in memory.
    Push,
    /// The same for account changes, so that they do not wait for pushes.
    ChangeBody,
    Upload,
    Download,
    /// AI requests, until the answer has been passed on.
    Relay,
    /// Changes of keys and principals. Never waited for: the later one would be stale anyway.
    Change,
    /// Holds a connection and the account's row lock.
    Write,
    /// Holds a connection.
    Read,
}
const LANES: [Lane; 8] = [
    Lane::Push,
    Lane::ChangeBody,
    Lane::Upload,
    Lane::Download,
    Lane::Relay,
    Lane::Change,
    Lane::Write,
    Lane::Read,
];
impl Lane {
    fn width(self) -> usize {
        match self {
            Lane::Change | Lane::Write => 1,
            Lane::Read => 2,
            Lane::Upload => 3,
            Lane::Push | Lane::ChangeBody => 4,
            Lane::Relay => 6,
            Lane::Download => 8,
        }
    }
}

type Lanes = [Arc<Semaphore>; LANES.len()];

/// An account's passkey sessions have lanes of their own. Whoever stole a device shares the ordinary
/// lanes with the owner, and could otherwise keep them full so that the owner cannot sign them out.
/// At the row lock itself PostgreSQL lets them take turns.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Party {
    pub account: String,
    pub passkey: bool,
}
type Open = HashMap<Party, (Lanes, usize)>;

/// The parties with open requests, and how many each has.
#[derive(Default)]
pub struct Gates(Mutex<Open>);
impl Gates {
    fn parties(&self) -> MutexGuard<'_, Open> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn enter(self: &Arc<Self>, party: Party) -> AppResult<Arc<Entry>> {
        let mut parties = self.parties();
        let (lanes, open) = parties.entry(party.clone()).or_insert_with(|| {
            let lanes = LANES.map(|lane| Arc::new(Semaphore::new(lane.width())));
            (lanes, 0)
        });
        if *open >= MAX_OPEN {
            return Err(AppError::rate_limited(2));
        }
        *open += 1;
        Ok(Arc::new(Entry {
            lanes: lanes.clone(),
            gates: self.clone(),
            party,
        }))
    }
}

/// One open request.
pub struct Entry {
    gates: Arc<Gates>,
    party: Party,
    lanes: Lanes,
}
impl Drop for Entry {
    fn drop(&mut self) {
        let mut parties = self.gates.parties();
        if let Some((_, open)) = parties.get_mut(&self.party) {
            *open -= 1;
            if *open == 0 {
                parties.remove(&self.party);
            }
        }
    }
}
impl Entry {
    pub async fn wait(self: &Arc<Self>, lane: Lane) -> AppResult<Slot> {
        let lane = self.lanes[lane as usize].clone();
        match tokio::time::timeout(MAX_WAIT, lane.acquire_owned()).await {
            Ok(Ok(permit)) => Ok(self.slot(permit)),
            _ => Err(AppError::rate_limited(2)),
        }
    }
    /// None if the lane is full.
    pub fn try_now(self: &Arc<Self>, lane: Lane) -> Option<Slot> {
        let permit = self.lanes[lane as usize].clone().try_acquire_owned().ok()?;
        Some(self.slot(permit))
    }
    fn slot(self: &Arc<Self>, permit: OwnedSemaphorePermit) -> Slot {
        Slot {
            _permit: permit,
            _entry: self.clone(),
        }
    }
}

/// A place in a lane, given back on drop. It keeps the request counted as open.
pub struct Slot {
    _permit: OwnedSemaphorePermit,
    _entry: Arc<Entry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn party(account: &str) -> Party {
        Party {
            account: account.into(),
            passkey: false,
        }
    }

    #[tokio::test]
    async fn accounts_are_apart_and_leave_nothing_behind() {
        for (index, lane) in LANES.into_iter().enumerate() {
            assert_eq!(lane as usize, index);
        }
        let gates = Arc::new(Gates::default());
        let (a, again, b) = (
            gates.enter(party("a")),
            gates.enter(party("a")),
            gates.enter(party("b")),
        );
        let (a, again, b) = (a.unwrap(), again.unwrap(), b.unwrap());
        let slot = a.wait(Lane::Write).await.unwrap();
        assert!(again.try_now(Lane::Write).is_none());
        assert!(b.try_now(Lane::Write).is_some());
        // A slot that outlives its request, as in a streamed answer, still counts.
        drop((a, again));
        assert!(
            gates
                .enter(party("a"))
                .unwrap()
                .try_now(Lane::Write)
                .is_none()
        );
        drop(slot);
        assert!(
            gates
                .enter(party("a"))
                .unwrap()
                .try_now(Lane::Write)
                .is_some()
        );
        drop(b);
        assert!(gates.parties().is_empty());
    }

    #[test]
    fn too_many_open_requests_are_refused() {
        let gates = Arc::new(Gates::default());
        let open: Vec<_> = (0..MAX_OPEN)
            .map(|_| gates.enter(party("a")).unwrap())
            .collect();
        assert_eq!(gates.enter(party("a")).err().unwrap().code, "rate_limited");
        assert!(gates.enter(party("b")).is_ok());
        let passkey = Party {
            passkey: true,
            ..party("a")
        };
        assert!(gates.enter(passkey).is_ok());
        drop(open);
        assert!(gates.enter(party("a")).is_ok());
    }
}
