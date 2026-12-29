//! `hl mcp`: AI programs on this computer.
use crate::{Output, args::McpCommand, input};
use hl_core::{AiAccess, Core, Error, Id, Result};
use serde_json::{Value as Json, json};
use std::path::PathBuf;

pub fn run(
    core: Core,
    directory: PathBuf,
    person: Id,
    ai: Option<String>,
    command: Option<McpCommand>,
) -> Result<Output> {
    let Some(command) = command else {
        if input::is_interactive() {
            return Err(Error::usage(
                "an AI program starts this command itself. Allow one with `hl mcp grant NAME`, and then add \
                 `hl mcp --ai NAME --person PERSON` to its settings",
            ));
        }
        let mut server = hl_mcp::Server::new(core, directory, person, ai);
        let done = server.serve(&mut std::io::stdin().lock(), &mut std::io::stdout().lock());
        done.map_err(hl_core::StoreError::from)?;
        return Ok(Output::new("", Json::Null));
    };
    access(core, &person, command)
}

fn access(mut core: Core, person: &Id, command: McpCommand) -> Result<Output> {
    let info = core.person_info(person)?;
    let who = json!({"id": info.id, "name": info.name});
    match command {
        McpCommand::Grant { name, write, until } => {
            let day = until.map(|d| input::date(&core, Some(&d))).transpose()?;
            let until = day.map(|d| core.end_of(d)).transpose()?;
            // Without --yes: an AI that can run commands must not be able to let itself in.
            if !input::is_interactive() {
                return Err(Error::usage("only a person can allow this, in a terminal or in the desktop app"));
            }
            let more = if write { " and propose entries, which you confirm in the desktop app" } else { "" };
            let question = format!(
                "\"{name}\" will be able to read the record of {}{more}. The company behind this AI will see what it \
                 reads. Private entries stay hidden. Allow it?",
                info.name
            );
            input::agree(&crate::visible(&question), false)?;
            let a = core.allow_ai(&name, person, write, until)?;
            let text = format!("Allowed for {}: {}", info.name, line(&core, &a));
            Ok(Output::new(text, json!({"access": a, "person": who})))
        }
        McpCommand::List => {
            let list: Vec<AiAccess> = core.ai_accesses()?.into_iter().filter(|a| a.person == info.id).collect();
            let text: String = list.iter().map(|a| line(&core, a)).collect();
            let text = if list.is_empty() { "No AI on this computer may see this record.\n".into() } else { text };
            Ok(Output::new(format!("{}\n{text}", info.name), json!({"access": list, "person": who})))
        }
        McpCommand::Revoke { name } => {
            core.stop_ai(&name, person)?;
            let text = format!("\"{name}\" can no longer read the record of {}.", info.name);
            Ok(Output::new(text, json!({"revoked": name, "person": who})))
        }
    }
}

fn line(core: &Core, a: &AiAccess) -> String {
    let rights = if a.write { "reads and proposes entries" } else { "reads" };
    let until = core.time_zone().to_datetime(a.until);
    let state = if core.now() < a.until { "until" } else { "ended" };
    format!("{}  {rights}, {state} {}\n", a.ai, until.strftime("%Y-%m-%d %H:%M"))
}
