use orven_core::{cancellation::CancellationToken, page::PageReader, scope::SnapshotReference};

use super::{
    BranchCatalog, BranchError, BranchIdentity, BranchState, CatalogEdit, CatalogSnapshot,
};

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn create_snapshot(
        &mut self,
        source: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<CatalogSnapshot, BranchError> {
        cancel.check()?;
        let base = BranchCatalog::open(self.reader, self.tree.base(), cancel)?;
        let published = base
            .read_entry(source, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let current = self
            .read_entry(source, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let now = super::ttl::wall_now()?;
        if self
            .expiration(source, cancel)?
            .is_some_and(|expiration| !expiration.permits_read(now))
        {
            return Err(BranchError::Expired);
        }
        if matches!(
            current.metadata().state(),
            BranchState::Deleted | BranchState::DeletionPending
        ) {
            return Err(BranchError::InvalidState);
        }
        if published.metadata().head() != current.metadata().head() {
            return Err(BranchError::StaleCatalog);
        }
        let mut entropy = [0; 16];
        getrandom::fill(&mut entropy).map_err(BranchError::Entropy)?;
        let snapshot = format!("ss_{:032x}", u128::from_be_bytes(entropy))
            .parse()
            .map_err(|_| BranchError::InvalidSnapshot)?;
        let reference = SnapshotReference {
            database: source.database().clone(),
            snapshot,
            revision: published.metadata().head().revision(),
        };
        let snapshot = CatalogSnapshot::new(
            source.clone(),
            reference,
            published.metadata().head().root().clone(),
        )?;
        self.record_snapshot(&snapshot, cancel)?;
        Ok(snapshot)
    }
}
