use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::TreeRoot;

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchSelector,
    BranchState,
};

#[derive(Clone, Debug)]
pub struct ResolvedBranch {
    pub(crate) entry: BranchCatalogEntry,
    pub(crate) catalog: TreeRoot,
}
impl ResolvedBranch {
    pub fn identity(&self) -> &BranchIdentity {
        self.entry.metadata().identity()
    }
    pub fn head(&self) -> &BranchHead {
        self.entry.metadata().head()
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn state(&self) -> BranchState {
        self.entry.metadata().state()
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn resolve(
        &self,
        database: &DatabaseScope,
        selector: BranchSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<ResolvedBranch, BranchError> {
        let entry = self
            .lookup(database, selector, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if matches!(
            entry.metadata().state(),
            BranchState::Deleted | BranchState::DeletionPending
        ) {
            return Err(BranchError::InvalidState);
        }
        Ok(ResolvedBranch {
            entry,
            catalog: self.root.clone(),
        })
    }
}
