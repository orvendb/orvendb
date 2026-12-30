use std::collections::HashMap;

use orven_core::identifier::{DatabaseId, NamespaceId, StoreId};

use crate::{Backpressure, ExecutionError, WorkDescriptor};

#[derive(Clone, Copy, Debug)]
pub struct ScopeLimits {
    pub maximum_queued: usize,
    pub maximum_running: usize,
}
impl ScopeLimits {
    pub(crate) fn validate(self) -> Result<(), ExecutionError> {
        if self.maximum_queued == 0
            || self.maximum_queued > 65_536
            || self.maximum_running == 0
            || self.maximum_running > 256
        {
            return Err(ExecutionError::InvalidLimits);
        }
        Ok(())
    }
}
#[derive(Clone, Eq, Hash, PartialEq)]
pub(crate) struct BranchWorkKey {
    store: StoreId,
    namespace: NamespaceId,
    database: DatabaseId,
    branch: [u8; 16],
}
impl BranchWorkKey {
    pub(crate) fn new(descriptor: &WorkDescriptor) -> Result<Self, ExecutionError> {
        let branch = descriptor.branch();
        Ok(Self {
            store: branch.store_id().clone(),
            namespace: branch.database().namespace.clone(),
            database: branch.database().database.clone(),
            branch: branch.bytes()?,
        })
    }
}
#[derive(Default)]
struct Counts {
    queued: usize,
    running: usize,
}
#[derive(Default)]
pub(crate) struct Governor {
    branches: HashMap<BranchWorkKey, Counts>,
}
impl Governor {
    pub(crate) fn admit(
        &mut self,
        key: &BranchWorkKey,
        limits: ScopeLimits,
    ) -> Result<(), ExecutionError> {
        if self
            .branches
            .get(key)
            .is_some_and(|counts| counts.queued >= limits.maximum_queued)
        {
            return Err(ExecutionError::Backpressure(Backpressure::BranchQueue));
        }
        self.branches.try_reserve(1).map_err(|error| {
            orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
        })?;
        self.branches.entry(key.clone()).or_default().queued += 1;
        Ok(())
    }
    pub(crate) fn can_run(&self, key: &BranchWorkKey, limits: ScopeLimits) -> bool {
        self.branches
            .get(key)
            .is_some_and(|counts| counts.running < limits.maximum_running)
    }
    pub(crate) fn start(&mut self, key: &BranchWorkKey) -> Result<(), ExecutionError> {
        let counts = self.branches.get_mut(key).ok_or(ExecutionError::Poisoned)?;
        counts.queued = counts
            .queued
            .checked_sub(1)
            .ok_or(ExecutionError::Poisoned)?;
        counts.running += 1;
        Ok(())
    }
    pub(crate) fn release(
        &mut self,
        key: &BranchWorkKey,
        running: bool,
    ) -> Result<(), ExecutionError> {
        let counts = self.branches.get_mut(key).ok_or(ExecutionError::Poisoned)?;
        let count = if running {
            &mut counts.running
        } else {
            &mut counts.queued
        };
        *count = count.checked_sub(1).ok_or(ExecutionError::Poisoned)?;
        if counts.queued == 0 && counts.running == 0 {
            self.branches.remove(key);
        }
        Ok(())
    }
}
