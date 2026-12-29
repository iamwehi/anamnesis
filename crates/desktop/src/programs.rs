//! Tells the AI programs on this computer how to start `hl mcp`. What they may see is decided by the core.
use crate::app::{Problem, Setup};
use serde_json::{Value as Json, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

/// How the program is called in the list of accesses, and for people.
pub const PROGRAMS: [(&str, &str); 4] = [
    ("Claude Desktop", "Claude Desktop"),
    ("Claude Code", "Claude Code"),
    ("Grok", "Grok's CLI"),
    ("", "Another program"),
];
/// Who sees what such a program reads.
pub fn provider(program: &str) -> &'static str {
    match program {
        "Claude Desktop" | "Claude Code" => "Anthropic, the company behind Claude,",
        "Grok" => "xAI, the company behind Grok,",
        _ => "The company behind this program",
    }
}

/// The command that the program has to run.
pub struct Call {
    pub name: String,
    pub hl: PathBuf,
    pub args: Vec<String>,
}
impl Call {
    pub fn new(setup: &Setup, ai: &str, person: &str) -> Result<Self, Problem> {
        let hl = find("hl", &beside()).ok_or_else(|| {
            Problem::new(
                "The program `hl` is missing",
                "It belongs next to this app. Install both together, and try again.",
            )
        })?;
        Ok(Self::with(setup, hl, ai, person))
    }
    pub fn with(setup: &Setup, hl: PathBuf, ai: &str, person: &str) -> Self {
        let mut args = vec![];
        if hl_core::default_directory().ok().as_ref() != Some(&setup.directory) {
            args.extend(["--data-dir".into(), setup.directory.to_string_lossy().into_owned()]);
        }
        // The person by ID: a name would stand in the settings of another program.
        args.extend(["--person", person, "mcp", "--ai", ai].map(str::to_owned));
        Self { name: format!("anamnesis-{}", person.get(..6).unwrap_or(person)), hl, args }
    }
    /// For programs that we do not know, and for people who want to do it themselves.
    pub fn as_json(&self) -> String {
        format!("{:#}", json!({"mcpServers": {&self.name: self.entry()}}))
    }
    fn entry(&self) -> Json {
        json!({"command": self.hl.to_string_lossy(), "args": self.args})
    }

    /// `Ok(false)`: this program is not known, so the user has to do it.
    pub fn install(&self, ai: &str, home: &Path) -> Result<bool, Problem> {
        match ai {
            "Claude Desktop" => self.in_file(&claude_desktop(home)).map(|()| true),
            "Claude Code" => self.by_command("claude", home).map(|()| true),
            "Grok" => self.by_command("grok", home).map(|()| true),
            _ => Ok(false),
        }
    }
    /// Both have `mcp add --scope user NAME -- COMMAND`.
    fn by_command(&self, program: &str, home: &Path) -> Result<(), Problem> {
        let places = [".local/bin", ".grok/bin", ".claude/local", ".npm-global/bin", ".bun/bin"].map(|p| home.join(p));
        let common = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
        let places: Vec<PathBuf> = places.into_iter().chain(common).collect();
        let program = find(program, &places).ok_or_else(|| {
            Problem::new("The program was not found", &format!("Is `{program}` installed on this computer?"))
        })?;
        // It refuses a name that it has already, and the old entry may point to another place.
        let run = |args: Vec<OsString>| Command::new(&program).args(args).current_dir(home).output();
        let _ = run(["mcp", "remove", "--scope", "user", &self.name].map(OsString::from).to_vec());
        let mut args: Vec<OsString> = ["mcp", "add", "--scope", "user", &self.name, "--"].map(OsString::from).to_vec();
        args.push(self.hl.clone().into());
        args.extend(self.args.iter().map(OsString::from));
        match run(args) {
            Ok(done) if done.status.success() => Ok(()),
            _ => Err(Problem::new("The program did not accept this", "Add the command to its settings yourself.")),
        }
    }
    fn in_file(&self, file: &Path) -> Result<(), Problem> {
        let failed =
            |_| Problem::new("The settings of Claude Desktop could not be changed", "Nothing was changed there.");
        let folder = file.parent().filter(|f| f.is_dir());
        let folder =
            folder.ok_or_else(|| Problem::new("Claude Desktop was not found", "Is it installed on this computer?"))?;
        let mut all = match std::fs::read(file) {
            Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => json!({}),
            // What we cannot read, we do not write.
            Ok(bytes) => serde_json::from_slice::<Json>(&bytes)
                .ok()
                .filter(|v| v.is_object() && (v["mcpServers"].is_null() || v["mcpServers"].is_object()))
                .ok_or_else(|| {
                    Problem::new("The settings of Claude Desktop cannot be read", "Nothing was changed there.")
                })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(failed(e)),
        };
        all["mcpServers"][&self.name] = self.entry();
        // The old one stays until the new one is complete, and one copy stays after that. A link stays a link.
        let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
        let new = folder.join("claude_desktop_config.json.new");
        if file.exists() {
            std::fs::copy(&file, folder.join("claude_desktop_config.json.before-anamnesis")).map_err(failed)?;
            // With the same rights as the old one: other programs may keep secrets there.
            std::fs::copy(&file, &new).map_err(failed)?;
        }
        std::fs::write(&new, format!("{all:#}\n")).map_err(failed)?;
        std::fs::rename(&new, &file).map_err(failed)
    }
}

fn claude_desktop(home: &Path) -> PathBuf {
    let folder = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude")
    } else if cfg!(windows) {
        home.join("AppData/Roaming/Claude")
    } else {
        home.join(".config/Claude")
    };
    folder.join("claude_desktop_config.json")
}
fn beside() -> Vec<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_owned)).into_iter().collect()
}
/// First in these places, then where the system looks. A window that was opened with the mouse knows few places.
fn find(program: &str, places: &[PathBuf]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    let all = places.iter().cloned().chain(std::env::split_paths(&path)).filter(|p| p.is_absolute());
    all.flat_map(|p| ends.iter().map(move |e| p.join(format!("{program}{e}")))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_desktop_keeps_its_other_settings() -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let setup = Setup::new(home.path().join("data"), String::new(), home.path().into());
        let call = Call::with(&setup, "/bin/hl".into(), "Claude Desktop", "0123456789abcdef");
        assert!(call.install("Claude Desktop", home.path()).is_err(), "it is not installed");
        let file = claude_desktop(home.path());
        std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
        std::fs::write(&file, r#"{"theme": "dark", "mcpServers": {"other": {"command": "x"}}}"#)?;
        assert!(call.install("Claude Desktop", home.path()).is_ok_and(|done| done));
        let now: Json = serde_json::from_slice(&std::fs::read(&file)?)?;
        assert_eq!((&now["theme"], &now["mcpServers"]["other"]["command"]), (&json!("dark"), &json!("x")));
        let ours = &now["mcpServers"]["anamnesis-012345"];
        assert_eq!(ours["command"], "/bin/hl");
        let args =
            json!(["--data-dir", setup.directory, "--person", "0123456789abcdef", "mcp", "--ai", "Claude Desktop"]);
        assert_eq!(ours["args"], args);
        // Settings that we cannot read stay as they are.
        std::fs::write(&file, "{ not json")?;
        assert!(call.install("Claude Desktop", home.path()).is_err());
        assert_eq!(std::fs::read_to_string(&file)?, "{ not json");
        assert!(call.install("Something else", home.path()).is_ok_and(|done| !done));
        Ok(())
    }
}
