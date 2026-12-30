mod ancestry;
mod catalog;
mod encoding;
mod entry;
mod error;
mod identity;
mod main_branch;
mod metadata;
mod name;
mod snapshot;

pub use ancestry::validate_ancestry;
pub use catalog::{BranchCatalog, CatalogEdit};
pub use entry::BranchCatalogEntry;
pub use error::BranchError;
pub use identity::BranchIdentity;
pub use metadata::{BranchHead, BranchKind, BranchLineage, BranchMetadata, BranchState};
pub use name::{MAX_BRANCH_NAME_BYTES, validate_branch_name};
pub use snapshot::CatalogSnapshot;
