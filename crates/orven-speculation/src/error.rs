use std::{error::Error as StdError, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Backpressure {
    GlobalQueue,
}

#[derive(Debug)]
pub enum ExecutionError {
    InvalidLimits,
    Backpressure(Backpressure),
    Closed,
    Poisoned,
    Panicked,
    AlreadyConsumed,
    Source(orven_core::Error),
    ThreadStart(std::io::Error),
}
impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLimits => "execution limits are invalid",
            Self::Backpressure(_) => "execution capacity exhausted",
            Self::Closed => "execution pool is closed",
            Self::Poisoned => "execution pool state failed",
            Self::Panicked => "execution task panicked",
            Self::AlreadyConsumed => "execution result already consumed",
            Self::Source(_) => "execution operation failed",
            Self::ThreadStart(_) => "CPU worker creation failed",
        })
    }
}
impl StdError for ExecutionError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::ThreadStart(error) => Some(error),
            _ => None,
        }
    }
}
impl From<orven_core::Error> for ExecutionError {
    fn from(error: orven_core::Error) -> Self {
        Self::Source(error)
    }
}
