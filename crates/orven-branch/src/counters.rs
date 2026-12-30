use orven_core::{cancellation::CancellationToken, scope::DatabaseScope};

use super::{BranchError, BranchState, RootPinKind, RootRegistry};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BranchCounters {
    pub retained_descriptors: u64,
    pub active_descriptors: u64,
    pub sealed_descriptors: u64,
    pub retired_descriptors: u64,
    pub reader_handles: u64,
    pub transaction_handles: u64,
    pub snapshot_handles: u64,
    pub reserved_capacity: u64,
}
impl RootRegistry {
    pub fn counters(
        &self,
        database: &DatabaseScope,
        cancel: &CancellationToken,
    ) -> Result<BranchCounters, BranchError> {
        cancel.check()?;
        let state = self.lock()?;
        if database != state.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let mut counters = BranchCounters {
            retained_descriptors: state.entries.len() as u64,
            reserved_capacity: state.reservations.values().sum(),
            ..BranchCounters::default()
        };
        for entry in state.entries.values() {
            match entry.metadata().state() {
                BranchState::Active => counters.active_descriptors += 1,
                BranchState::Sealed => counters.sealed_descriptors += 1,
                BranchState::DeletionPending | BranchState::Deleted => {
                    counters.retired_descriptors += 1
                }
                _ => (),
            }
        }
        for pin in state.pins.values() {
            match pin.kind() {
                RootPinKind::Reader => counters.reader_handles += 1,
                RootPinKind::Transaction => counters.transaction_handles += 1,
                RootPinKind::NamedSnapshot => counters.snapshot_handles += 1,
                _ => (),
            }
        }
        Ok(counters)
    }
}
