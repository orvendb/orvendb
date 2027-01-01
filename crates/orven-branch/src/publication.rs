use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;
use std::collections::HashMap;

use super::{BranchError, PreparedCatalog, RootRegistry};

fn retention_key(reference: &super::RootReference) -> Result<(u8, [u8; 16], &str), BranchError> {
    let kind = match reference.kind() {
        super::RootPinKind::NamedSnapshot => 0,
        super::RootPinKind::DescendantBase => 1,
        super::RootPinKind::DecisionSource => 2,
        _ => return Err(BranchError::InvalidMetadata),
    };
    Ok((
        kind,
        reference
            .branch()
            .ok_or(BranchError::InvalidMetadata)?
            .bytes()?,
        reference
            .snapshot()
            .ok_or(BranchError::InvalidMetadata)?
            .snapshot
            .as_str(),
    ))
}

pub struct PublicationGuard {
    registry: RootRegistry,
    expected: TreeRoot,
    prepared: Option<PreparedCatalog>,
    id: u64,
    epoch: u64,
    irreversible: bool,
    finished: bool,
}
impl RootRegistry {
    pub fn reserve_catalog_additions(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        cancel: &CancellationToken,
    ) -> Result<(PublicationGuard, super::BranchIdentity, super::BranchHead), BranchError> {
        let state = self.lock()?;
        let mut retained = HashMap::new();
        retained.try_reserve(prepared.durable.len())?;
        for reference in &prepared.durable {
            cancel.check()?;
            if retained
                .insert(retention_key(reference)?, reference)
                .is_some()
            {
                return Err(BranchError::InvalidMetadata);
            }
        }
        for reference in &state.durable {
            cancel.check()?;
            let next = retained
                .get(&retention_key(reference)?)
                .ok_or(BranchError::InvalidMetadata)?;
            if reference.root() != next.root() || reference.snapshot() != next.snapshot() {
                return Err(BranchError::InvalidMetadata);
            }
        }
        if state.quota != prepared.quota
            || state.expirations != prepared.expirations
            || state
                .entries
                .iter()
                .any(|(id, entry)| prepared.entries.get(id) != Some(entry))
        {
            return Err(BranchError::InvalidMetadata);
        }
        let main = state
            .entries
            .values()
            .find(|entry| entry.metadata().kind() == super::BranchKind::Main)
            .ok_or(BranchError::BranchMissing)?;
        let identity = main.metadata().identity().clone();
        let head = main.metadata().head().clone();
        drop(state);
        let guard = self.reserve_publication_inner(expected, prepared, true, cancel)?;
        Ok((guard, identity, head))
    }
    pub fn reserve_publication(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        cancel: &CancellationToken,
    ) -> Result<PublicationGuard, BranchError> {
        self.reserve_publication_inner(expected, prepared, false, cancel)
    }
    fn reserve_publication_inner(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        additions: bool,
        cancel: &CancellationToken,
    ) -> Result<PublicationGuard, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.publication.is_some() || state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        if (!additions && prepared.entries.len() != state.entries.len())
            || prepared.quota != state.quota
        {
            return Err(BranchError::InvalidState);
        }
        let epoch = self.validate_candidate(&state, expected, &prepared, None, cancel)?;
        let id = state
            .next_publication
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        state.next_publication = id;
        state.history_release =
            !super::history_publication::removed_snapshots(&state, &prepared)?.is_empty();
        state.publication = Some(id);
        Ok(PublicationGuard {
            registry: self.clone(),
            expected: expected.clone(),
            prepared: Some(prepared),
            id,
            epoch,
            irreversible: false,
            finished: false,
        })
    }
}
impl PublicationGuard {
    pub fn root(&self) -> Result<&TreeRoot, BranchError> {
        self.prepared
            .as_ref()
            .map(PreparedCatalog::root)
            .ok_or(BranchError::InvalidState)
    }
    pub fn recheck(&self, cancel: &CancellationToken) -> Result<(), BranchError> {
        let state = self.registry.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.publication != Some(self.id) {
            return Err(BranchError::RegistryPoisoned);
        }
        self.registry.validate_candidate(
            &state,
            &self.expected,
            self.prepared.as_ref().ok_or(BranchError::InvalidState)?,
            None,
            cancel,
        )?;
        Ok(())
    }
    pub fn begin_commit(&mut self, cancel: &CancellationToken) -> Result<(), BranchError> {
        self.recheck(cancel)?;
        self.irreversible = true;
        Ok(())
    }
    pub fn publish(mut self) -> Result<TreeRoot, BranchError> {
        if !self.irreversible {
            return Err(BranchError::InvalidState);
        }
        let mut state = self.registry.lock()?;
        if state.publication != Some(self.id) || !state.root.same_version(&self.expected) {
            return Err(BranchError::RegistryPoisoned);
        }
        let prepared = self.prepared.take().ok_or(BranchError::InvalidState)?;
        state.root = prepared.frozen.root().clone();
        state.durable = prepared.durable;
        state.quota = prepared.quota;
        state.expirations = prepared.expirations;
        state.sequences = prepared.sequences;
        state.entries = prepared.entries;
        state.epoch = self.epoch;
        state.publication = None;
        state.history_release = false;
        self.finished = true;
        let root = state.root.clone();
        drop(state);
        drop(prepared.guards);
        Ok(root)
    }
}
impl Drop for PublicationGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        match self.registry.state.lock() {
            Ok(mut state) => {
                if state.publication != Some(self.id) || self.irreversible {
                    state.fail_closed = true;
                } else {
                    state.publication = None;
                    state.history_release = false;
                }
            }
            Err(poisoned) => poisoned.into_inner().fail_closed = true,
        }
    }
}
