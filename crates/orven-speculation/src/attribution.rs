use orven_branch::BranchIdentity;
use orven_core::{clock::ClockContext, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use crate::{EvaluationQuery, ReferenceError, SemanticScope, WorkContext};

pub struct ResultAttribution {
    branch: BranchIdentity,
    root: TreeRoot,
    catalog_root: TreeRoot,
    named_snapshot: Option<SnapshotReference>,
    clock: ClockContext,
    semantics: SemanticScope,
    operation: Vec<u8>,
}
impl ResultAttribution {
    pub(crate) fn capture(
        work: &WorkContext,
        query: &EvaluationQuery,
        semantics: SemanticScope,
    ) -> Result<Self, ReferenceError> {
        let descriptor = work.descriptor();
        Ok(Self {
            branch: descriptor.branch().clone(),
            root: descriptor.root().clone(),
            catalog_root: descriptor.catalog_root().clone(),
            named_snapshot: descriptor.snapshot().cloned(),
            clock: descriptor.clock(),
            semantics,
            operation: query.normalized_operation()?,
        })
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog_root
    }
    pub fn named_snapshot(&self) -> Option<&SnapshotReference> {
        self.named_snapshot.as_ref()
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn semantics(&self) -> SemanticScope {
        self.semantics
    }
    pub fn compatible_with(&self, other: &Self) -> bool {
        self.branch.store_id() == other.branch.store_id()
            && self.branch.database() == other.branch.database()
            && self.operation == other.operation
            && self.semantics == other.semantics
            && self.clock == other.clock
    }
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>() + self.operation.capacity() + 8192
    }
}
