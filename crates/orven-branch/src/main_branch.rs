use std::num::NonZeroU64;

use orven_core::{Revision, cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_storage::tree::{LocalTreeRoot, TreeRoot};

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchKind,
    BranchLineage, BranchMetadata, BranchState, CatalogEdit,
};

fn check(entry: BranchCatalogEntry) -> Result<BranchCatalogEntry, BranchError> {
    if entry.metadata().kind() != BranchKind::Main
        || entry.name() != "main"
        || entry.metadata().creation_order() != NonZeroU64::MIN
        || entry.metadata().state() != BranchState::Active
    {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(entry)
}

impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn main(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        cancel.check()?;
        let Some(bytes) = self.state.main else {
            return Ok(None);
        };
        let identity = BranchIdentity::from_bytes(
            self.root.store_id().clone(),
            self.root.database().clone(),
            bytes,
        )?;
        Ok(Some(check(
            self.read_entry(&identity, cancel)?
                .ok_or(BranchError::InvalidEncoding)?,
        )?))
    }
}

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn initialize_main(
        &mut self,
        initial_revision: Revision,
        created_at: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<BranchIdentity, BranchError> {
        cancel.check()?;
        if let Some(bytes) = self.state.main {
            let identity = BranchIdentity::from_bytes(
                self.tree.base().store_id().clone(),
                self.tree.base().database().clone(),
                bytes,
            )?;
            check(
                self.read_entry(&identity, cancel)?
                    .ok_or(BranchError::InvalidEncoding)?,
            )?;
            return Ok(identity);
        }
        if self.state.maximum_order != 0 {
            return Err(BranchError::InvalidEncoding);
        }
        let identity = BranchIdentity::generate(
            self.tree.base().store_id().clone(),
            self.tree.base().database().clone(),
        )?;
        let root = TreeRoot::new(
            identity.store_id().clone(),
            identity.database().clone(),
            self.tree.base().page_size(),
            LocalTreeRoot::empty(),
        );
        let metadata = BranchMetadata::new(
            identity.clone(),
            BranchKind::Main,
            BranchLineage::initial(),
            BranchHead::new(root, initial_revision, NonZeroU64::MIN),
            NonZeroU64::MIN,
            created_at,
            BranchState::Active,
        )?;
        self.insert_entry(&BranchCatalogEntry::new(metadata, "main")?, 1, cancel)?;
        Ok(identity)
    }
}
