use std::{error::Error as StdError, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Backpressure {
    ProductionReserve,
    DatabaseQueue,
    BranchQueue,
    GlobalQueue,
    Memory,
    Execution,
}

#[derive(Debug)]
pub enum ExecutionError {
    ShutdownTimeout,
    WouldDeadlock,
    WorkerJoin,
    MemoryExceeded,
    Cancelled,
    Deadline,
    CostExceeded,
    Scope,
    Branch(orven_branch::BranchError),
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
            Self::ShutdownTimeout => "execution shutdown is still waiting for workers",
            Self::WouldDeadlock => "blocking wait on the same CPU pool is forbidden",
            Self::WorkerJoin => "CPU worker failed during shutdown",
            Self::MemoryExceeded => "execution memory budget exceeded",
            Self::Cancelled => "execution cancelled",
            Self::Deadline => "execution deadline exceeded",
            Self::CostExceeded => "execution cost budget exceeded",
            Self::Scope => "execution scope mismatch",
            Self::Branch(_) => "execution branch access failed",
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
            Self::Branch(error) => Some(error),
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
impl From<orven_branch::BranchError> for ExecutionError {
    fn from(error: orven_branch::BranchError) -> Self {
        Self::Branch(error)
    }
}
