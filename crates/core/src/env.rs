use hl_crypto::{Error, Random, Result};
use jiff::Timestamp;

/// Time and randomness. The simulator brings its own.
pub struct Env {
    pub clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    pub random: Box<dyn Random>,
    /// IANA name of the zone the device is in.
    pub zone: String,
}

pub struct SystemRandom;
impl Random for SystemRandom {
    fn fill(&mut self, out: &mut [u8]) -> Result<()> {
        getrandom::fill(out).map_err(|_| Error::Random)
    }
}

impl Env {
    /// The real clock. Phones pass their zone; elsewhere the system knows it. Never a guess: 08:00 in the wrong zone
    /// is a dose at the wrong time.
    pub fn system(zone: Option<String>) -> crate::Result<Self> {
        let detected = || jiff::tz::TimeZone::system().iana_name().map(Into::into);
        let zone: Option<String> = zone.or_else(detected);
        let zone = zone.filter(|z| hl_schema::time::zone(z).is_some()).ok_or_else(|| {
            crate::Error::usage("the time zone of this device is not known; give it, such as --zone Europe/Berlin")
        })?;
        Ok(Self::new(zone))
    }
    pub(crate) fn new(zone: String) -> Self {
        Self { clock: Box::new(Timestamp::now), random: Box::new(SystemRandom), zone }
    }
    pub fn now(&self) -> Timestamp {
        (self.clock)()
    }
    pub fn now_ms(&self) -> u64 {
        self.now().as_millisecond().try_into().unwrap_or(0)
    }
    pub fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        self.random.fill(&mut out)?;
        Ok(out)
    }
}
