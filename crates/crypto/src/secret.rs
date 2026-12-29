use crate::{Error, Result};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// 32 secret bytes. Erased on drop; no `Debug`, so it cannot end up in a log.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Secret([u8; 32]);

impl Secret {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    pub fn random(random: &mut dyn Random) -> Result<Self> {
        let mut s = Self([0; 32]);
        random.fill(&mut s.0)?;
        Ok(s)
    }
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let mut s = Self([0; 32]);
        if bytes.len() != 32 {
            return Err(Error::Malformed);
        }
        s.0.copy_from_slice(bytes);
        Ok(s)
    }
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Where randomness comes from: the system in clients, a seed in the simulator.
pub trait Random: Send {
    fn fill(&mut self, out: &mut [u8]) -> Result<()>;
}

/// `hpke` wants a generator that cannot fail, so a failure is remembered and checked afterwards.
pub(crate) struct Rng<'a> {
    pub source: &'a mut dyn Random,
    pub failed: bool,
}

impl hpke::rand_core::TryRng for Rng<'_> {
    type Error = std::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        self.failed |= self.source.fill(out).is_err();
        Ok(())
    }
}
impl hpke::rand_core::TryCryptoRng for Rng<'_> {}
