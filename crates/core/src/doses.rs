use crate::{Core, Draft, Error, Record, Result, model::Person, text::unit_code};
use hl_log::{Dose, Slot};
use hl_schema::{Id, Map, Moment, cbor, decimal, id_hex, parse_id, time};
use jiff::{Timestamp, ToSpan, civil::Date};

/// What to log for a medicine.
pub struct Take {
    pub medicine: Id,
    /// As planned if missing.
    pub dose: Option<Dose>,
    /// The slot ID, or `None` for a dose outside the plan.
    pub slot: Option<String>,
    pub at: Option<Moment>,
    pub note: Option<String>,
    /// Entries of the slot that the user has seen. Any other one there stops the write.
    pub known: Vec<String>,
}

/// `1.000` is one for some people and a thousand for others.
pub fn is_unclear(number: &str) -> bool {
    let Some((whole, rest)) = number.split_once(['.', ',']) else { return false };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    matches!(whole.len(), 1..=3) && !whole.starts_with('0') && rest.len() == 3 && digits(whole) && digits(rest)
}

/// "50 mg", "2.5 ml", "1 tablet".
pub fn parse_dose(text: &str) -> Result<Dose> {
    let (amount, unit) = text.trim().split_once(char::is_whitespace).unwrap_or((text.trim(), ""));
    let unit = unit.trim();
    if is_unclear(amount) {
        return Err(Error::usage(format!("{amount} can mean two numbers; write a thousand without a sign in between")));
    }
    // "400 mg or 600 mg" is not a dose. "1 000 mg" and "1 1/2 tablets" are, but not one of 1.
    let one = !unit.split_whitespace().any(|w| w == "or" || w.starts_with(|c: char| c.is_numeric()));
    if decimal(amount).is_none_or(|a| a.is_sign_negative()) || unit.is_empty() || !one {
        return Err(Error::usage("write a dose as a number and a unit, such as \"50 mg\""));
    }
    Ok(Dose { amount: amount.into(), unit: unit_code(unit).into() })
}

/// Slots at this time on the device's clock, or else in the zone of the plan.
fn matching(slots: Vec<Slot>, hhmm: &str) -> Result<Vec<Slot>> {
    let at = time::hhmm(hhmm).ok_or_else(|| Error::usage("write a time as HH:MM"))?;
    let end = at.strftime("T%H:%M").to_string();
    let (local, others): (Vec<Slot>, Vec<Slot>) = slots.into_iter().partition(|s| s.local.ends_with(&end));
    Ok(if local.is_empty() { others.into_iter().filter(|s| s.planned.ends_with(&end)).collect() } else { local })
}

impl Core {
    /// Finds a medicine by name, ignoring case, or by the beginning of its ID.
    pub fn find_medicine(&self, person: &Id, name: &str) -> Result<Id> {
        let state = self.state(person)?;
        let wanted = name.trim().to_lowercase();
        let named = |id: &str| parse_id(id).and_then(|i| state.medicine_name(&i));
        let found: Vec<String> = state
            .medicines()
            .into_iter()
            .map(|m| m.id)
            .filter(|id| named(id).is_some_and(|n| n.to_lowercase() == wanted))
            .collect();
        match &found[..] {
            [one] => parse_id(one).ok_or_else(|| Error::NotFound(one.clone())),
            [] => {
                let id = self.find(person, name).map_err(|_| Error::NotFound("a medicine with this name".into()))?;
                match state.event(&id) {
                    Some(e) if e.kind == "MedicineDefined" && !state.is_retracted(&id) => Ok(id),
                    _ => Err(Error::NotFound("a medicine with this name".into())),
                }
            }
            _ => Err(Error::usage("two medicines have this name; use the ID from `med list`")),
        }
    }

    pub fn slots(&self, person: &Id, day: Date) -> Result<Vec<Slot>> {
        Ok(self.state(person)?.slots(day, &self.time_zone(), self.now()))
    }

