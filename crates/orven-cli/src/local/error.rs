use orven_core::ErrorKind;
use std::{error::Error, fmt};

pub struct LocalError {
    kind: ErrorKind,
    message: &'static str,
}
impl LocalError {
    pub fn new(kind: ErrorKind, message: &'static str) -> Self {
        Self { kind, message }
    }
    pub fn input(message: &'static str) -> Self {
        Self::new(ErrorKind::InvalidInput, message)
    }
    pub fn missing(message: &'static str) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}
impl fmt::Debug for LocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
impl fmt::Display for LocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl Error for LocalError {}
macro_rules! source_error {
    ($source:ty, $message:literal) => {
        impl From<$source> for LocalError {
            fn from(error: $source) -> Self {
                Self::new(error.kind(), $message)
            }
        }
    };
}
source_error!(orven_core::Error, "local storage operation failed");
source_error!(
    orven_catalog::CatalogError,
    "catalog operation failed; check the selected scope and name"
);
source_error!(
    orven_branch::BranchError,
    "branch operation failed; check the selected branch and store"
);
source_error!(
    orven_document::DocumentError,
    "document input or operation failed validation"
);
source_error!(
    orven_tx::journal::JournalError,
    "journal recovery or persistence failed"
);
source_error!(
    orven_storage::tree::TreeError,
    "stored tree validation or access failed"
);
impl From<orven_tx::TransactionError> for LocalError {
    fn from(error: orven_tx::TransactionError) -> Self {
        let message = match error {
            orven_tx::TransactionError::CommitIndeterminate { .. }
            | orven_tx::TransactionError::GroupCommitIndeterminate { .. } => {
                "commit outcome is indeterminate; reopen and inspect the record before retrying"
            }
            orven_tx::TransactionError::RevisionConflict { .. } => {
                "document revision changed; read the current revision before retrying"
            }
            _ => "local transaction failed; check scope, identifiers, schema, and resource limits",
        };
        Self::new(error.kind(), message)
    }
}
impl From<orven_storage::SegmentError> for LocalError {
    fn from(error: orven_storage::SegmentError) -> Self {
        orven_core::Error::from(error).into()
    }
}
impl From<orven_storage::DirectoryError> for LocalError {
    fn from(error: orven_storage::DirectoryError) -> Self {
        let message = match error {
            orven_storage::DirectoryError::WriterBusy => {
                "the store is in use; finish the other local command and retry"
            }
            orven_storage::DirectoryError::AlreadyExists => {
                "store already exists; init requires a new workspace"
            }
            orven_storage::DirectoryError::Parent(_) => {
                "the storage parent must exist and be private to the current user"
            }
            orven_storage::DirectoryError::Unowned => {
                "directory is not an initialized OrvenDB store"
            }
            _ => {
                "could not open or persist the local store; check its path, permissions, and integrity"
            }
        };
        Self::new(error.kind(), message)
    }
}
impl From<std::collections::TryReserveError> for LocalError {
    fn from(_: std::collections::TryReserveError) -> Self {
        Self::new(
            ErrorKind::ResourceExhausted,
            "local command memory limit exceeded",
        )
    }
}
impl From<std::io::Error> for LocalError {
    fn from(_: std::io::Error) -> Self {
        Self::new(ErrorKind::Io, "could not read command input")
    }
}
