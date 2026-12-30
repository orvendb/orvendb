use std::collections::HashMap;

use orven_core::identifier::{DatabaseId, NamespaceId, StoreId};

use crate::{Backpressure, ExecutionError, ScopeLoad, WorkDescriptor};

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
    pub(crate) fn for_branch(
        branch: &orven_branch::BranchIdentity,
    ) -> Result<Self, ExecutionError> {
        Ok(Self {
            store: branch.store_id().clone(),
            namespace: branch.database().namespace.clone(),
            database: branch.database().database.clone(),
            branch: branch.bytes()?,
        })
    }
    fn database_key(&self) -> DatabaseWorkKey {
        DatabaseWorkKey {
            store: self.store.clone(),
            namespace: self.namespace.clone(),
            database: self.database.clone(),
        }
    }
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
#[derive(Clone, Eq, Hash, PartialEq)]
struct DatabaseWorkKey {
    store: StoreId,
    namespace: NamespaceId,
    database: DatabaseId,
}
#[derive(Default)]
struct Counts {
    queued: usize,
    running: usize,
}
#[derive(Default)]
pub(crate) struct Governor {
    branches: HashMap<BranchWorkKey, Counts>,
    databases: HashMap<DatabaseWorkKey, Counts>,
}
impl Governor {
    pub(crate) fn tracked(&self) -> (usize, usize) {
        (self.branches.len(), self.databases.len())
    }
    pub(crate) fn branch_load(&self, key: &BranchWorkKey) -> ScopeLoad {
        self.branches
            .get(key)
            .map_or(ScopeLoad::default(), |counts| ScopeLoad {
                queued: counts.queued,
                running: counts.running,
            })
    }
    pub(crate) fn database_load(
        &self,
        store: &StoreId,
        database: &orven_core::scope::DatabaseScope,
    ) -> ScopeLoad {
        let key = DatabaseWorkKey {
            store: store.clone(),
            namespace: database.namespace.clone(),
            database: database.database.clone(),
        };
        self.databases
            .get(&key)
            .map_or(ScopeLoad::default(), |counts| ScopeLoad {
                queued: counts.queued,
                running: counts.running,
            })
    }
    pub(crate) fn admit(
        &mut self,
        key: &BranchWorkKey,
        limits: ScopeLimits,
        database_limits: ScopeLimits,
    ) -> Result<(), ExecutionError> {
        if self
            .branches
            .get(key)
            .is_some_and(|counts| counts.queued >= limits.maximum_queued)
        {
            return Err(ExecutionError::Backpressure(Backpressure::BranchQueue));
        }
        let database = key.database_key();
        if self
            .databases
            .get(&database)
            .is_some_and(|counts| counts.queued >= database_limits.maximum_queued)
        {
            return Err(ExecutionError::Backpressure(Backpressure::DatabaseQueue));
        }
        self.branches.try_reserve(1).map_err(|error| {
            orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
        })?;
        self.databases.try_reserve(1).map_err(|error| {
            orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
        })?;
        self.branches.entry(key.clone()).or_default().queued += 1;
        self.databases.entry(database).or_default().queued += 1;
        Ok(())
    }
    pub(crate) fn can_run(
        &self,
        key: &BranchWorkKey,
        limits: ScopeLimits,
        database_limits: ScopeLimits,
    ) -> bool {
        self.branches
            .get(key)
            .is_some_and(|counts| counts.running < limits.maximum_running)
            && self
                .databases
                .get(&key.database_key())
                .is_some_and(|counts| counts.running < database_limits.maximum_running)
    }
    pub(crate) fn start(&mut self, key: &BranchWorkKey) -> Result<(), ExecutionError> {
        let counts = self.branches.get_mut(key).ok_or(ExecutionError::Poisoned)?;
        counts.queued = counts
            .queued
            .checked_sub(1)
            .ok_or(ExecutionError::Poisoned)?;
        counts.running += 1;
        let counts = self
            .databases
            .get_mut(&key.database_key())
            .ok_or(ExecutionError::Poisoned)?;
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
        let database = key.database_key();
        let counts = self
            .databases
            .get_mut(&database)
            .ok_or(ExecutionError::Poisoned)?;
        let count = if running {
            &mut counts.running
        } else {
            &mut counts.queued
        };
        *count = count.checked_sub(1).ok_or(ExecutionError::Poisoned)?;
        if counts.queued == 0 && counts.running == 0 {
            self.databases.remove(&database);
        }
        Ok(())
    }
}
