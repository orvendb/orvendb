use std::time::{Duration, Instant};

use orven_branch::{BranchIdentity, BranchKind, RootPin, RootRegistry};
use orven_core::{cancellation::CancellationToken, clock::ClockContext, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use crate::ExecutionError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkClass {
    Production,
    Speculative,
}

#[derive(Clone, Copy, Debug)]
pub struct WorkEstimate {
    execution_units: u64,
    memory_bytes: u64,
    maximum_runtime: Duration,
}
impl WorkEstimate {
    pub fn new(
        execution_units: u64,
        memory_bytes: u64,
        maximum_runtime: Duration,
    ) -> Result<Self, ExecutionError> {
        if execution_units == 0
            || memory_bytes == 0
            || memory_bytes > 1_073_741_824
            || maximum_runtime.is_zero()
            || maximum_runtime > Duration::from_secs(3600)
        {
            return Err(ExecutionError::InvalidLimits);
        }
        Ok(Self {
            execution_units,
            memory_bytes,
            maximum_runtime,
        })
    }
    pub fn execution_units(self) -> u64 {
        self.execution_units
    }
    pub fn memory_bytes(self) -> u64 {
        self.memory_bytes
    }
    pub fn maximum_runtime(self) -> Duration {
        self.maximum_runtime
    }
}
pub struct WorkDescriptor {
    pin: RootPin,
    branch: BranchIdentity,
    class: WorkClass,
    estimate: WorkEstimate,
    clock: ClockContext,
    cancellation: CancellationToken,
}
impl WorkDescriptor {
    pub fn for_branch(
        registry: &RootRegistry,
        branch: &BranchIdentity,
        estimate: WorkEstimate,
        clock: ClockContext,
        cancellation: CancellationToken,
    ) -> Result<Self, ExecutionError> {
        cancellation.check()?;
        let entry = registry.entry(branch)?.ok_or(ExecutionError::Scope)?;
        let class = if entry.metadata().kind() == BranchKind::Main {
            WorkClass::Production
        } else {
            WorkClass::Speculative
        };
        if class == WorkClass::Production && matches!(clock, ClockContext::Simulated(_)) {
            return Err(ExecutionError::Scope);
        }
        let pin = registry.pin_reader(branch, &cancellation)?;
        Self::from_pin(pin, branch.clone(), class, estimate, clock, cancellation)
    }
    pub fn for_snapshot(
        registry: &RootRegistry,
        reference: &SnapshotReference,
        estimate: WorkEstimate,
        clock: ClockContext,
        cancellation: CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let pin = registry.pin_snapshot(reference, &cancellation)?;
        let branch = pin
            .reference()
            .branch()
            .ok_or(ExecutionError::Scope)?
            .clone();
        Self::from_pin(
            pin,
            branch,
            WorkClass::Speculative,
            estimate,
            clock,
            cancellation,
        )
    }
    fn from_pin(
        pin: RootPin,
        branch: BranchIdentity,
        class: WorkClass,
        estimate: WorkEstimate,
        clock: ClockContext,
        cancellation: CancellationToken,
    ) -> Result<Self, ExecutionError> {
        if pin.root().store_id() != branch.store_id()
            || pin.root().database() != branch.database()
            || pin.reference().branch() != Some(&branch)
        {
            return Err(ExecutionError::Scope);
        }
        let cancellation = cancellation.child()?;
        Ok(Self {
            pin,
            branch,
            class,
            estimate,
            clock,
            cancellation,
        })
    }
    pub fn root(&self) -> &TreeRoot {
        self.pin.root()
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        self.pin.reference().catalog_root()
    }
    pub fn snapshot(&self) -> Option<&SnapshotReference> {
        self.pin.reference().snapshot()
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn class(&self) -> WorkClass {
        self.class
    }
    pub fn estimate(&self) -> WorkEstimate {
        self.estimate
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
}
pub struct WorkContext {
    descriptor: WorkDescriptor,
    started: Instant,
    consumed_units: u64,
}
impl WorkContext {
    pub(crate) fn new(descriptor: WorkDescriptor) -> Self {
        Self {
            descriptor,
            started: Instant::now(),
            consumed_units: 0,
        }
    }
    pub fn descriptor(&self) -> &WorkDescriptor {
        &self.descriptor
    }
    pub fn check(&self) -> Result<(), ExecutionError> {
        if self.descriptor.cancellation.is_cancelled() {
            return Err(ExecutionError::Cancelled);
        }
        if self.started.elapsed() >= self.descriptor.estimate.maximum_runtime {
            return Err(ExecutionError::Deadline);
        }
        Ok(())
    }
    pub fn charge(&mut self, units: u64) -> Result<(), ExecutionError> {
        self.check()?;
        self.consumed_units = self
            .consumed_units
            .checked_add(units)
            .filter(|used| *used <= self.descriptor.estimate.execution_units)
            .ok_or(ExecutionError::CostExceeded)?;
        Ok(())
    }
    pub fn consumed_units(&self) -> u64 {
        self.consumed_units
    }
}
