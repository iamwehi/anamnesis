//! Commands that need a server: sync, devices and sharing.
use crate::{Output, args::*, commands::Context, input};
use hl_core::{
    AppGrant, AppRequest, Core, Error, Hash, Http, Id, Pairing, RecoveryFile, Result, Role, SyncReport, check_url,
    id_hex,
};
use serde_json::json;
use std::{collections::BTreeSet, sync::Mutex, time::Duration};

fn text_to_code(text: &str) -> Result<Vec<u8>> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    hex::decode(clean).map_err(|_| Error::usage("this is not the code of a new device"))
}

fn connection(core: &Core) -> Result<Http> {
    let server = core.server().ok_or_else(|| Error::usage("connect to a server first: hl sync --server ADDRESS"))?;
    Ok(Http::new(server)?)
}

pub fn sync(core: Core, server: Option<String>, recovery: Option<std::path::PathBuf>) -> Result<Output> {
    let first = core.server().is_none();
    let address = match (&server, core.server()) {
        (Some(s), _) => check_url(s)?,
        (None, Some(s)) => s.to_owned(),
        (None, None) => return Err(Error::usage("say where to sync the first time: hl sync --server ADDRESS")),
    };
    let recovery = recovery.map(|p| RecoveryFile::load(&p)).transpose()?;
    let http = Http::new(&address)?;
    let core = Mutex::new(core);
    // Also refuses another server than the one that is in use.
    hl_core::connect(&core, &http, &address, recovery.as_ref())?;
    let r = hl_core::sync(&core, &http)?;
    let core = core.into_inner().map_err(|_| Error::Refused("the sync was interrupted"))?;
    let mut text = if first { format!("Connected to {address}.\n") } else { String::new() };
    text += &format!("Sent {}, received {}.\n", r.sent, r.received);
    let mut out = report(&core, &r, text)?;
    out.json["server"] = json!(address);
    Ok(out)
}

/// What a sync found. Data that the server holds back or changed is as bad as damage.
fn report(core: &Core, r: &SyncReport, mut text: String) -> Result<Output> {
    let name = |id: &Option<String>| match id.as_deref().and_then(hl_core::parse_id) {
        Some(id) => core.person_info(&id).map_or_else(|_| format!("Record {}", &id_hex(&id)[..8]), |p| p.name),
        None => "Your account".into(),
    };
    for id in &r.ended {
        text += &format!("{}: no longer shared with you. What you already have stays here.\n", name(&Some(id.clone())));
    }
    for p in core.people().iter().filter(|p| p.pending) {
        text += &format!(
            "{} is shared with you as {}. To join: hl share accept --person {}\n",
            p.name,
            p.role.unwrap_or("member"),
            // Never the name: someone else chose it, and this line is made to be copied into a shell.
            p.id
        );
    }
    for (id, p) in &r.problems {
        text += &format!("{}: {p}.\n", name(id));
    }
    for (id, who) in &r.claims {
        text += &format!(
            "{}: member {} names entries that nobody else has seen. The server hides them, or that member's program is \
             faulty.\n",
            name(&Some(id.clone())),
            &who[..who.len().min(12)]
        );
    }
    for (id, why) in &r.failed {
        text += &format!("{}: not synced: {why}.\n", name(&Some(id.clone())));
    }
    let mut out = Output::new(text, json!(r));
    out.code = match () {
        () if r.problems.iter().any(|(_, p)| p.is_serious()) => 3,
        () if !r.failed.is_empty() => 1,
        () => 0,
    };
    Ok(out)
}