    /// Slots of a medicine from the day before to the day after a moment.
    pub fn slots_near(&self, person: &Id, medicine: &Id, at: Timestamp) -> Result<Vec<Slot>> {
        let day = self.time_zone().to_datetime(at).date();
        let id = id_hex(medicine);
        let mut out = Vec::new();
        for d in [day.yesterday(), Ok(day), day.tomorrow()].into_iter().flatten() {
            out.extend(self.slots(person, d)?.into_iter().filter(|s| s.medicine.as_ref() == Some(&id)));
        }
        Ok(out)
    }

    /// The open slot closest in time. Clients show it and ask; they never log it by themselves.
    pub fn nearest_open_slot(&self, person: &Id, medicine: &Id, at: Timestamp) -> Result<Option<Slot>> {
        let distance = |s: &Slot| time::utc(&s.instant).map(|t| (t.as_second() - at.as_second()).abs());
        let open = self.slots_near(person, medicine, at)?.into_iter().filter(|s| s.state.is_open());
        Ok(open.min_by_key(distance))
    }

    /// The slot of a day by its planned time.
    pub fn slot_at(&self, person: &Id, medicine: &Id, day: Date, hhmm: &str) -> Result<Slot> {
        let id = id_hex(medicine);
        let mut slots = self.slots(person, day)?;
        slots.retain(|s| s.medicine.as_ref() == Some(&id));
        let mut found = matching(slots, hhmm)?.into_iter();
        match (found.next(), found.next()) {
            (Some(s), None) => Ok(s),
            (None, _) => Err(Error::NotFound(format!("a planned dose at {hhmm} on {day}"))),
            _ => Err(Error::usage("two plans of this medicine have this time; stop one of them first")),
        }
    }

    /// The slot with this time that is closest to a moment: just after midnight, 23:00 is yesterday's.
    pub fn slot_near(&self, person: &Id, medicine: &Id, at: Timestamp, hhmm: &str) -> Result<Slot> {
        let slots = self.slots_near(person, medicine, at)?;
        let distance = |s: &Slot| time::utc(&s.instant).map(|t| (t.as_second() - at.as_second()).abs());
        let nearest = matching(slots, hhmm)?.into_iter().min_by_key(distance);
        let nearest = nearest.ok_or_else(|| Error::NotFound(format!("a planned dose at {hhmm} near this time")))?;
        // Two plans of one medicine can share a time. Then the day alone does not name the slot.
        let day = nearest.local.get(..10).and_then(time::date).unwrap_or_else(|| self.today());
        self.slot_at(person, medicine, day, hhmm)
    }

    /// Whether planned doses exist on that day.
    pub fn is_scheduled(&self, person: &Id, medicine: &Id, today: Date) -> Result<bool> {
        let id = id_hex(medicine);
        Ok(self.state(person)?.regimens().iter().any(|r| {
            r.medicine.as_ref() == Some(&id)
                && r.is_current(today)
                && r.versions.iter().any(|v| !v.schedule.is_as_needed())
        }))
    }

    /// The planned dose, if there is exactly one. The program never works one out.
    pub fn planned_dose(&self, person: &Id, take: &Take) -> Result<Dose> {
        let state = self.state(person)?;
        let at = take.at.as_ref().and_then(Moment::timestamp).unwrap_or_else(|| self.now());
        if let Some(slot) = &take.slot {
            let slots = self.slots_near(person, &take.medicine, at)?;
            let (regimen, planned) = time::slot(slot).ok_or_else(|| Error::usage("this is not a slot"))?;
            let of_day = self.slots(person, planned.date())?;
            let found = slots.into_iter().chain(of_day).find(|s| s.id == *slot);
            if let Some(c) = state.conflict_about(&id_hex(&regimen)) {
                return Err(Error::Conflict(Box::new(c.clone())));
            }
            return match found.as_ref().map(|s| &s.doses[..]) {
                Some([one]) => Ok(one.clone()),
                _ => Err(Error::usage("the plan has no dose for this slot; give the amount")),
            };
        }
        let id = id_hex(&take.medicine);
        let mut doses: Vec<Dose> = Vec::new();
        for r in state.regimens().into_iter().filter(|r| r.medicine.as_ref() == Some(&id)) {
            if let Some(c) = r.conflict {
                return Err(Error::Conflict(Box::new(c)));
            }
            if let Some(v) = r.on(self.time_zone().to_datetime(at).date()).filter(|v| v.schedule.is_as_needed()) {
                doses.push(v.dose.clone());
            }
        }
        doses.dedup_by(|a, b| a.same(b));
        match &doses[..] {
            [one] => Ok(one.clone()),
            _ => Err(Error::usage("give the amount, such as \"50 mg\"")),
        }
    }

