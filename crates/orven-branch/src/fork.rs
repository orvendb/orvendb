use std::num::NonZeroU64;

use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, scope::SnapshotReference,
};

use super::{
    BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchKind, BranchLineage,
    BranchMetadata, BranchState, CatalogEdit, CatalogSnapshot,
    catalog::{check_identity, inline, snapshot_key},
};

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn fork_selected(
        &mut self,
        parent: &BranchIdentity,
        reference: &SnapshotReference,
        name: &str,
        created_at: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<BranchIdentity, BranchError> {
        let entry = self
            .read_entry(parent, cancel)?
            .ok_or(BranchError::MissingParent)?;
        let now = super::ttl::wall_now()?;
        if self
            .expiration(parent, cancel)?
            .is_some_and(|expiration| !expiration.permits_read(now))
        {
            return Err(BranchError::Expired);
        }
        if matches!(
            entry.metadata().state(),
            BranchState::Deleted | BranchState::DeletionPending
        ) {
            return Err(BranchError::InvalidState);
        }
        let snapshot = self
            .read_snapshot(reference, cancel)?
            .ok_or(BranchError::MissingSnapshot)?;
        if snapshot.source_branch() != parent
            || snapshot.root() != entry.metadata().head().root()
            || reference.revision != entry.metadata().head().revision()
        {
            return Err(BranchError::InvalidSnapshot);
        }
        self.fork_snapshot(reference, name, created_at, cancel)
    }
    pub fn read_snapshot(
        &mut self,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<Option<CatalogSnapshot>, BranchError> {
        if &reference.database != self.tree.base().database() {
            return Err(BranchError::ScopeMismatch);
        }
        let bytes = inline(self.tree.lookup(&snapshot_key(reference)?, cancel)?)?;
        bytes
            .map(|bytes| {
                let snapshot = CatalogSnapshot::decode(&bytes)?;
                check_identity(self.tree.base(), snapshot.source_branch())?;
                if snapshot.reference() != reference
                    || snapshot.root().page_size() != self.tree.base().page_size()
                {
                    return Err(BranchError::InvalidSnapshot);
                }
                Ok(snapshot)
            })
            .transpose()
    }
    pub fn fork_snapshot(
        &mut self,
        reference: &SnapshotReference,
        name: &str,
        created_at: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<BranchIdentity, BranchError> {
        cancel.check()?;
        let snapshot = self
            .read_snapshot(reference, cancel)?
            .ok_or(BranchError::MissingSnapshot)?;
        let identity = BranchIdentity::generate(
            self.tree.base().store_id().clone(),
            self.tree.base().database().clone(),
        )?;
        let metadata = BranchMetadata::new(
            identity.clone(),
            BranchKind::Working,
            BranchLineage::derived(snapshot.source_branch().clone(), reference.clone())?,
            BranchHead::new(snapshot.root().clone(), reference.revision, NonZeroU64::MIN),
            self.next_creation_order()?,
            created_at,
            BranchState::Active,
        )?;
        self.insert_entry(&BranchCatalogEntry::new(metadata, name)?, 4096, cancel)?;
        Ok(identity)
    }
}