pub fn status(mut core: Core) -> Result<Output> {
    let account = hex::encode(core.account_id());
    let server = core.server().map(str::to_owned);
    let mut text = match &server {
        Some(s) => format!("Server: {s}\n"),
        None => "Not connected to a server. Everything is only on this device.\n".to_owned(),
    };
    text += &format!("Your account, to give to someone who wants to share with you:\n  {account}\n");
    let backed_up = core.is_backed_up()?;
    if !backed_up {
        text += "Not backed up: if your devices are lost, the data is gone. Run `hl recovery export PATH`, or pair a \
                 phone and add a passkey there.\n";
    }
    let mut waiting = Vec::new();
    for p in core.people() {
        let Some(id) = hl_core::parse_id(&p.id) else { continue };
        let n = core.unsent(&id)?;
        if n > 0 && server.is_some() {
            text += &format!("{}: {n} not sent yet\n", p.name);
        }
        waiting.push(json!({"id": p.id, "name": p.name, "role": p.role, "pending": p.pending, "unsent": n}));
    }
    let problems = core.sync_problems();
    for (id, why) in &problems {
        let name = id.and_then(|i| core.person_info(&i).ok()).map_or("Your account".into(), |p| p.name);
        text += &format!("{name}: {why}.\n");
    }
    let problems: Vec<_> =
        problems.into_iter().map(|(id, why)| json!({"record": id.map(|i| id_hex(&i)), "problem": why})).collect();
    let json = json!({"account": account, "server": server, "backed_up": backed_up, "people": waiting,
        "problems": problems});
    Ok(Output::new(text, json))
}

/// On a computer without a record: shows the code and waits until another device answers.
pub fn pair(c: &Context, server: &str) -> Result<Output> {
    if hl_core::database_path(&c.directory).exists() {
        return Err(Error::Refused(
            "a health record already exists here; to let in another device use hl device approve",
        ));
    }
    let address = check_url(server)?;
    let http = Http::new(&address)?;
    let mut env = c.environment()?;
    let pairing = Pairing::start(&mut env, &http)?;
    let code = hex::encode_upper(pairing.code());
    if let Ok(qr) = qrcode::QrCode::new(&code) {
        // Dark modules are drawn as spaces: most terminals are dark.
        eprintln!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().build());
    }
    eprintln!(
        "Scan this with a device that is already signed in, or run `hl device approve` there and enter:\n\n{code}\n\n\
         Show it to nobody else. It works for five minutes."
    );
    let end = std::time::Instant::now() + Duration::from_secs(5 * 60);
    while std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1500));
        let env = || c.environment();
        match pairing.finish(&c.directory, c.secrets.as_ref(), env, &http, &address) {
            Ok(None) | Err(Error::Offline) => {}
            Ok(Some(core)) => {
                let core = Mutex::new(core);
                let result = hl_core::sync(&core, &http);
                let core = core.into_inner().map_err(|_| Error::Refused("the sync was interrupted"))?;
                let mut out = match result {
                    Ok(r) => report(&core, &r, "This device is paired.\n".into())?,
                    Err(e) => {
                        let text = format!("This device is paired. The first sync did not work: {e}.\nRun `hl sync`.");
                        Output::new(text, json!({ "sync_error": e.to_string() }))
                    }
                };
                out.json["people"] = json!(core.people());
                return Ok(out);
            }
            Err(e) => return Err(e),
        }
    }
    Err(Error::Refused("the code has expired; start again"))
}

pub fn device(core: Core, command: DeviceCommand) -> Result<Output> {
    if let DeviceCommand::List = command {
        let list = core.devices()?;
        let line = |d: &hl_core::DeviceInfo| {
            format!("{:<14}{}  {}{}\n", d.label, &d.id[..12], d.kind, if d.this { "  (this device)" } else { "" })
        };
        return Ok(Output::new(list.iter().map(line).collect::<String>(), json!({ "devices": list })));
    }
    let http = connection(&core)?;
    match command {
        DeviceCommand::Approve { yes } => {
            let code = input::ask("Code of the new device: ");
            let code = text_to_code(&code)?;
            input::agree("The new device will be able to read and change everything in this account. Let it in?", yes)?;
            hl_core::approve_pairing(&Mutex::new(core), &http, &code)?;
            Ok(Output::new("The new device was let in.", json!({ "approved": true })))
        }
        DeviceCommand::Remove { device, yes } => {
            let key = core.find_device(&device)?;
            let label = core.devices()?.into_iter().find(|d| d.id == hex::encode(key)).map(|d| d.label);
            let label = label.unwrap_or_default();
            input::agree(
                &format!(
                    "{label} will not be able to read anything written from now on. It keeps what it has. Remove it?"
                ),
                yes,
            )?;
            hl_core::remove_device(&Mutex::new(core), &http, &key)?;
            Ok(Output::new(format!("Removed {label}."), json!({ "removed": label })))
        }
        DeviceCommand::List | DeviceCommand::Pair { .. } => Err(Error::usage("this command cannot be used here")),
    }
}

