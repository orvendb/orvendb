use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_storage::{
    AllocationOwner, AppendAllocator,
    tree::{EditLimits, FrozenTree, LeafValue, LookupValue, TreeEdit, TreeReader, TreeRoot},
};

use super::{BranchError, BranchHead, BranchIdentity, BranchState, ResolvedBranch};

pub struct BranchWrite<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    pub(crate) pin: Option<super::RootPin>,
    tree: TreeEdit<'reader, 'source, R>,
    selected: ResolvedBranch,
}
pub struct PreparedBranchWrite {
    pub(crate) expected_sequence: u64,
    pub(crate) pin: Option<super::RootPin>,
    pub(crate) identity: BranchIdentity,
    pub(crate) expected: BranchHead,
    pub(crate) tree: FrozenTree,
    pub(crate) revision: Revision,
}
impl PreparedBranchWrite {
    pub fn allocated_pages(&self) -> &[orven_core::page::PageId] {
        self.tree.allocated_pages()
    }
    pub fn identity(&self) -> &BranchIdentity {
        &self.identity
    }
    pub fn expected_head(&self) -> &BranchHead {
        &self.expected
    }
    pub fn root(&self) -> &TreeRoot {
        self.tree.root()
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
}
impl ResolvedBranch {
    pub fn edit<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        reader: &'reader TreeReader<'source, R>,
        owner: AllocationOwner,
        limits: EditLimits,
        cancel: &CancellationToken,
    ) -> Result<BranchWrite<'reader, 'source, R>, BranchError> {
        if &owner.scope.database != self.identity().database()
            || &owner.scope.branch != self.identity().id()
        {
            return Err(BranchError::ScopeMismatch);
        }
        if self.state() != BranchState::Active {
            return Err(BranchError::InvalidState);
        }
        let now = super::ttl::wall_now()?;
        if self
            .expiration
            .is_some_and(|expiration| !expiration.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        Ok(BranchWrite {
            reader,
            pin: None,
            tree: reader.edit(self.head().root(), owner, limits, cancel)?,
            selected: self.clone(),
        })
    }
}
impl<R: PageReader + ?Sized> BranchWrite<'_, '_, R> {
    pub fn freeze_catalog(
        self,
        roots: &super::CatalogRoots,
        allocator: &AppendAllocator<'_>,
        revision: Revision,
        cancel: &CancellationToken,
    ) -> Result<PreparedBranchWrite, BranchError> {
        self.check_expiration()?;
        if self.tree.dirty_page_count() != 0 {
            return Err(BranchError::InvalidState);
        }
        let tree = roots.freeze(
            self.reader,
            self.selected.head().root(),
            self.tree.owner().clone(),
            allocator,
            cancel,
        )?;
        if tree.root() != self.selected.head().root() && revision == self.selected.head().revision()
        {
            return Err(BranchError::InvalidMetadata);
        }
        Ok(PreparedBranchWrite {
            expected_sequence: self.selected.sequence,
            pin: self.pin,
            identity: self.selected.identity().clone(),
            expected: self.selected.head().clone(),
            tree,
            revision,
        })
    }
    pub fn abort(mut self) -> Result<(), BranchError> {
        if let Some(pin) = self.pin.take() {
            pin.release()?;
        }
        Ok(())
    }
    fn check_expiration(&self) -> Result<(), BranchError> {
        let now = super::ttl::wall_now()?;
        if self
            .selected
            .expiration
            .is_some_and(|expiration| !expiration.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        Ok(())
    }
    pub fn insert(
        &mut self,
        key: &[u8],
        value: LeafValue<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        self.check_expiration()?;
        Ok(self.tree.insert(key, value, cancel)?)
    }
    pub fn replace(
        &mut self,
        key: &[u8],
        value: LeafValue<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        self.check_expiration()?;
        Ok(self.tree.replace(key, value, cancel)?)
    }
    pub fn remove(&mut self, key: &[u8], cancel: &CancellationToken) -> Result<(), BranchError> {
        self.check_expiration()?;
        Ok(self.tree.remove(key, cancel)?)
    }
    pub fn lookup(
        &mut self,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<LookupValue>, BranchError> {
        Ok(self.tree.lookup(key, cancel)?)
    }
    pub fn freeze(
        self,
        allocator: &AppendAllocator<'_>,
        revision: Revision,
        cancel: &CancellationToken,
    ) -> Result<PreparedBranchWrite, BranchError> {
        self.check_expiration()?;
        let tree = self.tree.freeze(allocator, cancel)?;
        if tree.root() != self.selected.head().root() && revision == self.selected.head().revision()
        {
            return Err(BranchError::InvalidMetadata);
        }
        Ok(PreparedBranchWrite {
            expected_sequence: self.selected.sequence,
            pin: self.pin,
            identity: self.selected.identity().clone(),
            expected: self.selected.head().clone(),
            tree,
            revision,
        })
    }
}
