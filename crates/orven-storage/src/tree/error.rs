use std::collections::TryReserveError;
use std::error::Error as StdError;
use std::fmt;

use orven_core::{Error, ErrorKind};

pub enum TreeError {
    Integrity {
        context: Box<super::IntegrityContext>,
        source: Box<TreeError>,
    },
    IteratorMemory,
    TraversalLimit,
    Batch {
        operation: usize,
        source: Box<TreeError>,
    },
    EditLimit,
    GeometryMismatch,
    StoreMismatch,
    StaleRoot,
    Preparation {
        source: Box<TreeError>,
        cleanup: Option<Box<TreeError>>,
        cleanup_failures: u32,
    },
    ChildNotFound,
    SplitNotRequired,
    RebalanceImpossible,
    KeyNotFound,
    DuplicateKey,
    InvalidOverflowChunk,
    OverflowLimit,
    OverflowLengthMismatch,
    Output(std::io::Error),
    InvalidOverflowDescriptor,
    MalformedOverflow,
    InvalidLimits,
    Cycle,
    KeyRange,
    NodeType,
    HeightMismatch,
    DepthLimit,
    Read {
        page: orven_core::page::PageId,
        source: Error,
    },
    AtPage {
        page: orven_core::page::PageId,
        source: Box<TreeError>,
    },
    Decode(crate::PageDecodeError),
    Source(Error),
    MalformedRoot,
    MalformedInternal,
    InvalidHeight,
    DuplicateChild,
    InvalidKey,
    KeyOrder,
    MalformedLeaf,
    UnsupportedVersion,
    UnsupportedValueKind,
    PageFull,
    EntryIndex,
    Allocation(TryReserveError),
    Page(crate::PageError),
}

