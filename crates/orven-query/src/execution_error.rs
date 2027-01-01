use crate::LanguageError;
use orven_core::ErrorKind;
use std::{error::Error, fmt};

pub enum ExecutionError {
    Language(LanguageError),
    Branch(Box<orven_branch::BranchError>),
    Catalog(Box<orven_catalog::CatalogError>),
    Transaction(Box<orven_tx::TransactionError>),
    Document(Box<orven_document::DocumentError>),
    Core(orven_core::Error),
}
impl ExecutionError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Language(e) => e.kind(),
            Self::Branch(e) => e.kind(),
            Self::Catalog(e) => e.kind(),
            Self::Transaction(e) => e.kind(),
            Self::Document(e) => e.kind(),
            Self::Core(e) => e.kind(),
        }
    }
}
impl fmt::Debug for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutionError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "query execution failed: {}", self.kind().code())
    }
}
impl Error for ExecutionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Language(e) => e,
            Self::Branch(e) => e.as_ref(),
            Self::Catalog(e) => e.as_ref(),
            Self::Transaction(e) => e.as_ref(),
            Self::Document(e) => e.as_ref(),
            Self::Core(e) => e,
        })
    }
}
impl From<LanguageError> for ExecutionError {
    fn from(e: LanguageError) -> Self {
        Self::Language(e)
    }
}
impl From<orven_core::Error> for ExecutionError {
    fn from(e: orven_core::Error) -> Self {
        Self::Core(e)
    }
}
impl From<orven_branch::BranchError> for ExecutionError {
    fn from(e: orven_branch::BranchError) -> Self {
        Self::Branch(Box::new(e))
    }
}
impl From<orven_catalog::CatalogError> for ExecutionError {
    fn from(e: orven_catalog::CatalogError) -> Self {
        Self::Catalog(Box::new(e))
    }
}
impl From<orven_tx::TransactionError> for ExecutionError {
    fn from(e: orven_tx::TransactionError) -> Self {
        Self::Transaction(Box::new(e))
    }
}
impl From<orven_document::DocumentError> for ExecutionError {
    fn from(e: orven_document::DocumentError) -> Self {
        Self::Document(Box::new(e))
    }
}
impl From<std::collections::TryReserveError> for ExecutionError {
    fn from(e: std::collections::TryReserveError) -> Self {
        Self::Language(e.into())
    }
}
pub(crate) fn failure(code: crate::ErrorCode) -> ExecutionError {
    LanguageError::new(code, crate::Span::at(0, 0)).into()
}

impl From<orven_tx::state::StateError> for ExecutionError {
    fn from(error: orven_tx::state::StateError) -> Self {
        orven_tx::TransactionError::from(error).into()
    }
}
