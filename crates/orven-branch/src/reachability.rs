use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;

use crate::{BranchError, CatalogBarrier, RootPinKind, RootReference, RootRegistry};

pub struct ReachabilityEpoch {
    barrier: CatalogBarrier,
    references: Vec<RootReference>,
    number: u64,
}
impl ReachabilityEpoch {
    pub fn root(&self) -> &TreeRoot {
        self.barrier.root()
    }
    pub fn references(&self) -> &[RootReference] {
        &self.references
    }
    pub fn number(&self) -> u64 {
        self.number
    }
    pub fn is_current(&self) -> Result<bool, BranchError> {
        let state = self.barrier.registry.lock()?;
        Ok(state.maintenance
            && state.epoch == self.number
            && state.root.same_version(self.root())
            && !state.read_only
            && !state.closed)
    }
}
impl RootRegistry {
    pub fn reachability_epoch(
        &self,
        maximum_references: usize,
        cancel: &CancellationToken,
    ) -> Result<ReachabilityEpoch, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.read_only {
            return Err(BranchError::ReadOnly);
        }
        if state.maintenance
            || state.publication.is_some()
            || !state.writers.is_empty()
            || state
                .pins
                .values()
                .any(|pin| pin.kind() == RootPinKind::Transaction)
        {
            return Err(BranchError::PublicationBusy);
        }
        let number = state.epoch;
        let root = state.root.clone();
        state.maintenance = true;
        let barrier = CatalogBarrier {
            registry: self.clone(),
            root,
        };
        drop(state);
        let references = self.references(barrier.root().database(), maximum_references, cancel)?;
        Ok(ReachabilityEpoch {
            barrier,
            references,
            number,
        })
    }
}
