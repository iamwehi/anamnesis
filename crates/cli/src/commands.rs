use crate::{Output, args::*, input, mcp, network, render, visible};
use hl_core::{
    Conflict, Core, Draft, Env, Error, Id, KeyFile, Keyring, Moment, Record, RecoveryFile, Result, SecretStore, Slot,
    Take, is_private, parse_dose,
    text::{self, Words},
    time,
};
use serde_json::{Map as JsonMap, Value as Json, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The real clock. Test builds can fix it, so that whole outputs can be compared.
fn environment(zone: Option<String>) -> Result<Env> {
    #[allow(unused_mut)]
    let mut env = Env::system(zone)?;
    #[cfg(debug_assertions)]
    if let Some(now) = std::env::var("HL_TEST_NOW").ok().and_then(|t| t.parse::<jiff::Timestamp>().ok()) {
        env.clock = Box::new(move || now);
    }
    Ok(env)
}

pub struct Context {
    pub directory: PathBuf,
    pub secrets: Box<dyn SecretStore>,
    person: Option<String>,
    zone: Option<String>,
    include_private: bool,
    stdin_json: bool,
}

impl Context {
    pub fn environment(&self) -> Result<Env> {
        environment(self.zone.clone())
    }
}

pub fn run(cli: Cli) -> Result<Output> {
    let directory = cli.data_dir.clone().map_or_else(hl_core::default_directory, Ok)?;
    let secrets: Box<dyn SecretStore> = match cli.key_file {
        Some(path) => Box::new(KeyFile(path)),
        None => Box::new(Keyring::new(&directory)),
    };
    let c = Context {
        directory,
        secrets,
        person: cli.person,
        zone: cli.zone,
        include_private: cli.include_private,
        stdin_json: cli.json_from_stdin,
    };
    match cli.command {
        Command::Init { name } => init(&c, name),
        Command::Restore { backup, recovery } => restore(&c, &backup, &recovery),
        Command::Device(DeviceCommand::Pair { server }) => network::pair(&c, &server),
        command => {
            let core = Core::open(&c.directory, c.secrets.as_ref(), environment(c.zone.clone())?)?;
            Session { core, c }.run(command)
        }
    }
}

fn init(c: &Context, name: Option<String>) -> Result<Output> {
    if hl_core::database_path(&c.directory).exists() {
        return Err(Error::Refused("a health record already exists here"));
    }
    let name = match name.or_else(|| c.person.clone()) {
        Some(n) => n,
        None if input::is_interactive() => input::ask("Name of the first person: "),
        None => return Err(Error::usage("say who the first person is: hl init NAME")),
    };
    if name.trim().is_empty() {
        return Err(Error::usage("a person needs a name"));
    }
    let mut core = Core::create(&c.directory, c.secrets.as_ref(), environment(c.zone.clone())?)?;
    let person = core.add_person(&name, "cli")?;
    let text = format!(
        "Created a health record for {}.\n\n\
         Only this computer can open it. If you lose it, the data is gone, and nobody can get it back.\n\
         Make a recovery file (`hl recovery export PATH`) and a backup (`hl backup PATH`), and keep them apart.",
        person.name
    );
    Ok(Output::new(text, json!({ "person": person })))
}

fn restore(c: &Context, backup: &Path, recovery: &Path) -> Result<Output> {
    let backup = hl_core::Backup::load(backup)?;
    let recovery = RecoveryFile::load(recovery)?;
    let restored = Core::restore(&c.directory, c.secrets.as_ref(), environment(c.zone.clone())?, &backup, &recovery)?;
    let people = restored.core.people();
    let mut text = "Restored.\n".to_owned();
    people.iter().for_each(|p| text += &format!("  {}\n", p.name));
    if restored.damaged {
        text += "Part of the backup is damaged. Everything up to the damage was restored. Keep the backup file.\n";
    }
    let mut out = Output::new(text, json!({ "people": people, "damaged": restored.damaged }));
    out.code = if restored.damaged { 3 } else { 0 };
    Ok(out)
}

struct Taken {
    amount: Option<String>,
    time: Option<String>,
    slot: Option<String>,
    date: Option<String>,
    one_time: bool,
    note: Option<String>,
}

struct Session {
    core: Core,
    c: Context,
}

/// By the ending of the name. Only for showing the file; nothing is opened because of it.
fn media_type(file: &Path) -> &'static str {
    let ending = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "pdf" => "application/pdf",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "heic" => "image/heic",
        "tif" | "tiff" => "image/tiff",
        "dcm" => "application/dicom",
        "txt" => "text/plain",
        "csv" => "text/csv",
        _ => "application/octet-stream",
    }
}

