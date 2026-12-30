use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::TreeRoot;

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchSelector,
    BranchState,
};

#[derive(Clone, Debug)]
pub struct ResolvedBranch {
    pub(crate) sequence: u64,
    pub(crate) expiration: Option<super::BranchExpiration>,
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
        self.resolve_at(database, selector, super::ttl::wall_now()?, cancel)
    }
    pub fn resolve_at(
        &self,
        database: &DatabaseScope,
        selector: BranchSelector<'_>,
        now: orven_core::clock::Timestamp,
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
        let expiration = self.expiration(entry.metadata().identity(), cancel)?;
        if expiration.is_some_and(|expiration| !expiration.permits_read(now)) {
            return Err(BranchError::Expired);
        }
        Ok(ResolvedBranch {
            sequence: self.change_sequence(entry.metadata().identity(), cancel)?,
            expiration,
            entry,
            catalog: self.root.clone(),
        })
    }
}
