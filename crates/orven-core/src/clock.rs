use std::time::Duration;

use crate::{Error, ErrorKind, Result};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Timestamp(i64);

impl Timestamp {
    pub const fn from_unix_micros(value: i64) -> Self {
        Self(value)
    }

    pub const fn unix_micros(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, duration: Duration) -> Result<Self> {
        if !duration.subsec_nanos().is_multiple_of(1_000) {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let delta =
            i64::try_from(duration.as_micros()).map_err(|_| Error::new(ErrorKind::InvalidInput))?;
        self.0
            .checked_add(delta)
            .map(Self)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))
    }
}

pub trait AuthoritativeClock: Send + Sync {
    fn sample(&self) -> Result<Timestamp>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockContext {
    Authoritative(Timestamp),
    Pinned(Timestamp),
    Simulated(Timestamp),
}

impl ClockContext {
    pub const fn effective_time(self) -> Timestamp {
        match self {
            Self::Authoritative(time) | Self::Pinned(time) | Self::Simulated(time) => time,
        }
    }

    pub fn advance_simulation(self, target: Timestamp) -> Result<Self> {
        match self {
            Self::Simulated(current) if target >= current => Ok(Self::Simulated(target)),
            _ => Err(Error::new(ErrorKind::InvalidInput)),
        }
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
