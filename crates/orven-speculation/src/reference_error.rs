use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::ErrorKind;

pub enum ReferenceError {
    Encoding,
    Unsupported,
    Predicate,
    TypeMismatch,
    NumericOverflow,
    Limit,
    Scope,
    ChangeChain,
    ResultMismatch,
    Source(orven_core::Error),
    Tree(orven_storage::tree::TreeError),
    Catalog(orven_catalog::CatalogError),
    Transaction(orven_tx::TransactionError),
    Execution(crate::ExecutionError),
    Allocation(TryReserveError),
}
impl ReferenceError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Encoding | Self::ChangeChain | Self::ResultMismatch => ErrorKind::Corruption,
            Self::Unsupported => ErrorKind::Unsupported,
            Self::Predicate | Self::TypeMismatch | Self::NumericOverflow => ErrorKind::InvalidInput,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Scope => ErrorKind::PermissionDenied,
            Self::Source(error) => error.kind(),
            Self::Tree(error) => error.kind(),
            Self::Catalog(error) => error.kind(),
            Self::Transaction(error) => error.kind(),
            Self::Execution(crate::ExecutionError::Cancelled | crate::ExecutionError::Deadline) => {
                ErrorKind::Cancelled
            }
            Self::Execution(_) => ErrorKind::ResourceExhausted,
        }
    }
}
impl fmt::Debug for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReferenceError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "reference execution failed: {}", self.kind())
    }
}
impl StdError for ReferenceError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Source(error) => Some(error),
            Self::Tree(error) => Some(error),
            Self::Catalog(error) => Some(error),
            Self::Transaction(error) => Some(error),
            Self::Execution(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
macro_rules! convert {
    ($source:ty,$variant:ident) => {
        impl From<$source> for ReferenceError {
            fn from(error: $source) -> Self {
                Self::$variant(error)
            }
        }
    };
}
convert!(orven_core::Error, Source);
convert!(orven_storage::tree::TreeError, Tree);
convert!(orven_catalog::CatalogError, Catalog);
convert!(orven_tx::TransactionError, Transaction);
convert!(crate::ExecutionError, Execution);
convert!(TryReserveError, Allocation);
