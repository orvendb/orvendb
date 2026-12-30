use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, Mutation};

use super::{
    BranchCatalogEntry, BranchError, BranchIdentity, BranchKind, BranchState, CatalogEdit,
    catalog::{branch_key, check_identity, name_key},
    validate_branch_name,
};

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn rename(
        &mut self,
        identity: &BranchIdentity,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        cancel.check()?;
        check_identity(self.tree.base(), identity)?;
        validate_branch_name(name)?;
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let indexed = self
            .entry_by_name(entry.name(), cancel)?
            .ok_or(BranchError::InvalidEncoding)?;
        if indexed.metadata().identity() != identity {
            return Err(BranchError::InvalidEncoding);
        }
        if matches!(
            entry.metadata().state(),
            BranchState::DeletionPending | BranchState::Deleted
        ) {
            return Err(BranchError::InvalidState);
        }
        if entry.name() == name {
            return Ok(entry);
        }
        if entry.metadata().kind() == BranchKind::Main {
            return Err(BranchError::ProtectedMain);
        }
        let replacement = BranchCatalogEntry::new(entry.metadata().clone(), name)?;
        if self.entry_by_name(name, cancel)?.is_some() {
            return Err(BranchError::DuplicateName);
        }
        let old_key = name_key(entry.name())?;
        let new_key = name_key(name)?;
        let descriptor_key = branch_key(identity)?;
        let bytes = replacement.encode()?;
        let id = identity.bytes()?;
        let sequence = self.sequence_update(identity, cancel)?;
        self.tree.apply_batch(
            &[
                Mutation::Remove(&old_key),
                Mutation::Insert(&new_key, LeafValue::Inline(&id)),
                Mutation::Replace(&descriptor_key, LeafValue::Inline(&bytes)),
                sequence.mutation(),
            ],
            cancel,
        )?;
        Ok(replacement)
    }
}
