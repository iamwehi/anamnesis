//! Push messages. They carry a timer ID or nothing; the text is always the same.
use crate::storage::PushRow;
use hl_schema::Id;
use std::{future::Future, pin::Pin, sync::Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Push {
    /// "You have a reminder", shown even if the app cannot run.
    Timer(Id),
    /// Asks the app to sync. The platforms do not guarantee it.
    Sync,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Sent,
    /// The token does not exist any more and is removed.
    Gone,
    Failed,
}

pub trait Sink: Send + Sync + 'static {
    fn send<'a>(&'a self, to: &'a PushRow, push: Push) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>>;
}

/// Keeps messages instead of sending them, until there are developer accounts with Apple and Google.
#[derive(Default)]
pub struct LocalSink(pub Mutex<Vec<(String, Push)>>);
impl Sink for LocalSink {
    fn send<'a>(&'a self, to: &'a PushRow, push: Push) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        if let Ok(mut list) = self.0.lock() {
            // Enough for a test to look at, and never a leak.
            if list.len() < 10_000 {
                list.push((to.token.clone(), push));
            }
        }
        Box::pin(async { Outcome::Sent })
    }
}
