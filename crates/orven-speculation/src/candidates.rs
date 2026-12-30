use std::collections::VecDeque;

use orven_branch::{BranchIdentity, RootRegistry};
use orven_core::{cancellation::CancellationToken, clock::ClockContext};

use crate::{ExecutionError, ReferenceError, WorkDescriptor, WorkEstimate};

pub struct PinnedCandidates {
    descriptors: VecDeque<WorkDescriptor>,
}
impl PinnedCandidates {
    pub fn capture(
        registry: &RootRegistry,
        branches: &[BranchIdentity],
        estimate: WorkEstimate,
        clock: ClockContext,
        cancellation: &CancellationToken,
    ) -> Result<Self, ReferenceError> {
        if branches.is_empty() || branches.len() > 4096 {
            return Err(ReferenceError::Limit);
        }
        let first = branches.first().ok_or(ReferenceError::Limit)?;
        for (position, branch) in branches.iter().enumerate() {
            cancellation.check()?;
            if branch.store_id() != first.store_id()
                || branch.database() != first.database()
                || branches
                    .iter()
                    .take(position)
                    .any(|previous| previous == branch)
            {
                return Err(ReferenceError::Scope);
            }
        }
        let mut descriptors = VecDeque::new();
        descriptors.try_reserve_exact(branches.len())?;
        for branch in branches {
            descriptors.push_back(WorkDescriptor::for_branch(
                registry,
                branch,
                estimate,
                clock,
                cancellation.clone(),
            )?);
        }
        Ok(Self { descriptors })
    }
    pub fn len(&self) -> usize {
        self.descriptors.len()
    }
    pub fn is_empty(&self) -> bool {
        self.descriptors.is_empty()
    }
    pub fn descriptors(&self) -> impl Iterator<Item = &WorkDescriptor> {
        self.descriptors.iter()
    }
    pub fn take_next(&mut self) -> Option<WorkDescriptor> {
        self.descriptors.pop_front()
    }
    pub fn cancel(&self) -> Result<(), ExecutionError> {
        for descriptor in &self.descriptors {
            descriptor.cancellation().cancel();
        }
        Ok(())
    }
}
