use orven_core::ErrorKind;
use std::{collections::TryReserveError, error::Error as StdError, fmt};

pub enum DocumentError {
    InterchangeIo,
    Json { line: usize, column: usize },
    IncompatibleSchema,
    Validation(crate::SchemaViolation),
    InvalidId,
    Encoding,
    Version,
    Unsupported,
    Limit,
    TypeMismatch,
    Missing,
    Conflict,
    Source(orven_core::Error),
    Allocation(TryReserveError),
}
impl DocumentError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::InterchangeIo => ErrorKind::Io,
            Self::Json { .. } => ErrorKind::InvalidInput,
            Self::Validation(_) => ErrorKind::InvalidInput,
            Self::InvalidId | Self::TypeMismatch | Self::IncompatibleSchema => {
                ErrorKind::InvalidInput
            }
            Self::Encoding => ErrorKind::Corruption,
            Self::Version | Self::Unsupported => ErrorKind::Unsupported,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Missing => ErrorKind::NotFound,
            Self::Conflict => ErrorKind::Conflict,
            Self::Source(error) => error.kind(),
        }
    }
    pub fn violation(&self) -> Option<&crate::SchemaViolation> {
        if let Self::Validation(violation) = self {
            Some(violation)
        } else {
            None
        }
    }
    pub fn json_location(&self) -> Option<(usize, usize)> {
        if let Self::Json { line, column } = self {
            Some((*line, *column))
        } else {
            None
        }
    }
}
impl fmt::Debug for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "document operation failed: {}", self.kind())
    }
}
impl StdError for DocumentError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
impl From<orven_core::Error> for DocumentError {
    fn from(error: orven_core::Error) -> Self {
        Self::Source(error)
    }
}
impl From<TryReserveError> for DocumentError {
    fn from(error: TryReserveError) -> Self {
        Self::Allocation(error)
    }
}
