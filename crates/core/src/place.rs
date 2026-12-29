use crate::{Error, Result};
use std::path::PathBuf;

/// The platform's directory for a program's data. The CLI, the desktop app and the MCP server share it.
pub fn default_directory() -> Result<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = || var("HOME").ok_or_else(|| Error::usage("cannot find your home directory; use --data-dir"));
    Ok(if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/hl")
    } else if cfg!(windows) {
        var("LOCALAPPDATA").ok_or_else(|| Error::usage("cannot find your data directory; use --data-dir"))?.join("hl")
    } else {
        match var("XDG_DATA_HOME") {
            Some(d) => d.join("hl"),
            None => home()?.join(".local/share/hl"),
        }
    })
}
