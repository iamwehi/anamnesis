//! `hl`: the command line client. It only parses, asks and prints; everything else is in `hl-core`.
mod args;
mod commands;
mod input;
mod mcp;
mod network;
mod render;

use args::Cli;
use clap::Parser;
use hl_core::Error;
use serde_json::{Value as Json, json};
use std::process::ExitCode;

/// What a command says, for people and for programs.
pub struct Output {
    pub text: String,
    pub json: Json,
    pub code: u8,
}

impl Output {
    pub fn new(text: impl Into<String>, json: Json) -> Self {
        Self { text: text.into(), json, code: 0 }
    }
}

pub fn exit_code(e: &Error) -> u8 {
    match e {
        Error::Usage(_) | Error::Ambiguous(_) | Error::Schema(_) => 2,
        Error::Conflict(_) => 4,
        e if e.is_damage() => 3,
        _ => 1,
    }
}

/// `--json -` means JSON in and out; a plain `--json` only out.
fn arguments() -> Vec<std::ffi::OsString> {
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    for a in std::env::args_os() {
        if a == "-" && out.last().is_some_and(|l| l == "--json") {
            out.push("--json-from-stdin".into());
        } else {
            out.push(a);
        }
    }
    out
}

/// Stored text must not control the terminal.
pub fn visible(text: &str) -> String {
    text.replace(hl_core::text::is_trick, "").replace(|c: char| c.is_control() && c != '\n', " ")
}

fn main() -> ExitCode {
    let arguments = arguments();
    let cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(e) if e.use_stderr() && arguments.iter().any(|a| a == "--json") => {
            let text = e.render().to_string();
            println!("{:#}", json!({"error": text.trim_start_matches("error: ").trim_end(), "code": 2}));
            return ExitCode::from(2);
        }
        Err(e) => e.exit(),
    };
    let as_json = cli.json;
    match commands::run(cli) {
        Ok(out) => {
            if as_json {
                println!("{:#}", out.json);
            } else {
                if let Some(warnings) = out.json["warnings"].as_array() {
                    warnings.iter().filter_map(Json::as_str).for_each(|w| eprintln!("Warning: {}", visible(w)));
                }
                // `hl mcp` has said everything already, and to a program.
                if !out.text.is_empty() {
                    println!("{}", visible(out.text.trim_end()));
                }
            }
            ExitCode::from(out.code)
        }
        Err(e) => {
            if as_json {
                let mut out = json!({"error": e.to_string(), "code": exit_code(&e)});
                if let Error::Conflict(c) = &e {
                    out["conflict"] = json!(c);
                }
                println!("{out:#}");
            } else {
                eprintln!("Error: {e}");
                if let Error::Conflict(c) = &e {
                    eprintln!("Entries: {}\nSee `hl conflicts`.", c.events.join(" "));
                }
            }
            ExitCode::from(exit_code(&e))
        }
    }
}
