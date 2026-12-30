use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

/// An encrypted health record for you or your family.
///
/// It records and shows what you enter. It gives no medical advice.
#[derive(Parser)]
#[command(name = "hl", bin_name = "hl", version, max_term_width = 100)]
pub struct Cli {
    /// Whose record. Needed as soon as there is more than one person.
    #[arg(long, global = true, value_name = "NAME")]
    pub person: Option<String>,
    /// Machine-readable output.
    #[arg(long, global = true)]
    pub json: bool,
    /// Also show private entries.
    #[arg(long, global = true)]
    pub include_private: bool,
    /// Keep the key in this file instead of the system keyring.
    #[arg(long, global = true, value_name = "PATH")]
    pub key_file: Option<PathBuf>,
    /// Another place for the database.
    #[arg(long, global = true, value_name = "PATH", env = "HL_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// Time zone of this device, such as Europe/Berlin, if the system does not know it
    #[arg(long, global = true, value_name = "ZONE", env = "HL_ZONE")]
    pub zone: Option<String>,
    /// Set by `--json -`: read the data as JSON from standard input.
    #[arg(long, global = true, hide = true)]
    pub json_from_stdin: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Create an account, this device and the first person
    Init {
        /// Name of the first person
        name: Option<String>,
    },
    /// The people in this record
    #[command(subcommand)]
    Person(PersonCommand),
    /// A file that can open everything when all devices are lost
    #[command(subcommand)]
    Recovery(RecoveryCommand),
    /// Write an encrypted copy of everything
    Backup { path: PathBuf },
    /// Start again on a new computer from a backup and a recovery file
    Restore {
        backup: PathBuf,
        #[arg(long, value_name = "PATH")]
        recovery: PathBuf,
    },
    /// Check every chain and signature
    Verify,
    /// Send what is new here and fetch what is new elsewhere
    Sync {
        /// Address of the server. Needed the first time only
        #[arg(long, value_name = "ADDRESS", env = "HL_SERVER")]
        server: Option<String>,
        /// After restoring an old backup: the recovery file, to let this device in again
        #[arg(long, value_name = "PATH")]
        recovery: Option<PathBuf>,
    },
    /// Delete your account and your records for good, on the server and on this computer
    DeleteAccount {
        #[arg(long)]
        yes: bool,
    },
    /// Your account, the server, and what was not sent yet
    Status,
    /// Devices that can open this account
    #[command(subcommand)]
    Device(DeviceCommand),
    /// Who else can see or write a record
    #[command(subcommand)]
    Share(ShareCommand),
    /// Programs that were connected to a record
    #[command(subcommand)]
    App(AppCommand),
    /// Let an AI program on this computer read a record: it starts this command and talks to it
    Mcp {
        /// The name under which the AI was allowed; what the program calls itself if missing
        #[arg(long, value_name = "NAME")]
        ai: Option<String>,
        #[command(subcommand)]
        command: Option<McpCommand>,
    },
    /// Add a file, encrypted. It can have up to 25 MB
    Attach {
        file: PathBuf,
        /// The entry it belongs to
        #[arg(long, value_name = "ID")]
        to: Option<String>,
    },
    /// Write a file that was attached to a new file on this computer, NOT encrypted
    Save { id: String, path: PathBuf },
    /// Write a readable copy of a record, NOT encrypted
    Export {
        /// json has every entry; fhir (R4) has what other health programs understand
        #[arg(long)]
        format: ExportFormat,
        path: PathBuf,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Medicines and their plans
    #[command(subcommand)]
    Med(MedCommand),
    /// The planned doses of a day with their state
    Due {
        #[arg(long)]
        date: Option<String>,
    },
    /// Log a dose
    Take {
        medicine: String,
        /// Such as "50 mg"; as planned if missing
        #[arg(long)]
        amount: Option<String>,
        /// When it was taken: 08:15, or "2027-01-31 08:15"
        #[arg(long)]
        time: Option<String>,
        /// The planned time this dose belongs to
        #[arg(long, value_name = "HH:MM", conflicts_with = "one_time")]
        slot: Option<String>,
        /// Day of the planned dose; the nearest one if missing
        #[arg(long, requires = "slot")]
        date: Option<String>,
        /// Not part of the plan
        #[arg(long)]
        one_time: bool,
        #[arg(long)]
        note: Option<String>,
    },
    /// Log that a planned dose was not taken on purpose
    Skip {
        medicine: String,
        #[arg(long, value_name = "HH:MM")]
        slot: String,
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    #[command(subcommand)]
    Symptom(SymptomCommand),
    /// Log a measurement: hl measure "blood pressure" systolic=120 mmHg diastolic=80 mmHg
    Measure {
        kind: String,
        #[arg(required = true, value_name = "NAME=VALUE UNIT", num_args = 2..)]
        values: Vec<String>,
        #[arg(long)]
        time: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Appointments
    #[command(subcommand)]
    Appt(ApptCommand),
    /// Results of visits
    #[command(subcommand)]
    Visit(VisitCommand),
    #[command(subcommand)]
    Diagnosis(DiagnosisCommand),
    /// Test results
    #[command(subcommand)]
    Test(TestCommand),
    #[command(subcommand)]
    Allergy(AllergyCommand),
    /// Allergies, current medicines, diagnoses, implants and contacts on one page
    Card,
    /// Add an entry of any type. With `--json -` the data is read from standard input
    Add {
        #[arg(value_name = "TYPE")]
        kind: String,
        #[arg(long)]
        time: Option<String>,
    },
    /// Everything that was recorded, oldest first
    Timeline {
        /// Such as 30d, 12h or 2027-01-31
        #[arg(long)]
        since: Option<String>,
        #[arg(long = "type", value_name = "TYPE")]
        kind: Option<String>,
    },
    /// One entry with all its fields
    Show { id: String },
    /// An entry as first written, and everything that changed it
    History { id: String },
    /// Replace the data of an entry. With `--json -` the new data is read from standard input
    Correct {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Take an entry back. It stays visible in its history
    Retract {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Contradicting versions that wait for a decision
    Conflicts,
    /// End a conflict: name its entries, and those that count
    Resolve {
        #[arg(required = true, num_args = 2..)]
        ids: Vec<String>,
        #[arg(long, num_args = 1..)]
        keep: Vec<String>,
        /// None of them counts
        #[arg(long, conflicts_with = "keep")]
        keep_none: bool,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum PersonCommand {
    Add {
        name: String,
    },
    List,
    /// Delete the record of a person for good, here and on the server, for everybody it is shared with
    Delete {
        name: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum DeviceCommand {
    /// On a new computer: show a code that another device of yours confirms
    Pair {
        #[arg(long, value_name = "ADDRESS", env = "HL_SERVER")]
        server: String,
    },
    /// Let in a new device. The code is read from standard input, so that it is not kept in the shell history
    Approve {
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    List,
    /// Remove a device, passkey or recovery file and change all keys
    Remove {
        /// Such as device-2, or the beginning of its ID
        #[arg(value_name = "ID")]
        device: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum ShareCommand {
    /// Share this record. Get the account ID from the other person directly
    Add {
        account: String,
        /// owner, editor, logger or viewer
        #[arg(long)]
        role: String,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Join a record that someone shared with you
    Accept,
    List,
    /// Change what a member may do
    Role {
        account: String,
        role: String,
        /// Do not ask before someone becomes an owner
        #[arg(long)]
        yes: bool,
    },
    /// Remove a member and change the key
    Remove {
        account: String,
        #[arg(long)]
        yes: bool,
    },
    /// Give up your own access
    Leave {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum AppCommand {
    /// Let another program read this record. It shows you a link that begins with anamnesis://connect/
    Connect {
        link: String,
        /// The last day
        #[arg(long, value_name = "DATE")]
        until: String,
        /// Not everything that it asks for, such as medicines,symptoms. Private entries only if you name them here
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        collections: Vec<String>,
        /// It may also add entries, if it asks for that
        #[arg(long)]
        write: bool,
        /// Also what was written before now
        #[arg(long)]
        history: bool,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    List,
    /// Disconnect a program and change the key
    Revoke {
        #[arg(value_name = "ID")]
        app: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum McpCommand {
    /// Allow an AI to read one person's record, for 30 days. Its provider will see what it reads
    Grant {
        name: String,
        /// It may also propose entries. You confirm each one in the desktop app
        #[arg(long)]
        write: bool,
        /// The last day
        #[arg(long, value_name = "DATE")]
        until: Option<String>,
    },
    /// Which AIs may see this person's record
    List,
    /// End the access of an AI now
    Revoke { name: String },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ExportFormat {
    Json,
    Fhir,
}

#[derive(Subcommand)]
pub enum RecoveryCommand {
    /// Add a recovery unlocker and write its file
    Export { path: PathBuf },
}

#[derive(Args)]
pub struct ScheduleArgs {
    #[arg(long, group = "rule")]
    pub daily: bool,
    /// Such as mon,wed
    #[arg(long, group = "rule", value_delimiter = ',')]
    pub days: Vec<String>,
    /// Every N days
    #[arg(long, group = "rule", value_name = "N")]
    pub every: Option<u64>,
    #[arg(long, group = "rule")]
    pub as_needed: bool,
    /// Such as 08:00,20:00
    #[arg(long, value_delimiter = ',', value_name = "TIMES")]
    pub at: Vec<String>,
    #[arg(long, value_name = "N", requires = "as_needed")]
    pub max_per_day: Option<String>,
    /// Keep the clock time of wherever the person is
    #[arg(long)]
    pub follow_traveller: bool,
    /// Keep to the time zone of this device, also while travelling
    #[arg(long, conflicts_with = "follow_traveller")]
    pub follow_zone: bool,
}

#[derive(Subcommand)]
pub enum MedCommand {
    Add {
        name: String,
        #[arg(long)]
        form: Option<String>,
        #[arg(long)]
        strength: Option<String>,
    },
    /// Start a plan for a medicine
    Start {
        medicine: String,
        /// Such as "50 mg"
        #[arg(long)]
        dose: String,
        #[command(flatten)]
        schedule: ScheduleArgs,
        /// First day; today if missing
        #[arg(long)]
        from: Option<String>,
        /// Last day, included
        #[arg(long)]
        until: Option<String>,
        /// Who prescribed it
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Change the dose or times of a plan from a day on
    Change {
        regimen: String,
        #[arg(long)]
        from: String,
        #[arg(long)]
        dose: Option<String>,
        #[command(flatten)]
        schedule: ScheduleArgs,
        #[arg(long)]
        until: Option<String>,
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// End a plan. The given day is the first one without it
    Stop {
        regimen: String,
        #[arg(long)]
        from: String,
        #[arg(long)]
        reason: Option<String>,
    },
    List {
        /// Also those without a current plan
        #[arg(long)]
        all: bool,
    },
    /// All plans and changes of a medicine
    History { medicine: String },
}

/// Symptoms
#[derive(Subcommand)]
pub enum SymptomCommand {
    Add {
        name: String,
        /// Such as 6/10
        #[arg(long)]
        severity: Option<String>,
        #[arg(long)]
        time: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// The symptom is gone
    End { id: String },
}

#[derive(Subcommand)]
pub enum ApptCommand {
    Add {
        /// Such as "2027-02-01 14:30"
        #[arg(long)]
        at: String,
        #[arg(long)]
        with: Option<String>,
        #[arg(long = "for")]
        purpose: Option<String>,
    },
    Move {
        id: String,
        #[arg(long)]
        at: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Cancel {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    Done {
        id: String,
    },
    List,
}

#[derive(Subcommand)]
pub enum VisitCommand {
    Add {
        #[arg(long, value_name = "ID")]
        appt: Option<String>,
        #[arg(long)]
        summary: String,
        #[arg(long)]
        findings: Option<String>,
        #[arg(long)]
        follow_up: Option<String>,
        #[arg(long)]
        with: Option<String>,
    },
}

/// Diagnoses
#[derive(Subcommand)]
pub enum DiagnosisCommand {
    Add {
        name: String,
        #[arg(long, required_unless_present = "confirmed", conflicts_with = "confirmed")]
        suspected: bool,
        #[arg(long)]
        confirmed: bool,
        /// Such as 2019, 2019-04 or 2019-04-02
        #[arg(long)]
        since: Option<String>,
    },
    Close {
        id: String,
        #[arg(long, default_value = "resolved", value_parser = ["resolved", "ruled_out", "other"])]
        outcome: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum TestCommand {
    Add {
        name: String,
        #[arg(long)]
        taken: String,
        /// Such as "Hb=13.9 g/dL [12.0-16.0]"
        #[arg(long = "result", required = true)]
        results: Vec<String>,
        #[arg(long)]
        laboratory: Option<String>,
    },
}

/// Allergies and intolerances
#[derive(Subcommand)]
pub enum AllergyCommand {
    Add {
        substance: String,
        #[arg(long)]
        reaction: Option<String>,
        #[arg(long, value_parser = ["mild", "moderate", "severe", "unknown"])]
        severity: Option<String>,
        /// Reacts badly, but it is not an allergy
        #[arg(long)]
        intolerance: bool,
    },
    End {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Record that no allergies are known
    None {
        #[arg(long)]
        confirmed_by: Option<String>,
    },
}
