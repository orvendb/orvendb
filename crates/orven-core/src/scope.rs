use crate::Revision;
use crate::identifier::{BranchId, DatabaseId, NamespaceId, SnapshotId};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DatabaseScope {
    pub namespace: NamespaceId,
    pub database: DatabaseId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchScope {
    pub database: DatabaseScope,
    pub branch: BranchId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotReference {
    pub database: DatabaseScope,
    pub snapshot: SnapshotId,
    pub revision: Revision,
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