pub fn app(core: Core, person: &Id, command: AppCommand) -> Result<Output> {
    let info = core.person_info(person)?;
    let name = &info.name;
    let person_json = json!({"id": info.id, "name": info.name});
    match command {
        AppCommand::Connect { link, until, collections, write, history, yes } => {
            let app = AppRequest::read(&link)?;
            let until = core.end_of(input::date(&core, Some(&until))?)?;
            let collections: BTreeSet<String> = match collections.is_empty() {
                true => app.collections.iter().filter(|c| *c != "private").cloned().collect(),
                false => collections.into_iter().collect(),
            };
            if write && !app.write {
                return Err(Error::usage("this app only asks to read; leave out --write"));
            }
            let titles: Vec<&str> = collections.iter().map(|c| hl_core::collection_title(c)).collect();
            input::agree(
                &crate::visible(&format!(
                    "A program that calls itself \"{}\" wants to be connected. Nobody has checked this name.\n\
                     It will {} the record of {name}, {}, until {}:\n  {}\n\
                     Its makers can see what it reads. Connect it?",
                    app.name,
                    if write { "read and add to" } else { "read" },
                    if history { "also what was written before" } else { "from now on" },
                    core.time_zone().to_datetime(until).strftime("%Y-%m-%d %H:%M"),
                    titles.join("\n  "),
                )),
                yes,
            )?;
            let grant = AppGrant { collections, write, history, until };
            let http = connection(&core)?;
            let core = Mutex::new(core);
            hl_core::grant_app(&core, &http, person, &app, &grant)?;
            // The note about it, and what the app should find.
            hl_core::sync(&core, &http)?;
            let id = hex::encode(app.id());
            let text = format!("Connected \"{}\" ({}) to {name}.", crate::visible(&app.name), &id[..12]);
            Ok(Output::new(text, json!({"connected": id, "until": until, "person": person_json})))
        }
        AppCommand::List => {
            let apps = core.apps(person)?;
            let line = |a: &hl_core::AppInfo| {
                let rights = if a.write { "reads and writes" } else { "reads" };
                let until = a.until.map(|t| core.time_zone().to_datetime(t).strftime("%Y-%m-%d %H:%M").to_string());
                let until = until.map(|t| format!(", until {t}")).unwrap_or_default();
                format!("{}  {}  {rights} {}{until}\n", &a.id[..12], a.name, a.collections.join(", "))
            };
            let list = apps.iter().map(line).collect::<String>();
            let list = if apps.is_empty() { "No program is connected.\n".into() } else { list };
            Ok(Output::new(format!("{name}\n{list}"), json!({"apps": apps, "person": person_json})))
        }
        AppCommand::Revoke { app, yes } => {
            let app = core.find_app(person, &app)?;
            let id = hex::encode(app);
            let called = core.apps(person)?.into_iter().find(|a| a.id == id).map(|a| a.name).unwrap_or_default();
            let short = crate::visible(&format!("\"{called}\" ({})", &id[..12]));
            input::agree(
                &format!(
                    "The program {short} will not be able to read anything written about {name} from now on. It keeps \
                     what it has. Disconnect it?"
                ),
                yes,
            )?;
            let http = connection(&core)?;
            hl_core::revoke_app(&Mutex::new(core), &http, person, &app)?;
            let text = format!("Disconnected the program {short} from {name}.");
            Ok(Output::new(text, json!({"revoked": hex::encode(app), "person": person_json})))
        }
    }
}

/// Downloads the file if it is not here yet.
pub fn save_file(core: Core, person: &Id, id: &Id, path: &std::path::Path) -> Result<Output> {
    let core = Mutex::new(core);
    let here = core.lock().map_err(|_| Error::Refused("the command was interrupted"))?.attachment(person, id)?;
    let data = match here {
        Some(data) => data,
        None => {
            let http = connection(&*core.lock().map_err(|_| Error::Refused("the command was interrupted"))?)?;
            hl_core::attachment(&core, &http, person, id)?
        }
    };
    hl_core::save_new_file(path, &data)?;
    let text = format!("Wrote {} bytes to {}. This file is not encrypted.", data.len(), path.display());
    Ok(Output::new(text, json!({"path": path, "size": data.len()})))
}

const OWNER: &str = " An owner can remove everybody else, you too.";

