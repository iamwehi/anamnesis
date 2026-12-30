use hl_core::{AiAsk, Core, Error, Record, Result, parse_id};
use hl_tools::{Answer, Card, Cards, Outcome, Session};
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeSet,
    fs::{File, TryLockError},
    path::Path,
    time::Duration,
};

const LOCK: &str = "app.lock";

/// Whether the app runs and can ask the user. The system gives the lock back when the app ends, however it ends.
pub fn is_running(directory: &Path) -> bool {
    File::open(directory.join(LOCK)).is_ok_and(|f| matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// One call of an AI, and the entries that it wants to make.
pub struct Entry {
    pub ask: AiAsk,
    session: Session,
    cards: Cards,
}
impl Entry {
    pub fn cards(&self) -> &[Card] {
        self.cards.all()
    }
    fn is_open(&self) -> bool {
        self.cards().iter().any(|c| c.outcome == Outcome::Open)
    }
    /// What the AI is told. Not what the user changed: that is read again with the other tools.
    fn answer(&self) -> Json {
        let one = |c: &Card| match &c.outcome {
            Outcome::Saved(id) => {
                json!({"type": c.proposal.kind, "saved": true, "id": hl_core::id_hex(id), "changed_by_user": c.edited})
            }
            _ => json!({"type": c.proposal.kind, "saved": false}),
        };
        json!({"result": {"entries": self.cards().iter().map(one).collect::<Vec<_>>()}})
    }
}

/// What the AIs on this computer wait for.
pub struct Desk {
    _lock: File,
    begun: bool,
    list: Vec<Entry>,
}

impl Desk {
    /// `None` if the app runs already.
    pub fn open(directory: &Path) -> Result<Option<Self>> {
        let path = directory.join(LOCK);
        // Windows locks no file that was opened only to append.
        let lock =
            File::options().create(true).read(true).append(true).open(path).map_err(hl_core::StoreError::from)?;
        // `is_running` holds it for a moment, too.
        for _ in 0..20 {
            match lock.try_lock() {
                Ok(()) => return Ok(Some(Self { _lock: lock, begun: false, list: vec![] })),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
                Err(TryLockError::Error(e)) => return Err(hl_core::StoreError::from(e).into()),
            }
        }
        Ok(None)
    }

    /// Fetches what was asked since the last time. Returns whether there is something new to show.
    pub fn look(&mut self, core: &mut Core) -> Result<bool> {
        if !self.begun {
            core.forget_shown()?;
            self.begun = true;
        }
        // Nobody can say yes to a card of a record that is gone, and it must not stand in the way of the others.
        let (gone, list) = std::mem::take(&mut self.list)
            .into_iter()
            .partition::<Vec<_>, _>(|e| core.person_info(e.session.person()).is_err());
        self.list = list;
        for e in gone {
            // An answer would need the key of the record. Without one the AI hears that the app did not answer.
            core.forget_ask(&e.ask.id)?;
        }
        let mut new = false;
        for ask in core.asked()? {
            match propose(core, &ask) {
                Ok(entry) => {
                    self.list.push(entry);
                    new = true;
                }
                Err(answer) => core.answer_ai(&ask, &answer)?,
            }
        }
        Ok(new)
    }
    /// What still waits for the user, the oldest first.
    pub fn list(&self) -> &[Entry] {
        &self.list
    }

    fn find(&mut self, card: &str) -> Result<usize> {
        let has = |e: &Entry| e.cards().iter().any(|c| c.proposal.id == card);
        self.list.iter().position(has).ok_or(Error::NotFound("this card".into()))
    }
    /// The user said yes to this one card.
    pub fn save(&mut self, core: &mut Core, card: &str) -> Result<Record> {
        let i = self.find(card)?;
        let e = &mut self.list[i];
        let saved = e.cards.save(core, &e.session, card)?;
        self.finish(core, i)?;
        Ok(saved)
    }
    pub fn put_away(&mut self, core: &mut Core, card: &str) -> Result<()> {
        let i = self.find(card)?;
        self.list[i].cards.drop(card)?;
        self.finish(core, i)
    }
    pub fn edit(&mut self, core: &mut Core, card: &str, data: Json, time: Option<&str>) -> Result<()> {
        let i = self.find(card)?;
        let e = &mut self.list[i];
        e.cards.edit(core, &e.session, card, data, time)
    }
    pub fn look_again(&mut self, core: &mut Core, card: &str) -> Result<()> {
        let i = self.find(card)?;
        let e = &mut self.list[i];
        e.cards.look_again(core, &e.session, card)
    }
    /// After the last card of a call the AI gets its answer.
    fn finish(&mut self, core: &mut Core, i: usize) -> Result<()> {
        if self.list[i].is_open() {
            return Ok(());
        }
        let e = self.list.remove(i);
        core.answer_ai(&e.ask, &e.answer())
    }
}

/// The app does not believe what stands in the question: it checks the access and makes the proposals itself.
fn propose(core: &mut Core, ask: &AiAsk) -> std::result::Result<Entry, Json> {
    let error = |e: Error| json!({"error": e.to_string()});
    let person = parse_id(&ask.person).ok_or_else(|| json!({"error": "there is no such person"}))?;
    if !core.ai_access(&ask.ai, &person).map_err(error)?.is_some_and(|a| a.write) {
        return Err(json!({"error": "this AI may not propose entries for this person"}));
    }
    let session = Session::new(person, "mcp");
    let made = hl_tools::call(core, &session, &ask.tool, &ask.arguments);
    let collection = |kind: &str| hl_core::type_def(kind).and_then(|t| t.collection).map(str::to_owned);
    let mut collections: BTreeSet<String> = BTreeSet::new();
    if let Ok(Answer::Proposals(list)) = &made {
        collections.extend(list.iter().filter_map(|p| collection(&p.kind)));
    }
    if collections.is_empty() {
        collections.insert(crate::looks_in(&ask.tool).into());
    }
    let collections: Vec<String> = collections.into_iter().collect();
    core.log_ai_access(&person, &ask.ai, &ask.tool, &collections).map_err(error)?;
    match made {
        Ok(Answer::Proposals(list)) => {
            let mut cards = Cards::default();
            cards.add(list);
            Ok(Entry { ask: ask.clone(), session, cards })
        }
        Ok(Answer::Read { .. }) => Err(json!({"error": "this tool does not need the app"})),
        Err(refusal) => Err(refusal.0),
    }
}
