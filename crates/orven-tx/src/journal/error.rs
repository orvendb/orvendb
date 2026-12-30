use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::{Error, ErrorKind};

pub enum JournalError {
    Poisoned,
    Incomplete,
    Corruption,
    Version,
    Limit,
    Scope,
    Sequence,
    Source(Error),
    Allocation(TryReserveError),
}

impl JournalError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Poisoned => ErrorKind::Conflict,
            Self::Incomplete | Self::Corruption | Self::Sequence => ErrorKind::Corruption,
            Self::Version => ErrorKind::Unsupported,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Scope => ErrorKind::PermissionDenied,
            Self::Source(error) => error.kind(),
        }
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::Poisoned => "journal_poisoned",
            Self::Incomplete => "journal_incomplete",
            Self::Corruption => "journal_corruption",
            Self::Version => "journal_version",
            Self::Limit => "journal_limit",
            Self::Scope => "journal_scope",
            Self::Sequence => "journal_sequence",
            Self::Source(_) => "journal_io",
            Self::Allocation(_) => "journal_allocation",
        }
    }
}
impl fmt::Debug for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JournalError")
            .field("code", &self.code())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "journal operation failed: {}", self.code())
    }
}
impl StdError for JournalError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
impl From<Error> for JournalError {
    fn from(error: Error) -> Self {
        Self::Source(error)
    }
}
impl From<TryReserveError> for JournalError {
    fn from(error: TryReserveError) -> Self {
        Self::Allocation(error)
    }
}
impl From<std::io::Error> for JournalError {
    fn from(error: std::io::Error) -> Self {
        Self::Source(error.into())
    }
}