    pub fn take(&mut self, person: &Id, take: Take, source: &'static str) -> Result<Record> {
        let dose = match &take.dose {
            Some(d) => d.clone(),
            None => self.planned_dose(person, &take)?,
        };
        let mut data = Map::from([
            ("medicine".into(), cbor::bytes(take.medicine)),
            ("amount".into(), cbor::text(dose.amount)),
            ("unit".into(), cbor::text(dose.unit)),
        ]);
        if let Some(slot) = take.slot {
            self.check_slot(person, &slot, Some(&take.medicine))?;
            data.insert("slot".into(), cbor::text(slot));
        }
        data.extend(take.note.map(|n| ("note".into(), cbor::text(n))));
        self.add_to_slot(person, Draft::new("DoseTaken", data, source).at(take.at), &take.known)
    }

    pub fn skip(
        &mut self,
        person: &Id,
        slot: &str,
        reason: Option<&str>,
        at: Option<Moment>,
        known: &[String],
        source: &'static str,
    ) -> Result<Record> {
        self.check_slot(person, slot, None)?;
        let mut data = Map::from([("slot".into(), cbor::text(slot))]);
        data.extend(reason.map(|r| ("reason".into(), cbor::text(r))));
        self.add_to_slot(person, Draft::new("DoseSkipped", data, source).at(at), known)
    }

    fn add_to_slot(&mut self, person: &Id, draft: Draft, known: &[String]) -> Result<Record> {
        let slot = draft.data.get("slot").and_then(|s| s.as_text()).map(str::to_owned);
        let unseen = |p: &Person| {
            let entries = slot.map(|s| p.state.slot_entries(&s)).unwrap_or_default();
            match entries.iter().any(|e| !known.contains(&e.id)) {
                true => Err(Error::Refused("somebody else just logged this dose; nothing was saved, look again")),
                false => Ok(()),
            }
        };
        Ok(self.add_if(person, vec![draft], unseen)?.remove(0))
    }

    fn check_slot(&self, person: &Id, slot: &str, medicine: Option<&Id>) -> Result<()> {
        let (regimen, _) = time::slot(slot).ok_or_else(|| Error::usage("this is not a slot"))?;
        let r = self.state(person)?.regimen(&regimen).ok_or_else(|| Error::NotFound("the plan of this slot".into()))?;
        match medicine {
            Some(m) if r.medicine != Some(id_hex(m)) => Err(Error::usage("this slot belongs to another medicine")),
            _ => Ok(()),
        }
    }

    /// What is already logged for a slot, to show before anything is added to it.
    pub fn slot(&self, person: &Id, slot: &str) -> Result<Option<Slot>> {
        let (_, planned) = time::slot(slot).ok_or_else(|| Error::usage("this is not a slot"))?;
        // Zones are up to 26 hours apart. The nearest days first.
        for n in [0i64, -1, 1, -2, 2] {
            let Ok(day) = planned.date().checked_add(n.days()) else { continue };
            if let Some(s) = self.slots(person, day)?.into_iter().find(|s| s.id == slot) {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }
}
