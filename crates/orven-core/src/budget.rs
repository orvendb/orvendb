use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    StorageBytes,
    MemoryBytes,
    ExecutionUnits,
    Branches,
    Transactions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BudgetLimits {
    pub storage_bytes: u64,
    pub memory_bytes: u64,
    pub execution_units: u64,
    pub branches: u64,
    pub transactions: u64,
}

impl BudgetLimits {
    pub const fn limit(self, resource: Resource) -> u64 {
        match resource {
            Resource::StorageBytes => self.storage_bytes,
            Resource::MemoryBytes => self.memory_bytes,
            Resource::ExecutionUnits => self.execution_units,
            Resource::Branches => self.branches,
            Resource::Transactions => self.transactions,
        }
    }
}

#[derive(Debug)]
struct BudgetState {
    limits: BudgetLimits,
    storage_bytes: AtomicU64,
    memory_bytes: AtomicU64,
    execution_units: AtomicU64,
    branches: AtomicU64,
    transactions: AtomicU64,
}

impl BudgetState {
    fn counter(&self, resource: Resource) -> &AtomicU64 {
        match resource {
            Resource::StorageBytes => &self.storage_bytes,
            Resource::MemoryBytes => &self.memory_bytes,
            Resource::ExecutionUnits => &self.execution_units,
            Resource::Branches => &self.branches,
            Resource::Transactions => &self.transactions,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResourceBudget {
    state: Arc<BudgetState>,
}

impl ResourceBudget {
    pub fn new(limits: BudgetLimits) -> Self {
        Self {
            state: Arc::new(BudgetState {
                limits,
                storage_bytes: AtomicU64::new(0),
                memory_bytes: AtomicU64::new(0),
                execution_units: AtomicU64::new(0),
                branches: AtomicU64::new(0),
                transactions: AtomicU64::new(0),
            }),
        }
    }

    pub fn charge(
        &self,
        resource: Resource,
        amount: u64,
    ) -> std::result::Result<(), BudgetExceeded> {
        let limit = self.state.limits.limit(resource);
        self.state
            .counter(resource)
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(amount).filter(|total| *total <= limit)
            })
            .map(|_| ())
            .map_err(|_| BudgetExceeded { resource, limit })
    }

    pub fn consumed(&self, resource: Resource) -> u64 {
        self.state.counter(resource).load(Ordering::Acquire)
    }

    pub fn remaining(&self, resource: Resource) -> u64 {
        self.state
            .limits
            .limit(resource)
            .saturating_sub(self.consumed(resource))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BudgetExceeded {
    pub resource: Resource,
    pub limit: u64,
}

impl fmt::Display for BudgetExceeded {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?} budget exceeded", self.resource)
    }
}

impl StdError for BudgetExceeded {}

impl From<BudgetExceeded> for Error {
    fn from(source: BudgetExceeded) -> Self {
        Self::with_source(ErrorKind::ResourceExhausted, source)
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