fn role(name: &str) -> Result<Role> {
    let all = [Role::Owner, Role::Editor, Role::Logger, Role::Viewer];
    all.into_iter()
        .find(|r| r.as_str() == name)
        .ok_or_else(|| Error::usage("a role is owner, editor, logger or viewer"))
}
fn account(text: &str) -> Result<Hash> {
    let mut id = [0; 32];
    hex::decode_to_slice(text.trim().to_lowercase(), &mut id).map_err(|_| {
        Error::usage("an account ID has 64 characters; `hl status` shows it on the other person's device")
    })?;
    Ok(id)
}

pub fn share(core: Core, person: &Id, command: ShareCommand) -> Result<Output> {
    let info = core.person_info(person)?;
    let name = &info.name;
    if let ShareCommand::List = command {
        let line = |m: &hl_core::MemberInfo| {
            format!("{}  {}{}\n", &m.account[..12], m.role, if m.me { "  (you)" } else { "" })
        };
        let text = format!("{name}\n{}", info.members.iter().map(line).collect::<String>());
        return Ok(Output::new(text, json!({ "person": info })));
    }
    let http = connection(&core)?;
    let member = |text: &str| core.find_member(person, text);
    let text = match command {
        ShareCommand::Add { account: other, role: r, yes } => {
            let (other, r) = (account(&other)?, role(&r)?);
            let more = if r == Role::Owner { OWNER } else { "" };
            input::agree(&format!("This account will be able to read everything about {name}.{more} Share it?"), yes)?;
            hl_core::share(&Mutex::new(core), &http, person, &other, r)?;
            format!("Shared {name} as {}. The other person now runs `hl sync` and `hl share accept`.", r.as_str())
        }
        ShareCommand::Accept => {
            let core = Mutex::new(core);
            hl_core::accept(&core, &http, person)?;
            hl_core::sync(&core, &http)?;
            format!("You joined the record of {name}.")
        }
        ShareCommand::Role { account, role: r, yes } => {
            let (other, r) = (member(&account)?, role(&r)?);
            if r == Role::Owner {
                input::agree(&format!("Make this member an owner of the record of {name}?{OWNER}"), yes)?;
            }
            hl_core::set_role(&Mutex::new(core), &http, person, &other, r)?;
            format!("{} is now {} for {name}.", &hex::encode(other)[..12], r.as_str())
        }
        ShareCommand::Remove { account, yes } => {
            let other = member(&account)?;
            input::agree(
                &format!(
                    "They will not be able to read anything written about {name} from now on. They keep what they have. Remove them?"
                ),
                yes,
            )?;
            hl_core::remove_member(&Mutex::new(core), &http, person, &other)?;
            format!("Removed {} from {name}.", &hex::encode(other)[..12])
        }
        ShareCommand::Leave { yes } => {
            input::agree(&format!("You will not get anything new about {name}. Leave?"), yes)?;
            hl_core::leave(&Mutex::new(core), &http, person)?;
            format!("You left the record of {name}.")
        }
        ShareCommand::List => String::new(),
    };
    Ok(Output::new(text, json!({ "person": {"id": info.id, "name": info.name} })))
}

fn server_of(core: &Core) -> Result<Option<Http>> {
    Ok(core.server().map(Http::new).transpose()?)
}
pub fn delete_person(core: Core, person: &Id, yes: bool) -> Result<Output> {
    let name = core.person_info(person).map_or_else(|_| "this person".into(), |p| p.name);
    let question = format!(
        "This deletes the record of {name} for good, here and on the server, for everybody it is shared with. Nobody can \
         bring it back. Delete it?"
    );
    input::agree(&question, yes)?;
    let http = server_of(&core)?;
    hl_core::delete_record(&Mutex::new(core), http.as_ref().map(|h| h as &dyn hl_core::Transport), person)?;
    Ok(Output::new(format!("Deleted the record of {name}."), json!({ "deleted": hl_core::id_hex(person) })))
}
/// Only on the server. The caller clears this computer afterwards.
pub fn delete_account(core: Core, yes: bool) -> Result<()> {
    let question = "This deletes your account and all your records for good, on the server and on this computer. Nobody can \
                    bring them back. Delete everything?";
    input::agree(question, yes)?;
    match server_of(&core)? {
        Some(http) => hl_core::delete_account(&Mutex::new(core), &http),
        None => Ok(()),
    }
}
