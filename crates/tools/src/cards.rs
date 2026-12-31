use crate::{Proposal, Session, write};
use hl_core::{Core, Error, Id, Record, Result, forms, parse_id, text};
use serde_json::{Value as Json, json};

#[derive(Clone, PartialEq)]
pub enum Outcome {
    Open,
    Saved(Id),
    Dropped,
}
#[derive(Clone)]
pub struct Card {
    pub proposal: Proposal,
    pub outcome: Outcome,
    /// The user changed it before saving.
    pub edited: bool,
    /// The document whose text it was read from.
    pub document: Option<String>,
}

/// Every proposal of one conversation, and what the user did with it. Only this saves, one card for one yes.
#[derive(Default)]
pub struct Cards {
    list: Vec<Card>,
}

impl Cards {
    pub fn add(&mut self, new: impl IntoIterator<Item = Proposal>) {
        self.add_from(new, None);
    }
    /// `document`: its name, if the proposals were read from one. The cards say so for as long as they wait.
    pub fn add_from(&mut self, new: impl IntoIterator<Item = Proposal>, document: Option<&str>) {
        let document = document.map(str::to_owned);
        let card = |proposal| Card { proposal, outcome: Outcome::Open, edited: false, document: document.clone() };
        self.list.extend(new.into_iter().map(card));
    }
    pub fn all(&self) -> &[Card] {
        &self.list
    }
    /// Takes back the cards of a turn that failed.
    pub fn truncate(&mut self, count: usize) {
        self.list.truncate(count);
    }

    fn open(&mut self, id: &str) -> Result<&mut Card> {
        let card = self.list.iter_mut().find(|c| c.proposal.id == id).ok_or(Error::NotFound("this card".into()))?;
        match card.outcome {
            Outcome::Open => Ok(card),
            // A second tap must not save it twice.
            Outcome::Saved(_) => Err(Error::Refused("this card is saved already")),
            Outcome::Dropped => Err(Error::Refused("this card was put away")),
        }
    }

    pub fn save(&mut self, core: &mut Core, s: &Session, id: &str) -> Result<Record> {
        let proposal = self.open(id)?.proposal.clone();
        let group = proposal.group.as_ref();
        let visits = self.list.iter().filter(|c| group.is_some() && c.proposal.group.as_ref() == group);
        let visit = visits.filter(|c| c.proposal.kind == "VisitResultRecorded").find_map(|c| match c.outcome {
            Outcome::Saved(id) => Some(id),
            _ => None,
        });
        // Until the visit itself is saved, the appointment is what the entries have in common.
        let appointment = || {
            let mut all = self.list.iter().filter(|c| group.is_some() && c.proposal.group.as_ref() == group);
            all.find_map(|c| c.proposal.data["appointment"].as_str().and_then(parse_id))
        };
        let lead = if proposal.kind == "VisitResultRecorded" { None } else { visit.or_else(appointment) };
        let saved = write::save(core, s, &proposal, lead.as_slice())?;
        let id = parse_id(&saved.id).ok_or_else(|| Error::NotFound("the saved entry".into()))?;
        self.open(&proposal.id)?.outcome = Outcome::Saved(id);
        Ok(saved)
    }
    pub fn drop(&mut self, id: &str) -> Result<()> {
        self.open(id)?.outcome = Outcome::Dropped;
        Ok(())
    }
    /// The user changed the card. It is checked again as a whole, and still waits. `time` is local; `None` leaves it.
    pub fn edit(&mut self, core: &mut Core, s: &Session, id: &str, data: Json, time: Option<&str>) -> Result<()> {
        let old = self.open(id)?.proposal.clone();
        let at = time.map(|t| core.moment_of(t)).transpose()?.or(old.at);
        let new = write::make(core, s, old.id, &old.kind, data, at, old.refs, old.group);
        let new = new.map_err(|e| Error::usage(e.0["error"].as_str().unwrap_or("this cannot be saved")))?;
        let card = self.open(id)?;
        (card.proposal, card.edited) = (new, true);
        Ok(())
    }
    /// Looks again what is logged by now, for example after a save was refused.
    pub fn look_again(&mut self, core: &mut Core, s: &Session, id: &str) -> Result<()> {
        let card = self.open(id)?;
        let (data, edited) = (card.proposal.data.clone(), card.edited);
        self.edit(core, s, id, data, None)?;
        self.open(id)?.edited = edited;
        Ok(())
    }
}

impl Card {
    /// For the screen: everything that will be saved, in words, and for whom.
    pub fn shown(&self, core: &Core) -> Result<Json> {
        let p = &self.proposal;
        let person = parse_id(&p.person).ok_or_else(|| Error::NotFound("this person".into()))?;
        let words = text::Words { exact: Some(core.today()), ..core.words(&person, true)? };
        let fields: Vec<Json> = words
            .details(&p.kind, &p.data)
            .into_iter()
            .map(|(name, value)| json!({"name": forms::label(&name.replace(' ', "_")), "value": value}))
            .collect();
        let state = match self.outcome {
            Outcome::Open => "open",
            Outcome::Saved(_) => "saved",
            Outcome::Dropped => "dropped",
        };
        let saved = if let Outcome::Saved(id) = self.outcome { Some(hl_core::id_hex(&id)) } else { None };
        let read = self.document.as_ref().map(|name| {
            format!(
                "Read from “{}”. Letters and numbers can be misread: compare them with the document.",
                text::clean(name)
            )
        });
        let notes: Vec<&String> = read.iter().chain(&p.notes).collect();
        let private = hl_core::type_def(&p.kind).and_then(|t| t.collection).is_some_and(hl_core::is_private);
        Ok(json!({
            "id": p.id, "person": p.person, "person_name": core.person_info(&person)?.name, "type": p.kind,
            "title": forms::title(&p.kind), "fields": fields, "notes": notes, "private": private,
            "when": p.at.as_ref().map(|m| text::moment(&json!({"local": m.local, "zone": m.zone}))),
            "data": p.data, "state": state, "record": saved, "edited": self.edited,
        }))
    }
}
