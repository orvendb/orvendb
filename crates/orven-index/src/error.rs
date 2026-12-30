use orven_core::ErrorKind;
use std::{error::Error, fmt};

pub enum IndexError {
    Definition,
    Type,
    Limit,
    Encoding,
    Missing,
    Unique,
    StaleGeneration,
    StaleCursor,
    Mismatch,
    Catalog(orven_catalog::CatalogError),
    Tree(orven_storage::tree::TreeError),
    Source(orven_core::Error),
    Allocation(std::collections::TryReserveError),
}
impl IndexError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Definition => "index_definition",
            Self::Type => "index_field_type",
            Self::Limit => "index_limit",
            Self::Encoding => "index_encoding",
            Self::Missing => "index_missing",
            Self::Unique => "index_unique_conflict",
            Self::StaleGeneration => "index_stale_generation",
            Self::StaleCursor => "index_stale_cursor",
            Self::Mismatch => "index_document_mismatch",
            Self::Catalog(_) => "index_catalog",
            Self::Tree(_) => "index_tree",
            Self::Source(_) => "index_source",
            Self::Allocation(_) => "index_allocation",
        }
    }
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Definition | Self::Type => ErrorKind::InvalidInput,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Encoding | Self::Mismatch => ErrorKind::Corruption,
            Self::Missing => ErrorKind::NotFound,
            Self::Unique | Self::StaleGeneration | Self::StaleCursor => ErrorKind::Conflict,
            Self::Catalog(e) => e.kind(),
            Self::Tree(e) => e.kind(),
            Self::Source(e) => e.kind(),
        }
    }
}
impl fmt::Debug for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
impl Error for IndexError {}
macro_rules! convert {
    ($source:ty, $variant:ident) => {
        impl From<$source> for IndexError {
            fn from(e: $source) -> Self {
                Self::$variant(e)
            }
        }
    };
}
convert!(orven_catalog::CatalogError, Catalog);
convert!(orven_storage::tree::TreeError, Tree);
convert!(orven_core::Error, Source);
convert!(std::collections::TryReserveError, Allocation);
