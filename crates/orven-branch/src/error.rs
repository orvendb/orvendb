use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::{Error, ErrorKind};

pub enum BranchError {
    SnapshotPinned,
    HistoryMissing,
    HistoryExpired,
    ReadOnly,
    PublicationBusy,
    WriterBusy,
    Closed,
    StaleHead,
    Expired,
    DepthUnavailable,
    DepthExceeded,
    ReservationRequired,
    QuotaExceeded,
    Catalog(orven_catalog::CatalogError),
    RegistryLimit,
    RegistryPoisoned,
    BranchMissing,
    InvalidState,
    StaleCatalog,
    DuplicateName,
    InvalidName,
    DuplicateBranch,
    DuplicateSnapshot,
    SequenceExhausted,
    ProtectedMain,
    MissingMain,
    MissingSnapshot,
    InvalidSnapshot,
    Tree(orven_storage::tree::TreeError),
    InvalidLimit,
    MissingParent,
    InvalidParent,
    AncestryCycle,
    AncestryLimit,
    Source(Error),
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
            Self::SnapshotPinned => ErrorKind::Conflict,
            Self::HistoryMissing | Self::HistoryExpired => ErrorKind::NotFound,
            Self::ReadOnly => ErrorKind::PermissionDenied,
            Self::PublicationBusy => ErrorKind::Conflict,
            Self::WriterBusy => ErrorKind::Conflict,
            Self::Closed => ErrorKind::Conflict,
            Self::StaleHead => ErrorKind::Conflict,
            Self::Expired => ErrorKind::Conflict,
            Self::DepthUnavailable => ErrorKind::Conflict,
            Self::DepthExceeded => ErrorKind::ResourceExhausted,
            Self::ReservationRequired => ErrorKind::Conflict,
            Self::QuotaExceeded => ErrorKind::ResourceExhausted,
            Self::Catalog(error) => error.kind(),
            Self::RegistryLimit => ErrorKind::ResourceExhausted,
            Self::RegistryPoisoned => ErrorKind::Conflict,
            Self::BranchMissing => ErrorKind::NotFound,
            Self::InvalidState => ErrorKind::Conflict,
            Self::StaleCatalog => ErrorKind::Conflict,
            Self::DuplicateName => ErrorKind::Conflict,
            Self::InvalidName => ErrorKind::InvalidInput,
            Self::DuplicateBranch | Self::DuplicateSnapshot => ErrorKind::Conflict,
            Self::SequenceExhausted => ErrorKind::ResourceExhausted,
            Self::ProtectedMain => ErrorKind::PermissionDenied,
            Self::MissingMain | Self::MissingSnapshot => ErrorKind::NotFound,
            Self::InvalidSnapshot => ErrorKind::InvalidInput,
            Self::Tree(error) => error.kind(),
            Self::InvalidLimit | Self::InvalidParent => ErrorKind::InvalidInput,
            Self::MissingParent => ErrorKind::NotFound,
            Self::AncestryCycle => ErrorKind::Corruption,
            Self::AncestryLimit => ErrorKind::ResourceExhausted,
            Self::Source(error) => error.kind(),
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
            Self::SnapshotPinned => "temporal_snapshot_pinned",
            Self::HistoryMissing => "temporal_history_missing",
            Self::HistoryExpired => "temporal_history_expired",
            Self::ReadOnly => "branch_read_only",
            Self::PublicationBusy => "branch_publication_busy",
            Self::WriterBusy => "branch_writer_busy",
            Self::Closed => "branch_closed",
            Self::StaleHead => "branch_stale_head",
            Self::Expired => "branch_expired",
            Self::DepthUnavailable => "branch_depth_index_required",
            Self::DepthExceeded => "branch_depth_limit",
            Self::ReservationRequired => "branch_capacity_reservation_required",
            Self::QuotaExceeded => "branch_quota",
            Self::Catalog(_) => "branch_catalog_roots",
            Self::RegistryLimit => "branch_registry_limit",
            Self::RegistryPoisoned => "branch_registry_poisoned",
            Self::BranchMissing => "branch_missing",
            Self::InvalidState => "branch_state",
            Self::StaleCatalog => "branch_catalog_stale",
            Self::DuplicateName => "branch_duplicate_name",
            Self::InvalidName => "branch_name",
            Self::DuplicateBranch => "branch_duplicate_id",
            Self::DuplicateSnapshot => "branch_duplicate_snapshot",
            Self::SequenceExhausted => "branch_creation_order_exhausted",
            Self::ProtectedMain => "branch_main_protected",
            Self::MissingMain => "branch_main_missing",
            Self::MissingSnapshot => "branch_snapshot_missing",
            Self::InvalidSnapshot => "branch_snapshot",
            Self::Tree(error) => error.code(),
            Self::InvalidLimit => "branch_limits",
            Self::MissingParent => "branch_parent_missing",
            Self::InvalidParent => "branch_parent_invalid",
            Self::AncestryCycle => "branch_ancestry_cycle",
            Self::AncestryLimit => "branch_ancestry_limit",
            Self::Source(_) => "branch_source",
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
            Self::Catalog(error) => Some(error),
            Self::Tree(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::Entropy(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
impl From<orven_catalog::CatalogError> for BranchError {
    fn from(error: orven_catalog::CatalogError) -> Self {
        Self::Catalog(error)
    }
}
impl From<orven_storage::tree::TreeError> for BranchError {
    fn from(error: orven_storage::tree::TreeError) -> Self {
        Self::Tree(error)
    }
}
impl From<Error> for BranchError {
    fn from(error: Error) -> Self {
        Self::Source(error)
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
