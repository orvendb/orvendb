use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;

use crate::{
    BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchKind, BranchState,
    PreparedCatalog, PublicationGuard, RootRegistry,
};

impl RootRegistry {
    pub fn reserve_pruning(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        cancel: &CancellationToken,
    ) -> Result<(PublicationGuard, BranchIdentity, BranchHead), BranchError> {
        let state = self.lock()?;
        if state.entries.len() != prepared.entries.len()
            || state.quota != prepared.quota
            || state.expirations != prepared.expirations
        {
            return Err(BranchError::InvalidMetadata);
        }
        let mut previous_snapshots = state
            .durable
            .iter()
            .filter(|reference| reference.kind() == crate::RootPinKind::NamedSnapshot);
        let mut next_snapshots = prepared
            .durable
            .iter()
            .filter(|reference| reference.kind() == crate::RootPinKind::NamedSnapshot);
        loop {
            match (previous_snapshots.next(), next_snapshots.next()) {
                (None, None) => break,
                (Some(previous), Some(next))
                    if previous.root() == next.root()
                        && previous.branch() == next.branch()
                        && previous.snapshot() == next.snapshot() => {}
                _ => return Err(BranchError::InvalidMetadata),
            }
        }
        let main = state
            .entries
            .values()
            .find(|entry| entry.metadata().kind() == BranchKind::Main)
            .ok_or(BranchError::BranchMissing)?;
        let identity = main.metadata().identity().clone();
        let main_head = main.metadata().head().clone();
        let mut changed = 0usize;
        for (id, next) in &prepared.entries {
            cancel.check()?;
            let previous = state.entries.get(id).ok_or(BranchError::BranchMissing)?;
            if previous == next {
                continue;
            }
            let metadata = previous.metadata();
            if metadata.kind() == BranchKind::Main {
                return Err(BranchError::ProtectedMain);
            }
            if !matches!(
                metadata.state(),
                BranchState::Active | BranchState::Sealed | BranchState::Promoted
            ) {
                return Err(BranchError::InvalidState);
            }
            let generation = metadata
                .head()
                .generation()
                .get()
                .checked_add(1)
                .and_then(std::num::NonZeroU64::new)
                .ok_or(BranchError::SequenceExhausted)?;
            let head = BranchHead::new(
                metadata.head().root().clone(),
                metadata.head().revision(),
                generation,
            );
            let expected = BranchCatalogEntry::new(
                metadata.updated(head, BranchState::DeletionPending)?,
                previous.name(),
            )?;
            if next != &expected {
                return Err(BranchError::InvalidMetadata);
            }
            changed += 1;
        }
        if changed == 0 {
            return Err(BranchError::InvalidMetadata);
        }
        drop(state);
        let guard = self.reserve_publication(expected, prepared, cancel)?;
        Ok((guard, identity, main_head))
    }
}
