use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::{Error, ErrorKind};

pub enum BranchError {
    InvalidMetadata,
    InvalidIdentifier,
    InvalidEncoding,
    UnsupportedVersion,
    ScopeMismatch,
    Entropy(getrandom::Error),
    Allocation(TryReserveError),
}
impl BranchError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::InvalidMetadata => ErrorKind::InvalidInput,
            Self::InvalidIdentifier => ErrorKind::InvalidInput,
            Self::InvalidEncoding => ErrorKind::Corruption,
            Self::UnsupportedVersion => ErrorKind::Unsupported,
            Self::ScopeMismatch => ErrorKind::PermissionDenied,
            Self::Entropy(_) => ErrorKind::Io,
            Self::Allocation(_) => ErrorKind::ResourceExhausted,
        }
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidMetadata => "branch_metadata",
            Self::InvalidIdentifier => "branch_identifier",
            Self::InvalidEncoding => "branch_encoding",
            Self::UnsupportedVersion => "branch_format_version",
            Self::ScopeMismatch => "branch_scope",
            Self::Entropy(_) => "branch_entropy",
            Self::Allocation(_) => "branch_allocation",
        }
    }
}
impl fmt::Debug for BranchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BranchError")
            .field("code", &self.code())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for BranchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "branch operation failed: {}", self.code())
    }
}
impl StdError for BranchError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Entropy(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
impl From<TryReserveError> for BranchError {
    fn from(error: TryReserveError) -> Self {
        Self::Allocation(error)
    }
}
impl From<BranchError> for Error {
    fn from(error: BranchError) -> Self {
        Self::with_source(error.kind(), error)
    }
}
