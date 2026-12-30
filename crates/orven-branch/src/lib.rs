mod ancestry;
mod encoding;
mod error;
mod identity;
mod metadata;

pub use ancestry::validate_ancestry;
pub use error::BranchError;
pub use identity::BranchIdentity;
pub use metadata::{BranchHead, BranchKind, BranchLineage, BranchMetadata, BranchState};
