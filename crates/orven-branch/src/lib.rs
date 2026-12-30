mod ancestry;
mod catalog;
mod encoding;
mod entry;
mod error;
mod identity;
mod metadata;
mod snapshot;

pub use ancestry::validate_ancestry;
pub use catalog::{BranchCatalog, CatalogEdit};
pub use entry::BranchCatalogEntry;
pub use error::BranchError;
pub use identity::BranchIdentity;
pub use metadata::{BranchHead, BranchKind, BranchLineage, BranchMetadata, BranchState};
pub use snapshot::CatalogSnapshot;