fn data(pairs: impl IntoIterator<Item = (&'static str, Option<Json>)>) -> Json {
    Json::Object(pairs.into_iter().filter_map(|(k, v)| Some((k.to_owned(), v?))).collect::<JsonMap<_, _>>())
}
fn txt(s: Option<String>) -> Option<Json> {
    s.map(Json::String)
}
fn clinician(name: Option<String>) -> Option<Json> {
    name.map(|n| json!({ "name": n }))
}

impl Session {
    fn person(&self) -> Result<Id> {
        self.core.choose_person(self.c.person.as_deref())
    }

    /// Saves one entry and says for whom.
    fn save(&mut self, person: &Id, kind: &str, data: Json, at: Option<Moment>, refs: Vec<Id>) -> Result<Output> {
        let draft = Draft::from_json(kind, &data, "cli")?.at(at).refs(refs);
        let saved = self.core.add(person, draft)?;
        self.saved(person, &saved)
    }
    fn saved(&self, person: &Id, r: &Record) -> Result<Output> {
        let info = self.core.person_info(person)?;
        let id = self.core.short_id(person, &r.id);
        let line = self.words(person)?.line(r);
        let text = format!("Saved for {}: {line}, at {}  {id}", info.name, text::moment(&r.at));
        self.with_person(person, text, json!({ "saved": r }))
    }

    fn words(&self, person: &Id) -> Result<Words<'_>> {
        self.core.words(person, self.c.include_private)
    }

    /// Adds the person and any warnings to an answer about one record.
    fn with_person(&self, person: &Id, text: impl Into<String>, mut json: Json) -> Result<Output> {
        let info = self.core.person_info(person)?;
        let mut warnings = self.broken();
        if info.damaged {
            warnings.push(format!(
                "part of the record of {} is damaged, and what is shown may be incomplete. Run `hl verify`.",
                info.name
            ));
        }
        for (_, why) in self.core.sync_problems().iter().filter(|(id, _)| id.is_none_or(|id| id == *person)) {
            warnings.push(format!("{why}. See `hl status`."));
        }
        json["person"] = json!({"id": info.id, "name": info.name, "color": info.color});
        json["warnings"] = json!(warnings);
        Ok(Output::new(text, json))
    }

    fn broken(&self) -> Vec<String> {
        let one = |(id, why): (String, String)| format!("the record {id} cannot be opened: {why}");
        self.core.broken_records().into_iter().map(one).collect()
    }

    /// An entry named by the user. Private ones only when asked for.
    fn entry(&self, person: &Id, id: &str) -> Result<Id> {
        let found = self.core.find(person, id)?;
        if self.core.state(person)?.collection(&found).is_some_and(is_private) && !self.c.include_private {
            return Err(Error::Refused("this entry is private; add --include-private"));
        }
        Ok(found)
    }
    fn is_visible(&self, r: &Record) -> bool {
        self.c.include_private || !is_private(&r.collection)
    }
    fn time(&self, t: Option<String>) -> Result<Option<Moment>> {
        t.map(|t| input::moment(&self.core, &t)).transpose()
    }

    fn run(mut self, command: Command) -> Result<Output> {
        match command {
            Command::Init { .. } | Command::Restore { .. } => {
                Err(Error::Refused("a health record already exists here"))
            }
            Command::Person(PersonCommand::Add { name }) => {
                let p = self.core.add_person(&name, "cli")?;
                Ok(Output::new(format!("Added {}.", p.name), json!({ "person": p })))
            }
            Command::Person(PersonCommand::List) => {
                let people = self.core.people();
                let line = |p: &hl_core::PersonInfo| {
                    let more = if p.damaged { "  [damaged]" } else { "" };
                    format!("{}  {}  {}{more}\n", p.name, p.role.unwrap_or("-"), &p.id[..8])
                };
                Ok(Output::new(
                    people.iter().map(line).collect::<String>(),
                    json!({ "people": people, "warnings": self.broken() }),
                ))
            }
            Command::Person(PersonCommand::Delete { name, yes }) => {
                let person = self.core.find_person(&name)?;
                network::delete_person(self.core, &person, yes)
            }
            Command::DeleteAccount { yes } => {
                network::delete_account(self.core, yes)?;
                hl_core::erase(&self.c.directory, self.c.secrets.as_ref())?;
                Ok(Output::new("Deleted your account and everything on this computer.", json!({ "deleted": true })))
            }
            Command::Recovery(RecoveryCommand::Export { path }) => {
                let core = Mutex::new(self.core);
                let http = {
                    let core = core.lock().map_err(|_| Error::Refused("the command was interrupted"))?;
                    core.server().map(hl_core::Http::new).transpose()?
                };
                hl_core::export_recovery(&core, http.as_ref().map(|h| h as &dyn hl_core::Transport), &path)?;
                let text = format!(
                    "Wrote the recovery file to {}.\n\n\
                     WARNING: whoever has this file and a copy of your data can open everything.\n\
                     Do not store it next to the backup. Print it, or keep it on a stick in a safe place.\n\n\
                     It does not open backups you made before now. Make a new one with `hl backup PATH`.",
                    path.display()
                );
                Ok(Output::new(text, json!({ "path": path })))
            }
            Command::Backup { path } => {
                self.core.save_backup(&path)?;
                let text = format!(
                    "Wrote the backup to {}. It is encrypted. To open it you need a recovery file.",
                    path.display()
                );
                let mut warnings = self.broken();
                for p in self.core.people() {
                    let files = hl_core::parse_id(&p.id).map_or(Ok(0), |id| self.core.unsent_files(&id))?;
                    if files > 0 {
                        warnings.push(format!(
                            "{files} attached files of {} are only on this computer, and a backup does not hold files. \
                             Sync, or keep the originals.",
                            p.name
                        ));
                    }
                }
                if !self.core.has_recovery() {
                    warnings.push(
                        "there is no recovery file yet, so if you lose this computer NOTHING can open this backup. Run \
                         `hl recovery export PATH`, then make a new backup."
                            .into(),
                    );
                }
                Ok(Output::new(text, json!({ "path": path, "warnings": warnings })))
            }
            Command::Verify => self.verify(),
            Command::Sync { server, recovery } => network::sync(self.core, server, recovery),
            Command::Status => network::status(self.core),
            Command::Device(command) => network::device(self.core, command),
            Command::Share(command) => {
                let person = self.person()?;
                network::share(self.core, &person, command)
            }
            Command::App(command) => {
                let person = self.person()?;
                network::app(self.core, &person, command)
            }
            Command::Mcp { ai, command } => {
                let person = self.person()?;
                mcp::run(self.core, self.c.directory, person, ai, command)
            }
            Command::Save { id, path } => {
                let person = self.person()?;
                let id = self.entry(&person, &id)?;
                network::save_file(self.core, &person, &id, &path)
            }
            command => {
                let person = self.person()?;
                self.for_person(&person, command)
            }
        }
    }

    fn attach(&mut self, p: &Id, file: &Path, to: Option<String>) -> Result<Output> {
        let about = to.map(|id| self.entry(p, &id)).transpose()?;
        let cannot = |e: std::io::Error| Error::usage(format!("cannot read {}: {e}", file.display()));
        let info = std::fs::metadata(file).map_err(cannot)?;
        if !info.is_file() {
            return Err(Error::usage("this is not a file"));
        }
        // Before it is read into memory.
        if info.len() > hl_core::MAX_FILE as u64 {
            return Err(Error::usage("a file can have up to 25 MB"));
        }
        let data = std::fs::read(file).map_err(cannot)?;
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let saved = self.core.attach(p, &name, media_type(file), &data, about, "cli")?;
        self.saved(p, &saved)
    }

    fn export(&mut self, p: &Id, format: ExportFormat, path: &Path, yes: bool) -> Result<Output> {
        let name = self.core.person_info(p)?.name;
        input::agree(
            &format!("The file will NOT be encrypted: whoever has it can read the health record of {name}. Write it?"),
            yes,
        )?;
        let (content, mut left_out) = match format {
            ExportFormat::Json => (format!("{:#}\n", self.core.export_json(p, self.c.include_private)?), vec![]),
            ExportFormat::Fhir => {
                (self.core.export_fhir(p)?, vec!["private entries, notes and files have no place in this format"])
            }
        };
        if matches!(format, ExportFormat::Json) {
            left_out.push("the content of attached files is not in it; use `hl save`");
            let private = self.core.state(p)?.timeline().iter().any(|r| is_private(&r.collection));
            if private && !self.c.include_private {
                left_out.push("private entries were left out; add --include-private to include them");
            }
        }
        hl_core::save_new_file(path, content.as_bytes())?;
        let text = format!("Wrote the record of {name} to {}. This file is NOT encrypted.", path.display());
        let mut out = self.with_person(p, text, json!({ "path": path }))?;
        if let Some(w) = out.json["warnings"].as_array_mut() {
            w.extend(left_out.into_iter().map(|t| json!(t)));
        }
        Ok(out)
    }

    fn verify(&mut self) -> Result<Output> {
        let results = self.core.verify()?;
        let mut text = String::new();
        for v in &results {
            text += &format!("{}: {} entries in {} logs", v.person.name, v.entries, v.logs);
            text += if v.damaged.is_empty() { ", all chains and signatures are valid\n" } else { ", DAMAGED\n" };
            v.damaged.iter().for_each(|d| text += &format!("  damaged: {d}\n"));
            v.ignored.iter().for_each(|d| text += &format!("  ignored: {d}\n"));
            if v.deleted > 0 {
                text += &format!("  {} deleted entries\n", v.deleted);
            }
            if v.no_key > 0 {
                text += &format!("  no key for {} entries\n", v.no_key);
            }
            let id = hl_core::parse_id(&v.person.id).filter(|_| self.core.server().is_some());
            let waiting = id.map_or(Ok(0), |id| self.core.unsent(&id))?;
            if waiting > 0 {
                text += &format!("  {waiting} entries are not sent yet\n");
            }
        }
        let broken = self.core.broken_records();
        broken.iter().for_each(|(id, why)| text += &format!("record {id}: CANNOT BE OPENED: {why}\n"));
        let damaged = !broken.is_empty() || results.iter().any(|v| !v.damaged.is_empty());
        let mut out = Output::new(text, json!({ "valid": !damaged, "people": results, "broken": broken }));
        out.code = if damaged { 3 } else { 0 };
        Ok(out)
    }

    fn for_person(&mut self, p: &Id, command: Command) -> Result<Output> {
        match command {
            Command::Med(c) => self.med(p, c),
            Command::Due { date } => self.due(p, date),
            Command::Attach { file, to } => self.attach(p, &file, to),
            Command::Export { format, path, yes } => self.export(p, format, &path, yes),
            Command::Take { medicine, amount, time, slot, date, one_time, note } => {
                self.take(p, &medicine, Taken { amount, time, slot, date, one_time, note })
            }
            Command::Skip { medicine, slot, date, reason } => {
                let m = self.core.find_medicine(p, &medicine)?;
                let day = input::date(&self.core, date.as_deref())?;
                let slot = self.core.slot_at(p, &m, day, &slot)?;
                let known = self.ask_if_logged(p, &slot)?;
                let r = self.core.skip(p, &slot.id, reason.as_deref(), None, &known, "cli")?;
                self.saved(p, &r)
            }
            Command::Symptom(SymptomCommand::Add { name, severity, time, note }) => {
                let (severity, max) = match severity {
                    Some(s) => input::severity(&s).map(|(a, b)| (Some(a), b))?,
                    None => (None, None),
                };
                let at = self.time(time)?;
                let d = data([
                    ("name", Some(json!(name))),
                    ("severity", severity),
                    ("scale_max", max),
                    ("note", txt(note)),
                ]);
                self.save(p, "SymptomObserved", d, at, vec![])
            }
            Command::Symptom(SymptomCommand::End { id }) => self.close(p, "SymptomResolved", "symptom", &id, data([])),
            Command::Measure { kind, values, time, note } => {
                let at = self.time(time)?;
                let d = data([
                    ("kind", Some(json!(kind))),
                    ("values", Some(input::measurements(&values)?.into())),
                    ("note", txt(note)),
                ]);
                self.save(p, "MeasurementRecorded", d, at, vec![])
            }
            Command::Appt(c) => self.appointment(p, c),
            Command::Visit(VisitCommand::Add { appt, summary, findings, follow_up, with }) => {
                let appt = appt.map(|a| self.entry(p, &a)).transpose()?;
                let d = data([
                    ("appointment", appt.map(|a| json!(hl_core::id_hex(&a)))),
                    ("clinician", clinician(with)),
                    ("summary", Some(json!(summary))),
                    ("findings", txt(findings)),
                    ("follow_up", txt(follow_up)),
                ]);
                self.save(p, "VisitResultRecorded", d, None, appt.into_iter().collect())
            }
            Command::Diagnosis(DiagnosisCommand::Add { name, confirmed, since, .. }) => {
                let status = if confirmed { "confirmed" } else { "suspected" };
                let d = data([("name", Some(json!(name))), ("status", Some(json!(status))), ("since", txt(since))]);
                self.save(p, "DiagnosisRecorded", d, None, vec![])
            }
            Command::Diagnosis(DiagnosisCommand::Close { id, outcome, note }) => self.close(
                p,
                "DiagnosisClosed",
                "diagnosis",
                &id,
                data([("outcome", Some(json!(outcome))), ("note", txt(note))]),
            ),
            Command::Test(TestCommand::Add { name, taken, results, laboratory }) => {
                let results = results.iter().map(|r| input::test_result(r)).collect::<Result<Vec<_>>>()?;
                let d = data([
                    ("name", Some(json!(name))),
                    ("taken", Some(json!(taken))),
                    ("laboratory", txt(laboratory)),
                    ("results", Some(results.into())),
                ]);
                self.save(p, "TestResultRecorded", d, None, vec![])
            }
            Command::Allergy(AllergyCommand::Add { substance, reaction, severity, intolerance }) => {
                let kind = if intolerance { "intolerance" } else { "allergy" };
                let d = data([
                    ("substance", Some(json!(substance))),
                    ("kind", Some(json!(kind))),
                    ("reaction", txt(reaction)),
                    ("severity", txt(severity)),
                ]);
                self.save(p, "AllergyRecorded", d, None, vec![])
            }
            Command::Allergy(AllergyCommand::End { id, reason }) => {
                self.close(p, "AllergyEnded", "allergy", &id, data([("reason", txt(reason))]))
            }
            Command::Allergy(AllergyCommand::None { confirmed_by }) => {
                if matches!(self.core.state(p)?.allergies(), hl_core::Allergies::Active { .. }) {
                    return Err(Error::Refused("active allergies are recorded; end them first"));
                }
                self.save(p, "NoKnownAllergies", data([("confirmed_by", txt(confirmed_by))]), None, vec![])
            }
            Command::Card => self.card(p),
            Command::Add { kind, time } => {
                if !self.c.stdin_json {
                    return Err(Error::usage("give the data as JSON: hl add TYPE --json -"));
                }
                let at = self.time(time)?;
                let d = input::json_from_stdin()?;
                match (kind.as_str(), d["target"].as_str()) {
                    // The data of a correction is read by the type of its target.
                    ("EventCorrected", Some(target)) => {
                        let id = self.entry(p, target)?;
                        self.core.correct(p, &id, &d["data"], d["reason"].as_str(), "cli")?;
                        self.changed(p, &id, "Corrected")
                    }
                    ("ConflictResolved", _) => Err(Error::usage("use hl resolve")),
                    _ => self.save(p, &kind, d, at, vec![]),
                }
            }
            Command::Timeline { since, kind } => self.timeline(p, since, kind),
            Command::Show { id } => {
                let id = self.entry(p, &id)?;
                let state = self.core.state(p)?;
                let r = state.record(&id).ok_or_else(|| Error::NotFound(hl_core::id_hex(&id)))?;
                self.with_person(p, self.full(p, &r)?, json!({ "entry": r }))
            }
            Command::History { id } => {
                let id = self.entry(p, &id)?;
                let list = self.core.state(p)?.history(&id);
                let blocks = list.iter().map(|r| self.full(p, r)).collect::<Result<Vec<_>>>()?;
                self.with_person(p, blocks.join("\n"), json!({ "history": list }))
            }
            Command::Correct { id, reason } => {
                if !self.c.stdin_json {
                    return Err(Error::usage("give the new data as JSON: hl correct ID --json -"));
                }
                let id = self.entry(p, &id)?;
                let new = input::json_from_stdin()?;
                self.core.correct(p, &id, &new, reason.as_deref(), "cli")?;
                self.changed(p, &id, "Corrected")
            }
            Command::Retract { id, reason } => {
                let id = self.entry(p, &id)?;
                self.core.retract(p, &id, reason.as_deref(), "cli")?;
                self.changed(p, &id, "Retracted")
            }
            Command::Conflicts => self.conflicts(p),
            Command::Resolve { ids, keep, keep_none, reason } => {
                if keep.is_empty() && !keep_none {
                    return Err(Error::usage("say which entries count with --keep ID, or --keep-none if none does"));
                }
                let find = |list: &[String]| list.iter().map(|i| self.entry(p, i)).collect::<Result<Vec<_>>>();
                let (ids, keep) = (find(&ids)?, find(&keep)?);
                let r = self.core.resolve(p, &ids, &keep, reason.as_deref(), "cli")?;
                let name = self.core.person_info(p)?.name;
                let left = self.core.state(p)?.conflicts().len();
                let text = format!(
                    "Resolved for {name}: {} of {} entries count. Open conflicts: {left}",
                    keep.len(),
                    ids.len()
                );
                self.with_person(p, text, json!({ "saved": r, "open_conflicts": left }))
            }
            _ => Err(Error::usage("unknown command")),
        }
    }

    fn close(&mut self, p: &Id, kind: &str, field: &str, id: &str, mut d: Json) -> Result<Output> {
        let id = self.entry(p, id)?;
        d[field] = json!(hl_core::id_hex(&id));
        self.save(p, kind, d, None, vec![])
    }

    fn changed(&self, p: &Id, id: &Id, what: &str) -> Result<Output> {
        let state = self.core.state(p)?;
        let r = state.record(id).ok_or_else(|| Error::NotFound(hl_core::id_hex(id)))?;
        let text = format!("{what} for {}: {}", self.core.person_info(p)?.name, self.words(p)?.line(&r));
        self.with_person(p, text, json!({ "entry": r }))
    }

    fn full(&self, p: &Id, r: &Record) -> Result<String> {
        let mut out = format!("{}  {}\n", text::type_title(&r.kind), r.id);
        out += &format!("  at: {}\n", text::moment(&r.at));
        out += &format!("  recorded: {} by {} ({})\n", r.recorded, self.core.author_name(&r.author), r.source);
        for (n, data) in text::versions(r).into_iter().enumerate() {
            if !r.versions.is_empty() {
                out += &format!("  version {}\n", n + 1);
            }
            for (name, value) in self.words(p)?.details(&r.kind, data) {
                out += &format!("  {name}: {}\n", value.replace('\n', "\n      "));
            }
        }
        if r.retracted {
            out += "  RETRACTED\n";
        } else if r.set_aside {
            out += "  DOES NOT COUNT: a conflict was resolved in favour of another entry\n";
        } else if !r.versions.is_empty() {
            out += &format!("  CONFLICT: {} contradicting versions, see `hl conflicts`\n", r.versions.len());
        } else if r.corrected {
            out += "  corrected, see `hl history`\n";
        }
        Ok(out)
    }

    fn med(&mut self, p: &Id, c: MedCommand) -> Result<Output> {
        match c {
            MedCommand::Add { name, form, strength } => {
                if self.core.find_medicine(p, &name).is_ok() {
                    return Err(Error::Refused("this medicine is already in the record"));
                }
                let d = data([("name", Some(json!(name))), ("form", txt(form)), ("strength", txt(strength))]);
                self.save(p, "MedicineDefined", d, None, vec![])
            }
            MedCommand::Start { medicine, dose, schedule, from, until, by, reason } => {
                let m = self.core.find_medicine(p, &medicine)?;
                let from = input::date(&self.core, from.as_deref())?;
                let schedule = input::schedule(&self.core, &schedule, from, None)?;
                let schedule =
                    schedule.ok_or_else(|| Error::usage("say how often: --daily, --days, --every or --as-needed"))?;
                let dose = parse_dose(&dose)?;
                let d = data([
                    ("medicine", Some(json!(hl_core::id_hex(&m)))),
                    ("dose", Some(json!(dose))),
                    ("schedule", Some(schedule)),
                    ("start", Some(json!(from.to_string()))),
                    ("end", self.end(until, from)?),
                    ("prescriber", clinician(by)),
                    ("reason", txt(reason)),
                ]);
                self.save(p, "RegimenStarted", d, None, vec![])
            }
            MedCommand::Change { regimen, from, dose, schedule, until, by, reason } => {
                let r = self.regimen(p, &regimen)?;
                let from = input::date(&self.core, Some(&from))?;
                let plan = self.core.state(p)?.regimen(&r);
                let day = from.to_string();
                let before = plan.iter().flat_map(|p| &p.versions).rfind(|v| v.from <= day).map(|v| &v.schedule.0);
                let d = data([
                    ("regimen", Some(json!(hl_core::id_hex(&r)))),
                    ("effective", Some(json!(day))),
                    ("dose", dose.map(|d| parse_dose(&d)).transpose()?.map(|d| json!(d))),
                    ("schedule", input::schedule(&self.core, &schedule, from, before)?),
                    ("end", self.end(until, from)?),
                    ("changed_by", clinician(by)),
                    ("reason", txt(reason)),
                ]);
                self.save(p, "RegimenChanged", d, None, vec![])
            }
            MedCommand::Stop { regimen, from, reason } => {
                let r = self.regimen(p, &regimen)?;
                let from = input::date(&self.core, Some(&from))?;
                let d = data([
                    ("regimen", Some(json!(hl_core::id_hex(&r)))),
                    ("effective", Some(json!(from.to_string()))),
                    ("reason", txt(reason)),
                ]);
                self.save(p, "RegimenStopped", d, None, vec![])
            }
            MedCommand::List { all } => self.medicines(p, all),
            MedCommand::History { medicine } => {
                let m = hl_core::id_hex(&self.core.find_medicine(p, &medicine)?);
                let state = self.core.state(p)?;
                let regimens: Vec<_> =
                    state.regimens().into_iter().filter(|r| r.medicine.as_ref() == Some(&m)).collect();
                let mut out =
                    format!("{}\n", regimens.first().and_then(|r| r.medicine_name.clone()).unwrap_or(medicine));
                regimens.iter().for_each(|r| out += &render::regimen(&self.core, p, r, true));
                if regimens.is_empty() {
                    out += "  no plan recorded\n";
                }
                self.with_person(p, out, json!({ "regimens": regimens }))
            }
        }
    }

    fn end(&self, until: Option<String>, from: jiff::civil::Date) -> Result<Option<Json>> {
        let Some(until) = until else { return Ok(None) };
        let day = input::date(&self.core, Some(&until))?;
        if day < from {
            return Err(Error::usage("the last day is before the first"));
        }
        Ok(Some(json!(day.to_string())))
    }

    /// A plan by ID, or by medicine if that has only one. Refused while its versions contradict each other.
    fn regimen(&self, p: &Id, name: &str) -> Result<Id> {
        let state = self.core.state(p)?;
        let id = match self.core.find_medicine(p, name) {
            Ok(m) => {
                let m = hl_core::id_hex(&m);
                let today = self.core.today();
                let plans: Vec<_> = state
                    .regimens()
                    .into_iter()
                    .filter(|r| r.medicine.as_ref() == Some(&m) && r.is_current(today))
                    .collect();
                match &plans[..] {
                    [one] => self.core.find(p, &one.id)?,
                    [] => return Err(Error::NotFound("a current plan of this medicine".into())),
                    _ => {
                        return Err(Error::usage(
                            "this medicine has several plans; use the plan ID from `hl med list`",
                        ));
                    }
                }
            }
            Err(_) => self.core.find(p, name)?,
        };
        match state.conflict_about(&hl_core::id_hex(&id)) {
            Some(c) => Err(Error::Conflict(Box::new(c.clone()))),
            None => Ok(id),
        }
    }

    fn medicines(&self, p: &Id, all: bool) -> Result<Output> {
        let state = self.core.state(p)?;
        let today = self.core.today();
        let regimens = state.regimens();
        let mut out = String::new();
        let mut list = Vec::new();
        for m in state.medicines() {
            let plans: Vec<_> = regimens
                .iter()
                .filter(|r| r.medicine.as_ref() == Some(&m.id) && (all || r.is_current(today)))
                .collect();
            if plans.is_empty() && !all {
                continue;
            }
            let mut strengths: Vec<_> = text::versions(&m).iter().filter_map(|d| d["strength"].as_str()).collect();
            strengths.dedup();
            let strength = if strengths.is_empty() { String::new() } else { format!(" {}", strengths.join(" / ")) };
            let (name, id) = (self.words(p)?.label(&m), self.core.short_id(p, &m.id));
            out += &format!("{name}{}{}  {id}\n", strength.replace(char::is_control, " "), text::marks(&m));
            plans.iter().for_each(|r| out += &render::regimen(&self.core, p, r, false));
            list.push(json!({ "medicine": m, "regimens": plans }));
        }
        // A plan never disappears with its medicine.
        let known: Vec<String> = state.medicines().into_iter().map(|m| m.id).collect();
        for r in regimens.iter().filter(|r| all || r.is_current(today)) {
            if !r.medicine.as_ref().is_some_and(|m| known.contains(m)) {
                out += &format!("unknown medicine\n{}", render::regimen(&self.core, p, r, false));
                list.push(json!({ "medicine": null, "regimens": [r] }));
            }
        }
        if list.is_empty() {
            out = if all {
                "No medicines recorded.".into()
            } else {
                "No current medicines recorded. See `hl med list --all`.".into()
            };
        }
        self.with_person(p, out, json!({ "medicines": list }))
    }

    fn due(&self, p: &Id, date: Option<String>) -> Result<Output> {
        let day = input::date(&self.core, date.as_deref())?;
        let slots = self.core.slots(p, day)?;
        let as_needed = self.core.state(p)?.as_needed(day, &self.core.time_zone());
        let mut out = format!("{}, {day}\n", self.core.person_info(p)?.name);
        slots.iter().for_each(|s| out += &format!("  {}\n", render::slot(&self.core, p, s)));
        for a in &as_needed {
            let doses: Vec<_> = a.doses.iter().map(text::dose).collect();
            let max = a.max_per_day.as_ref().map(|m| format!(", entered maximum {m}")).unwrap_or_default();
            let name = text::clean(a.medicine_name.as_deref().unwrap_or("unknown medicine"));
            out +=
                &format!("  as needed  {name}, {}: {} logged on this day{max}\n", doses.join(" or "), a.logged_today);
        }
        if slots.is_empty() && as_needed.is_empty() {
            out += "  nothing planned\n";
        }
        self.with_person(p, out, json!({ "date": day.to_string(), "slots": slots, "as_needed": as_needed }))
    }

    /// Shows what is already logged for a slot, and asks before adding to it. Returns the entries that were shown.
    fn ask_if_logged(&self, p: &Id, slot: &Slot) -> Result<Vec<String>> {
        if slot.entries.is_empty() {
            return Ok(vec![]);
        }
        let name = self.core.person_info(p)?.name;
        let shown = render::slot(&self.core, p, slot);
        eprintln!("{}", visible(&format!("{name} already has an entry for this dose:\n  {shown}")));
        match input::confirm("Add another one?") {
            true => Ok(slot.entries.iter().map(|e| e.id.clone()).collect()),
            false => Err(Error::Refused("this dose already has an entry; nothing was saved")),
        }
    }

    fn take(&mut self, p: &Id, medicine: &str, t: Taken) -> Result<Output> {
        let m = self.core.find_medicine(p, medicine)?;
        let at = self.time(t.time)?;
        let when = at.as_ref().and_then(Moment::timestamp).unwrap_or_else(|| self.core.now());
        let day = self.core.time_zone().to_datetime(when).date();
        let dose = t.amount.map(|a| parse_dose(&a)).transpose()?;
        let name = self.core.person_info(p)?.name;
        let slot = match (t.slot, t.date) {
            (Some(time), Some(date)) => Some(self.core.slot_at(p, &m, input::date(&self.core, Some(&date))?, &time)?),
            (Some(time), None) => {
                let slot = self.core.slot_near(p, &m, when, &time)?;
                let slot_day = slot.local.get(..10).unwrap_or_default().to_owned();
                if slot_day != day.to_string() {
                    let shown = render::slot(&self.core, p, &slot);
                    eprintln!("{}", visible(&format!("{name}, nearest dose at {time} is on {slot_day}:\n  {shown}")));
                    if !input::confirm("Log this one as taken?") {
                        return Err(Error::usage(format!("nothing was saved; say which day with --date {slot_day}")));
                    }
                }
                Some(slot)
            }
            _ if t.one_time || !self.core.is_scheduled(p, &m, day)? => None,
            _ => {
                if !input::is_interactive() {
                    let why = "this medicine has planned doses; say which one with --slot HH:MM, or use --one-time";
                    return Err(Error::usage(why));
                }
                let slot = self.core.nearest_open_slot(p, &m, when)?;
                let none = || Error::usage("no planned dose near this time is open; use --slot or --one-time");
                let slot = slot.ok_or_else(none)?;
                let (day, shown) = (slot.local.get(..10).unwrap_or_default(), render::slot(&self.core, p, &slot));
                eprintln!("{}", visible(&format!("{name}, nearest open dose on {day}:\n  {shown}")));
                if !input::confirm("Log this one as taken?") {
                    return Err(Error::Refused("nothing was saved"));
                }
                Some(slot)
            }
        };
        let known = slot.as_ref().map(|s| self.ask_if_logged(p, s)).transpose()?.unwrap_or_default();
        let take = Take { medicine: m, dose, slot: slot.map(|s| s.id), at, note: t.note, known };
        let r = self.core.take(p, take, "cli")?;
        self.saved(p, &r)
    }

    fn appointment(&mut self, p: &Id, c: ApptCommand) -> Result<Output> {
        let starts = |s: &Self, at: &str| Ok::<_, Error>(input::moment_json(&input::moment(&s.core, at)?));
        match c {
            ApptCommand::Add { at, with, purpose } => {
                let d = data([
                    ("starts", Some(starts(self, &at)?)),
                    ("clinician", clinician(with)),
                    ("purpose", txt(purpose)),
                ]);
                self.save(p, "AppointmentPlanned", d, None, vec![])
            }
            ApptCommand::Move { id, at, reason } => {
                let d = data([("starts", Some(starts(self, &at)?)), ("reason", txt(reason))]);
                self.close(p, "AppointmentMoved", "appointment", &id, d)
            }
            ApptCommand::Cancel { id, reason } => {
                self.close(p, "AppointmentCancelled", "appointment", &id, data([("reason", txt(reason))]))
            }
            ApptCommand::Done { id } => self.close(p, "AppointmentCompleted", "appointment", &id, data([])),
            ApptCommand::List => {
                let state = self.core.state(p)?;
                let list = state.appointments();
                let mut out = String::new();
                for a in &list {
                    let starts: Vec<_> = a["starts"].as_array().into_iter().flatten().map(text::moment).collect();
                    let record = &a["appointment"];
                    let one = std::slice::from_ref(&record["data"]);
                    let versions = record["versions"].as_array().map_or(one, Vec::as_slice);
                    let all = |f: fn(&Json) -> &Json| {
                        let mut out: Vec<_> = versions.iter().filter_map(|d| f(d).as_str()).map(text::clean).collect();
                        out.dedup();
                        if out.is_empty() { String::new() } else { format!("  {}", out.join(" / ")) }
                    };
                    let (who, why) = (all(|d| &d["clinician"]["name"]), all(|d| &d["purpose"]));
                    let id = self.core.short_id(p, a["appointment"]["id"].as_str().unwrap_or_default());
                    let status = a["status"].as_str().unwrap_or_default().replace('_', " ");
                    out += &format!("{}{who}{why}: {status}  {id}\n", starts.join(" or "));
                }
                if list.is_empty() {
                    out = "No appointments recorded.".into();
                }
                self.with_person(p, out, json!({ "appointments": list }))
            }
        }
    }

    fn card(&self, p: &Id) -> Result<Output> {
        let state = self.core.state(p)?;
        let today = self.core.today();
        let mut out = format!("{}\n", self.core.person_info(p)?.name);
        let details: Vec<_> = state.details().into_iter().filter(|d| d.field != "display_name").collect();
        for d in &details {
            let values: Vec<_> = d.values.iter().map(|v| text::clean(v.as_str().unwrap_or(&v.to_string()))).collect();
            out += &format!("  {}: {}\n", d.field.replace('_', " "), values.join(" / "));
        }
        out += &format!("\n{}", render::allergies(&self.core, p)?);
        let regimens: Vec<_> = state.regimens().into_iter().filter(|r| r.is_current(today)).collect();
        out += "\nCurrent medicines\n";
        for r in &regimens {
            out += &format!("  {}\n", text::clean(r.medicine_name.as_deref().unwrap_or("unknown medicine")));
            out += &render::regimen(&self.core, p, r, false).lines().map(|l| format!("  {l}\n")).collect::<String>();
        }
        let none = |empty: bool| if empty { "  none recorded\n" } else { "" };
        out += none(regimens.is_empty());
        let contacts = state.list("ContactRecorded");
        let sections =
            [("Diagnoses", state.active_diagnoses()), ("Implants", state.implants()), ("Contacts", contacts)];
        for (title, list) in &sections {
            out += &format!("\n{title}\n");
            for r in list {
                let line = self.words(p)?.line(r);
                out += &format!("  {}\n", line.split_once(": ").map_or(line.as_str(), |(_, rest)| rest));
            }
            out += none(list.is_empty());
        }
        let [diagnoses, implants, contacts] = sections.map(|s| s.1);
        self.with_person(
            p,
            out,
            json!({
                "details": details, "allergies": state.allergies(), "medicines": regimens,
                "diagnoses": diagnoses, "implants": implants, "contacts": contacts,
            }),
        )
    }

    fn timeline(&self, p: &Id, since: Option<String>, kind: Option<String>) -> Result<Output> {
        let since = since.map(|s| input::since(&self.core, &s)).transpose()?;
        if let Some(k) = &kind {
            hl_core::type_def(k).ok_or_else(|| Error::usage(format!("there is no type {k}")))?;
        }
        let mut list = self.core.state(p)?.timeline();
        let hidden = |r: &&Record| !self.is_visible(r) && kind.as_ref().is_none_or(|k| r.kind == *k);
        let hidden = list.iter().filter(hidden).count();
        list.retain(|r| {
            let at = r.at["instant"].as_str().and_then(time::utc);
            self.is_visible(r)
                && kind.as_ref().is_none_or(|k| r.kind == *k)
                && since.is_none_or(|s| at.is_none_or(|a| a >= s))
        });
        let words = self.words(p)?;
        let mut out: String = list.iter().map(|r| render::entry_line(&self.core, p, words, r)).collect();
        if list.is_empty() {
            out = "Nothing recorded.\n".into();
        }
        if hidden > 0 {
            out += &format!("{hidden} private entries are hidden; show them with --include-private.\n");
        }
        self.with_person(p, out, json!({ "entries": list, "hidden_private": hidden }))
    }

    fn conflicts(&self, p: &Id) -> Result<Output> {
        let state = self.core.state(p)?;
        let visible = |c: &&Conflict| {
            let private = c
                .events
                .iter()
                .filter_map(|e| hl_core::parse_id(e))
                .any(|e| state.collection(&e).is_some_and(is_private));
            self.c.include_private || !private
        };
        let list: Vec<&Conflict> = state.conflicts().iter().filter(visible).collect();
        let mut out = String::new();
        for c in &list {
            let subject = match hl_core::parse_id(&c.subject) {
                Some(id) => self.words(p)?.reference(&id),
                None => c.subject.clone(),
            };
            out += &format!("Contradicting versions ({}): {subject}\n", c.about);
            for id in &c.events {
                let Some(r) = hl_core::parse_id(id).and_then(|i| state.record(&i)) else { continue };
                let line = render::entry_line(&self.core, p, self.words(p)?, &r);
                out += &format!("  {}, by {}\n", line.trim_end(), self.core.author_name(&r.author));
            }
            let ids: Vec<_> = c.events.iter().map(|e| self.core.short_id(p, e)).collect();
            out += &format!("  To decide: hl resolve {} --keep ID\n", ids.join(" "));
        }
        if list.is_empty() {
            out = "No conflicts.".into();
        }
        self.with_person(p, out, json!({ "conflicts": list }))
    }
}
