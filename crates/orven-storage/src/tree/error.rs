use std::collections::TryReserveError;
use std::error::Error as StdError;
use std::fmt;

use orven_core::{Error, ErrorKind};

pub enum TreeError {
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
}

impl fmt::Debug for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TreeError")
            .field("code", &self.code())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ordered tree operation failed: {}", self.code())
    }
}
impl StdError for TreeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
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
