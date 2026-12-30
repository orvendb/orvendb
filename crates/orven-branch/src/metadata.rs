use std::num::NonZeroU64;

use orven_core::{Revision, clock::Timestamp, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use super::{BranchError, BranchIdentity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BranchKind {
    Main,
    Working,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BranchState {
    Active,
    Sealed,
    Promoting,
    Promoted,
    DeletionPending,
    Deleted,
}
impl BranchState {
    pub fn can_transition_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::Active, Self::Sealed | Self::DeletionPending)
                | (Self::Sealed, Self::Promoting | Self::DeletionPending)
                | (Self::Promoting, Self::Sealed | Self::Promoted)
                | (Self::Promoted, Self::DeletionPending)
                | (Self::DeletionPending, Self::Deleted)
        )
    }
    pub fn is_readable(self) -> bool {
        !matches!(self, Self::DeletionPending | Self::Deleted)
    }
    pub fn is_writable(self) -> bool {
        self == Self::Active
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchHead {
    root: TreeRoot,
    revision: Revision,
    generation: NonZeroU64,
}
impl BranchHead {
    pub fn new(root: TreeRoot, revision: Revision, generation: NonZeroU64) -> Self {
        Self {
            root,
            revision,
            generation,
        }
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
    pub fn generation(&self) -> NonZeroU64 {
        self.generation
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchLineage {
    parent: Option<BranchIdentity>,
    base: Option<SnapshotReference>,
}
impl BranchLineage {
    pub const fn initial() -> Self {
        Self {
            parent: None,
            base: None,
        }
    }
    pub fn derived(parent: BranchIdentity, base: SnapshotReference) -> Result<Self, BranchError> {
        if parent.database() != &base.database {
            return Err(BranchError::ScopeMismatch);
        }
        Ok(Self {
            parent: Some(parent),
            base: Some(base),
        })
    }
    pub fn parent(&self) -> Option<&BranchIdentity> {
        self.parent.as_ref()
    }
    pub fn base(&self) -> Option<&SnapshotReference> {
        self.base.as_ref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchMetadata {
    identity: BranchIdentity,
    kind: BranchKind,
    lineage: BranchLineage,
    head: BranchHead,
    creation_order: NonZeroU64,
    created_at: Timestamp,
    state: BranchState,
}
impl BranchMetadata {
    pub(crate) fn updated(
        &self,
        head: BranchHead,
        state: BranchState,
    ) -> Result<Self, BranchError> {
        Self::new(
            self.identity.clone(),
            self.kind,
            self.lineage.clone(),
            head,
            self.creation_order,
            self.created_at,
            state,
        )
    }
    pub fn new(
        identity: BranchIdentity,
        kind: BranchKind,
        lineage: BranchLineage,
        head: BranchHead,
        creation_order: NonZeroU64,
        created_at: Timestamp,
        state: BranchState,
    ) -> Result<Self, BranchError> {
        if identity.store_id() != head.root.store_id()
            || identity.database() != head.root.database()
        {
            return Err(BranchError::ScopeMismatch);
        }
        if let Some(parent) = lineage.parent() {
            if parent.store_id() != identity.store_id() || parent.database() != identity.database()
            {
                return Err(BranchError::ScopeMismatch);
            }
            if parent == &identity {
                return Err(BranchError::InvalidMetadata);
            }
        }
        if (kind == BranchKind::Main
            && (lineage.parent().is_some()
                || creation_order != NonZeroU64::MIN
                || state != BranchState::Active))
            || (kind == BranchKind::Working
                && (lineage.parent().is_none() || creation_order == NonZeroU64::MIN))
        {
            return Err(BranchError::InvalidMetadata);
        }
        Ok(Self {
            identity,
            kind,
            lineage,
            head,
            creation_order,
            created_at,
            state,
        })
    }
    pub fn identity(&self) -> &BranchIdentity {
        &self.identity
    }
    pub fn kind(&self) -> BranchKind {
        self.kind
    }
    pub fn lineage(&self) -> &BranchLineage {
        &self.lineage
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
    pub fn creation_order(&self) -> NonZeroU64 {
        self.creation_order
    }
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }
    pub fn state(&self) -> BranchState {
        self.state
    }
}
