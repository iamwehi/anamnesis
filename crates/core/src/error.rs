use hl_log::Conflict;

/// Messages are written for people and never contain health data, keys or full account IDs.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there is no health record here yet")]
    NoRecord,
    /// The request itself is wrong: a missing or impossible value.
    #[error("{0}")]
    Usage(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("several entries begin with {0}; give more of the ID")]
    Ambiguous(String),
    #[error("not allowed: {0}")]
    Refused(&'static str),
    /// Contradicting versions exist, and only a person can choose.
    #[error("there are contradicting versions; resolve the conflict first")]
    Conflict(Box<Conflict>),
    #[error("written by a newer version")]
    NewerVersion,
    #[error("damaged data: {0}")]
    Damaged(String),
    /// A key that somebody else published cannot be used.
    #[error("{0}")]
    Key(String),
    /// No answer. What was entered is saved here and is sent later.
    #[error("the server cannot be reached; everything is saved on this device and is sent later")]
    Offline,
    #[error("{0}")]
    Server(String),
    /// Also what an app hears before anybody connected it.
    #[error("the server does not know this device. It was removed from the account, or never connected")]
    UnknownDevice,
    #[error(transparent)]
    Schema(#[from] hl_schema::Error),
    #[error(transparent)]
    Store(hl_store::Error),
    #[error(transparent)]
    Crypto(hl_crypto::Error),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }
    /// Stored or imported data is broken, as opposed to a wrong request.
    pub fn is_damage(&self) -> bool {
        use hl_crypto::Error::*;
        matches!(
            self,
            Self::Damaged(_)
                | Self::Store(hl_store::Error::Invalid(_))
                | Self::Crypto(Malformed | Signature | Hash | Decrypt | Padding)
        )
    }
}

impl From<hl_store::Error> for Error {
    fn from(e: hl_store::Error) -> Self {
        match e {
            hl_store::Error::NewerVersion => Self::NewerVersion,
            hl_store::Error::NotFound => Self::NoRecord,
            e => Self::Store(e),
        }
    }
}
pub(crate) const STORAGE_FULL: &str = "the storage for attachments is full";

impl From<hl_sync::Error> for Error {
    fn from(e: hl_sync::Error) -> Self {
        let hl_sync::Error::Refused { code, .. } = &e else {
            return if e == hl_sync::Error::Offline { Self::Offline } else { Self::Server(e.to_string()) };
        };
        let text = match code.as_str() {
            "not_a_device" => return Self::UnknownDevice,
            "clock" => "the clock of this device or of the server is wrong",
            "deleted" => "this was deleted on the server and cannot be brought back there",
            "newer_version" => return Self::NewerVersion,
            "too_many_requests" => "too many requests; try again in a minute",
            "too_many_vaults" => "an account can hold 20 records",
            "too_many_devices" => "an account can have 20 devices",
            "too_many_invitations" => "too many invitations wait for this account",
            "too_many_members" => "a record can have 10 members",
            "storage_full" => STORAGE_FULL,
            "log_full" => "this record or account holds too many changes of keys and members on the server",
            "too_many_logs" => "this record was opened on too many devices",
            "ai_not_configured" => "this server has no AI",
            "ai_used_up" => "the AI of this account is used up for this month",
            "ai_unreachable" => "the AI service cannot be reached; try again later",
            "no_such_account" => "the server does not know this account",
            _ => return Self::Server(e.to_string()),
        };
        Self::Server(text.into())
    }
}
impl From<hl_crypto::Error> for Error {
    fn from(e: hl_crypto::Error) -> Self {
        match e {
            hl_crypto::Error::NewerVersion => Self::NewerVersion,
            e => Self::Crypto(e),
        }
    }
}
impl From<hl_account::Error> for Error {
    fn from(e: hl_account::Error) -> Self {
        match e {
            hl_account::Error::NewerVersion => Self::NewerVersion,
            hl_account::Error::Refused(why) => Self::Refused(why),
            hl_account::Error::Crypto(e) => e.into(),
            hl_account::Error::BadKey(_) => Self::Key(e.to_string()),
            hl_account::Error::NeedAccount(_) | hl_account::Error::UnknownSigner => {
                Self::Damaged("the log of a member is missing".into())
            }
        }
    }
}
