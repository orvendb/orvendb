use std::sync::{Arc, Mutex};

use orven_core::{cancellation::CancellationToken, scope::DatabaseScope};

use super::{BranchError, RootRegistry, registry::RegistryState};

pub struct CapacityReservation {
    pub(crate) state: Arc<Mutex<RegistryState>>,
    pub(crate) id: Option<u64>,
    pub(crate) amount: u64,
}
impl CapacityReservation {
    pub fn capacity(&self) -> u64 {
        if self.id.is_some() { self.amount } else { 0 }
    }
}
impl Drop for CapacityReservation {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            match self.state.lock() {
                Ok(mut state) => {
                    state.reservations.remove(&id);
                }
                Err(poisoned) => {
                    poisoned.into_inner().fail_closed = true;
                }
            }
        }
    }
}
impl RootRegistry {
    pub fn reserve_capacity(
        &self,
        database: &DatabaseScope,
        amount: u64,
        cancel: &CancellationToken,
    ) -> Result<CapacityReservation, BranchError> {
        cancel.check()?;
        if amount == 0 || amount > 65536 {
            return Err(BranchError::InvalidLimit);
        }
        let mut state = self.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        cancel.check()?;
        if database != state.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let reserved: u64 = state.reservations.values().sum();
        let maximum = state
            .quota
            .map_or(65536, |quota| quota.maximum_retained_branches());
        if (state.entries.len() as u64)
            .checked_add(reserved)
            .and_then(|count| count.checked_add(amount))
            .is_none_or(|count| count > maximum)
        {
            return Err(BranchError::QuotaExceeded);
        }
        let id = state
            .next_reservation
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        state.reservations.try_reserve(1)?;
        state.reservations.insert(id, amount);
        state.next_reservation = id;
        Ok(CapacityReservation {
            state: self.state.clone(),
            id: Some(id),
            amount,
        })
    }
}
