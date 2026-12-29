//! Section 12.3: AI programs on this computer. `Server` is `hl mcp`, which such a program starts and talks to over
//! standard input and output. `Desk` is the other side, in the app: there the user sees each entry that an AI wants to
//! make, and says yes or no.
mod desk;
mod server;

pub use desk::{Desk, Entry, is_running};
pub use server::Server;

/// The version of the protocol that is offered to a program that asks for an unknown one.
const LATEST: &str = "2025-06-18";
const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Where a tool looks, for the log of accesses if it found nothing.
fn looks_in(tool: &str) -> &'static str {
    match tool {
        "list_medicines" | "medicine_history" | "log_dose" => "medicines",
        "log_symptom" => "symptoms",
        "list_background" => "background",
        _ => "care",
    }
}