impl TreeError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Integrity { context, source } => {
                if context.violation() == super::IntegrityViolation::KeyOrder {
                    ErrorKind::Corruption
                } else {
                    source.kind()
                }
            }
            Self::IteratorMemory => ErrorKind::ResourceExhausted,
            Self::TraversalLimit => ErrorKind::ResourceExhausted,
            Self::Batch { source, .. } => source.kind(),
            Self::EditLimit => ErrorKind::ResourceExhausted,
            Self::GeometryMismatch => ErrorKind::InvalidInput,
            Self::StoreMismatch => ErrorKind::PermissionDenied,
            Self::StaleRoot => ErrorKind::Conflict,
            Self::Preparation { source, .. } => source.kind(),
            Self::ChildNotFound => ErrorKind::NotFound,
            Self::SplitNotRequired => ErrorKind::InvalidInput,
            Self::RebalanceImpossible => ErrorKind::ResourceExhausted,
            Self::KeyNotFound => ErrorKind::NotFound,
            Self::DuplicateKey => ErrorKind::Conflict,
            Self::InvalidOverflowChunk => ErrorKind::InvalidInput,
            Self::OverflowLimit => ErrorKind::ResourceExhausted,
            Self::OverflowLengthMismatch => ErrorKind::Corruption,
            Self::Output(error) => match error.kind() {
                std::io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                std::io::ErrorKind::StorageFull | std::io::ErrorKind::OutOfMemory => {
                    ErrorKind::ResourceExhausted
                }
                _ => ErrorKind::Io,
            },
            Self::InvalidOverflowDescriptor => ErrorKind::InvalidInput,
            Self::MalformedOverflow => ErrorKind::Corruption,
            Self::InvalidLimits => ErrorKind::InvalidInput,
            Self::Cycle => ErrorKind::Corruption,
            Self::KeyRange | Self::NodeType | Self::HeightMismatch => ErrorKind::Corruption,
            Self::DepthLimit => ErrorKind::ResourceExhausted,
            Self::Read { source, .. } | Self::Source(source) => source.kind(),
            Self::AtPage { source, .. } => source.kind(),
            Self::Decode(error) => error.kind(),
            Self::InvalidHeight => ErrorKind::InvalidInput,
            Self::MalformedInternal | Self::DuplicateChild | Self::MalformedRoot => {
                ErrorKind::Corruption
            }
            Self::InvalidKey | Self::KeyOrder | Self::EntryIndex => ErrorKind::InvalidInput,
            Self::UnsupportedVersion | Self::UnsupportedValueKind => ErrorKind::Unsupported,
            Self::PageFull | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Page(error) => error.kind(),
            Self::MalformedLeaf => ErrorKind::Corruption,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Integrity { context, .. } => context.code(),
            Self::IteratorMemory => "tree_iterator_memory",
            Self::TraversalLimit => "tree_traversal_limit",
            Self::Batch { .. } => "tree_mutation_batch",
            Self::EditLimit => "tree_edit_limit",
            Self::GeometryMismatch => "tree_page_geometry",
            Self::StoreMismatch => "tree_store_mismatch",
            Self::StaleRoot => "tree_stale_root",
            Self::Preparation { .. } => "tree_preparation_cleanup",
            Self::ChildNotFound => "tree_child_not_found",
            Self::SplitNotRequired => "tree_split_not_required",
            Self::RebalanceImpossible => "tree_rebalance_capacity",
            Self::KeyNotFound => "tree_key_not_found",
            Self::DuplicateKey => "tree_duplicate_key",
            Self::InvalidOverflowChunk => "tree_overflow_chunk",
            Self::OverflowLimit => "tree_overflow_limit",
            Self::OverflowLengthMismatch => "tree_overflow_length",
            Self::Output(_) => "tree_overflow_output",
            Self::InvalidOverflowDescriptor => "tree_overflow_descriptor",
            Self::MalformedOverflow => "tree_overflow_layout",
            Self::InvalidLimits => "tree_read_limits",
            Self::Cycle => "tree_cycle",
            Self::KeyRange => "tree_key_range",
            Self::NodeType => "tree_node_type",
            Self::HeightMismatch => "tree_height_mismatch",
            Self::DepthLimit => "tree_depth_limit",
            Self::Read { .. } => "tree_page_read",
            Self::AtPage { source, .. } => source.code(),
            Self::Decode(error) => error.code(),
            Self::Source(error) => error.kind().code(),
            Self::MalformedRoot => "tree_root_layout",
            Self::MalformedInternal => "tree_internal_layout",
            Self::InvalidHeight => "tree_height",
            Self::DuplicateChild => "tree_duplicate_child",
            Self::InvalidKey => "tree_key",
            Self::KeyOrder => "tree_key_order",
            Self::MalformedLeaf => "tree_leaf_layout",
            Self::UnsupportedVersion => "tree_node_version",
            Self::UnsupportedValueKind => "tree_value_kind",
            Self::PageFull => "tree_node_capacity",
            Self::EntryIndex => "tree_entry_index",
            Self::Allocation(_) => "tree_allocation",
            Self::Page(error) => error.code(),
        }
    }

    pub fn page_id(&self) -> Option<orven_core::page::PageId> {
        match self {
            Self::Integrity { context, .. } => context.page_id(),
            Self::Batch { source, .. } => source.page_id(),
            Self::Read { page, .. } | Self::AtPage { page, .. } => Some(*page),
            Self::Decode(error) => Some(error.page_id()),
            _ => None,
        }
    }
}

impl fmt::Debug for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TreeError")
            .field("code", &self.code())
            .field("page", &self.page_id())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::Integrity { context, .. } = self {
            return write!(
                formatter,
                "tree integrity check failed: {:?} at page {:?}, root {:?}: {}",
                context.violation(),
                context.page_id(),
                context.root().local(),
                context.code()
            );
        }
        write!(formatter, "ordered tree operation failed: {}", self.code())
    }
}
impl StdError for TreeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Integrity { source, .. } => Some(source.as_ref()),
            Self::Batch { source, .. } => Some(source.as_ref()),
            Self::Output(error) => Some(error),
            Self::Preparation { source, .. } => Some(source.as_ref()),
            Self::Read { source, .. } | Self::Source(source) => Some(source),
            Self::AtPage { source, .. } => Some(source.as_ref()),
            Self::Decode(error) => Some(error),
            Self::Allocation(error) => Some(error),
            Self::Page(error) => Some(error),
            _ => None,
        }
    }
}
impl From<crate::PageError> for TreeError {
    fn from(source: crate::PageError) -> Self {
        Self::Page(source)
    }
}
impl From<TryReserveError> for TreeError {
    fn from(source: TryReserveError) -> Self {
        Self::Allocation(source)
    }
}
impl From<TreeError> for Error {
    fn from(source: TreeError) -> Self {
        Self::with_source(source.kind(), source)
    }
}

impl From<Error> for TreeError {
    fn from(source: Error) -> Self {
        Self::Source(source)
    }
}
