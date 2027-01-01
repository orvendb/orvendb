use crate::registry::RegistryState;
use crate::{
    BranchError, BranchHead, BranchIdentity, BranchKind, PreparedCatalog, PublicationGuard,
    RootPinKind, RootRegistry,
};
use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;
fn snapshot_map(
    references: &[crate::RootReference],
) -> Result<std::collections::HashMap<&str, &crate::RootReference>, BranchError> {
    let mut map = std::collections::HashMap::new();
    map.try_reserve(references.len())?;
    for reference in references
        .iter()
        .filter(|r| r.kind() == RootPinKind::NamedSnapshot)
    {
        let name = reference
            .snapshot()
            .ok_or(BranchError::InvalidSnapshot)?
            .snapshot
            .as_str();
        if map.insert(name, reference).is_some() {
            return Err(BranchError::InvalidSnapshot);
        }
    }
    Ok(map)
}
pub(crate) fn removed_snapshots<'a>(
    state: &'a RegistryState,
    prepared: &PreparedCatalog,
) -> Result<Vec<&'a crate::RootReference>, BranchError> {
    let next = snapshot_map(&prepared.durable)?;
    let mut removed = Vec::new();
    for reference in state
        .durable
        .iter()
        .filter(|r| r.kind() == RootPinKind::NamedSnapshot)
    {
        let snapshot = reference.snapshot().ok_or(BranchError::InvalidSnapshot)?;
        if !next.contains_key(snapshot.snapshot.as_str()) {
            if removed.len() >= 256 {
                return Err(BranchError::RegistryLimit);
            }
            removed.try_reserve(1)?;
            removed.push(reference);
        }
    }
    Ok(removed)
}
pub(crate) fn validate_removals(
    state: &RegistryState,
    prepared: &PreparedCatalog,
) -> Result<(), BranchError> {
    let next = snapshot_map(&prepared.durable)?;
    for previous in state
        .durable
        .iter()
        .filter(|p| p.kind() == RootPinKind::NamedSnapshot)
    {
        let snapshot = previous.snapshot().ok_or(BranchError::InvalidSnapshot)?;
        if let Some(next) = next.get(snapshot.snapshot.as_str())
            && (next.snapshot() != Some(snapshot)
                || next.root() != previous.root()
                || next.branch() != previous.branch())
        {
            return Err(BranchError::InvalidSnapshot);
        }
    }
    for removed in removed_snapshots(state, prepared)? {
        if state.pins.values().any(|p| {
            p.kind() == RootPinKind::Catalog
                || p.snapshot() == removed.snapshot()
                || p.root() == removed.root()
        }) || prepared.durable.iter().any(|p| {
            matches!(
                p.kind(),
                RootPinKind::DescendantBase | RootPinKind::DecisionSource
            ) && p.snapshot() == removed.snapshot()
        }) {
            return Err(BranchError::SnapshotPinned);
        }
    }
    Ok(())
}
impl RootRegistry {
    pub fn reserve_history_maintenance(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        cancel: &CancellationToken,
    ) -> Result<(PublicationGuard, BranchIdentity, BranchHead), BranchError> {
        let state = self.lock()?;
        if state.entries != prepared.entries
            || state.sequences != prepared.sequences
            || state.expirations != prepared.expirations
            || state.quota != prepared.quota
        {
            return Err(BranchError::InvalidMetadata);
        }
        validate_removals(&state, &prepared)?;
        let main = state
            .entries
            .values()
            .find(|e| e.metadata().kind() == BranchKind::Main)
            .ok_or(BranchError::MissingMain)?;
        let identity = main.metadata().identity().clone();
        let head = main.metadata().head().clone();
        drop(state);
        Ok((
            self.reserve_publication(expected, prepared, cancel)?,
            identity,
            head,
        ))
    }
}
