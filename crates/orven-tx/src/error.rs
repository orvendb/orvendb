use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::{Error, ErrorKind};

pub enum TransactionError {
    Decision(orven_decision::DecisionError),
    Temporal(crate::TemporalError),
    State(orven_state::StateError),
    Dependency(orven_dependency::DependencyError),
    Lifecycle(orven_lifecycle::LifecycleError),
    IsolationRequired,
    IsolationConflict(crate::ConflictCategory),
    Index(orven_index::IndexError),
    Document(orven_document::DocumentError),
    Cancelled {
        identity: Box<crate::TransactionIdentity>,
        cleanup: Option<Box<TransactionError>>,
    },
    GroupCancelled {
        identities: Vec<crate::TransactionIdentity>,
        cleanup: Option<Box<TransactionError>>,
    },
    GroupCommitIndeterminate {
        identities: Vec<crate::TransactionIdentity>,
        source: Box<TransactionError>,
    },
    UnsupportedDurability(orven_core::durability::DurabilityMode),
    OutcomeAlreadyRecorded,
    Journal(crate::journal::JournalError),
    CommitIndeterminate {
        identity: Box<crate::TransactionIdentity>,
        source: Box<TransactionError>,
    },
    EmptyWriteSet,
    RevisionConflict {
        expected: Option<orven_core::Revision>,
        observed: Option<orven_core::Revision>,
    },
    RevisionKeyMismatch,
    ScopeMismatch,
    AbortCleanup {
        writer: Option<orven_branch::BranchError>,
        pin: Option<orven_branch::BranchError>,
        admission_failed: bool,
    },
    ReadOnly,
    InvalidKey,
    Limit,
    Poisoned,
    StaleHead,
    Branch(orven_branch::BranchError),
    Catalog(orven_catalog::CatalogError),
    Tree(orven_storage::tree::TreeError),
    Source(Error),
    Allocation(TryReserveError),
}

impl TransactionError {
    pub fn conflict_category(&self) -> Option<crate::ConflictCategory> {
        match self {
            Self::IsolationConflict(category) => Some(*category),
            Self::StaleHead => Some(crate::ConflictCategory::BranchHead),
            Self::RevisionConflict { .. } => Some(crate::ConflictCategory::PointRead),
            Self::Index(orven_index::IndexError::Unique) => {
                Some(crate::ConflictCategory::UniqueReservation)
            }
            _ => None,
        }
    }
    pub fn retry_guidance(&self) -> &'static str {
        match self {
            Self::State(error) => error.retry_guidance(),
            Self::Dependency(error) => error.retry_guidance(),
            Self::Lifecycle(error) => error.retry_guidance(),
            Self::CommitIndeterminate { .. } | Self::GroupCommitIndeterminate { .. } => {
                "Reconcile the durable transaction outcome before retrying."
            }
            Self::Index(orven_index::IndexError::Unique) => {
                "Resolve the competing visible key; do not blindly retry the same claim."
            }
            Self::Index(orven_index::IndexError::Mismatch | orven_index::IndexError::Encoding) => {
                "Validate source documents and rebuild the affected index before retrying."
            }
            Self::IsolationConflict(_) | Self::StaleHead | Self::RevisionConflict { .. } => {
                "Begin a new transaction and repeat all reads and business validation before retrying."
            }
            Self::Limit => "Reduce the transaction or explicitly select a supported larger budget.",
            _ => "Resolve the reported error before retrying the operation.",
        }
    }
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Decision(error) => error.kind(),
            Self::Temporal(error) => error.kind(),
            Self::State(error) => error.kind(),
            Self::Dependency(error) => error.kind(),
            Self::Lifecycle(error) => error.kind(),
            Self::IsolationRequired => ErrorKind::InvalidInput,
            Self::IsolationConflict(_) => ErrorKind::Conflict,
            Self::Index(error) => error.kind(),
            Self::Document(error) => error.kind(),
            Self::Cancelled { .. } | Self::GroupCancelled { .. } => ErrorKind::Cancelled,
            Self::GroupCommitIndeterminate { .. } => ErrorKind::Io,
            Self::UnsupportedDurability(_) => ErrorKind::Unsupported,
            Self::OutcomeAlreadyRecorded => ErrorKind::Conflict,
            Self::Journal(error) => error.kind(),
            Self::CommitIndeterminate { .. } => ErrorKind::Io,
            Self::EmptyWriteSet => ErrorKind::InvalidInput,
            Self::RevisionConflict { .. } => ErrorKind::Conflict,
            Self::RevisionKeyMismatch => ErrorKind::InvalidInput,
            Self::ScopeMismatch => ErrorKind::PermissionDenied,
            Self::AbortCleanup { .. } => ErrorKind::Conflict,
            Self::ReadOnly => ErrorKind::PermissionDenied,
            Self::InvalidKey => ErrorKind::InvalidInput,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Poisoned | Self::StaleHead => ErrorKind::Conflict,
            Self::Branch(error) => error.kind(),
            Self::Catalog(error) => error.kind(),
            Self::Tree(error) => error.kind(),
            Self::Source(error) => error.kind(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Decision(error) => error.code(),
            Self::Temporal(error) => error.code(),
            Self::State(error) => error.code(),
            Self::Dependency(error) => error.code(),
            Self::Lifecycle(error) => error.code(),
            Self::IsolationRequired => "transaction_validated_mode_required",
            Self::IsolationConflict(category) => match category {
                crate::ConflictCategory::PointRead => "transaction_point_read_conflict",
                crate::ConflictCategory::ExactKey => "transaction_exact_predicate_conflict",
                crate::ConflictCategory::Range => "transaction_range_predicate_conflict",
                crate::ConflictCategory::Count => "transaction_count_predicate_conflict",
                crate::ConflictCategory::UniqueReservation => {
                    "transaction_unique_reservation_conflict"
                }
                crate::ConflictCategory::BranchHead => "transaction_stale_head",
            },
            Self::Index(error) => error.code(),
            Self::Document(_) => "transaction_document",
            Self::Cancelled { .. } => "transaction_cancelled",
            Self::GroupCancelled { .. } => "transaction_group_cancelled",
            Self::GroupCommitIndeterminate { .. } => "transaction_group_commit_indeterminate",
            Self::UnsupportedDurability(_) => "transaction_durability_unsupported",
            Self::OutcomeAlreadyRecorded => "transaction_outcome_recorded",
            Self::Journal(error) => error.code(),
            Self::CommitIndeterminate { .. } => "transaction_commit_indeterminate",
            Self::EmptyWriteSet => "transaction_empty_write_set",
            Self::RevisionConflict { .. } => "transaction_stale_revision",
            Self::RevisionKeyMismatch => "transaction_revision_key",
            Self::ScopeMismatch => "transaction_scope",
            Self::AbortCleanup { .. } => "transaction_abort_cleanup",
            Self::ReadOnly => "transaction_read_only",
            Self::InvalidKey => "transaction_key",
            Self::Limit => "transaction_limit",
            Self::Poisoned => "transaction_coordinator_poisoned",
            Self::StaleHead => "transaction_stale_head",
            Self::Branch(error) => error.code(),
            Self::Catalog(_) => "transaction_catalog",
            Self::Tree(error) => error.code(),
            Self::Source(_) => "transaction_source",
            Self::Allocation(_) => "transaction_allocation",
        }
    }
}

