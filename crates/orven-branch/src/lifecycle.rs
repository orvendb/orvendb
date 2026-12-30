use std::num::NonZeroU64;

use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::LeafValue;

use super::{
    BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchKind, BranchState,
    CatalogEdit, catalog::branch_key,
};

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn transition(
        &mut self,
        identity: &BranchIdentity,
        expected: NonZeroU64,
        target: BranchState,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().can_transition_to(target) {
            return Err(BranchError::InvalidState);
        }
        self.change_state(
            identity,
            expected,
            &[entry.metadata().state()],
            target,
            cancel,
        )
    }
    pub fn mark_for_deletion(
        &mut self,
        identity: &BranchIdentity,
        expected: NonZeroU64,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        self.change_state(
            identity,
            expected,
            &[
                BranchState::Active,
                BranchState::Sealed,
                BranchState::Promoted,
            ],
            BranchState::DeletionPending,
            cancel,
        )
    }
    pub fn finalize_deletion(
        &mut self,
        identity: &BranchIdentity,
        expected: NonZeroU64,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        self.change_state(
            identity,
            expected,
            &[BranchState::DeletionPending],
            BranchState::Deleted,
            cancel,
        )
    }
    pub(crate) fn replace_descriptor(
        &mut self,
        entry: &BranchCatalogEntry,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let bytes = entry.encode()?;
        let sequence = self.sequence_update(entry.metadata().identity(), cancel)?;
        let key = branch_key(entry.metadata().identity())?;
        self.tree.apply_batch(
            &[
                orven_storage::tree::Mutation::Replace(&key, LeafValue::Inline(&bytes)),
                sequence.mutation(),
            ],
            cancel,
        )?;
        Ok(())
    }
    pub(crate) fn change_state(
        &mut self,
        identity: &BranchIdentity,
        expected: NonZeroU64,
        allowed: &[BranchState],
        state: BranchState,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if entry.metadata().kind() == BranchKind::Main {
            return Err(BranchError::ProtectedMain);
        }
        if entry.metadata().head().generation() != expected {
            return Err(BranchError::StaleCatalog);
        }
        if !allowed.contains(&entry.metadata().state()) {
            return Err(BranchError::InvalidState);
        }
        let generation = expected
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(BranchError::SequenceExhausted)?;
        let head = BranchHead::new(
            entry.metadata().head().root().clone(),
            entry.metadata().head().revision(),
            generation,
        );
        let metadata = entry.metadata().updated(head, state)?;
        let replacement = BranchCatalogEntry::new(metadata, entry.name())?;
        self.replace_descriptor(&replacement, cancel)?;
        Ok(replacement)
    }
    pub fn seal(
        &mut self,
        identity: &BranchIdentity,
        expected: NonZeroU64,
        cancel: &CancellationToken,
    ) -> Result<BranchCatalogEntry, BranchError> {
        self.change_state(
            identity,
            expected,
            &[BranchState::Active],
            BranchState::Sealed,
            cancel,
        )
    }
}