impl fmt::Debug for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransactionError")
            .field("code", &self.code())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transaction operation failed: {}", self.code())
    }
}

impl StdError for TransactionError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Decision(error) => Some(error),
            Self::Temporal(error) => Some(error),
            Self::State(error) => Some(error),
            Self::Dependency(error) => Some(error),
            Self::Lifecycle(error) => Some(error),
            Self::Index(error) => Some(error),
            Self::Document(error) => Some(error),
            Self::Cancelled { cleanup, .. } | Self::GroupCancelled { cleanup, .. } => cleanup
                .as_deref()
                .map(|source| source as &(dyn StdError + 'static)),
            Self::GroupCommitIndeterminate { source, .. } => Some(source.as_ref()),
            Self::Journal(error) => Some(error),
            Self::CommitIndeterminate { source, .. } => Some(source.as_ref()),
            Self::AbortCleanup { pin, writer, .. } => pin
                .as_ref()
                .or(writer.as_ref())
                .map(|error| error as &(dyn StdError + 'static)),
            Self::Branch(error) => Some(error),
            Self::Catalog(error) => Some(error),
            Self::Tree(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}

macro_rules! convert {
    ($source:ty, $variant:ident) => {
        impl From<$source> for TransactionError {
            fn from(error: $source) -> Self {
                Self::$variant(error)
            }
        }
    };
}

convert!(orven_branch::BranchError, Branch);
convert!(orven_index::IndexError, Index);
convert!(orven_document::DocumentError, Document);
convert!(orven_catalog::CatalogError, Catalog);
convert!(orven_storage::tree::TreeError, Tree);
convert!(Error, Source);
convert!(TryReserveError, Allocation);
convert!(crate::journal::JournalError, Journal);

convert!(orven_lifecycle::LifecycleError, Lifecycle);

convert!(orven_dependency::DependencyError, Dependency);

convert!(orven_state::StateError, State);

convert!(crate::TemporalError, Temporal);

convert!(orven_decision::DecisionError, Decision);
