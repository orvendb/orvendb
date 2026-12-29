use crate::durability::DurabilityMode;
use crate::{Error, ErrorKind, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkloadParameters {
    pub seed: u64,
    pub records: u64,
    pub retained_branches: u64,
    pub concurrent_requests: u64,
    pub changed_records_per_branch: u64,
    pub branch_depth: u64,
    pub durability: DurabilityMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkloadLimits {
    pub maximum_records: u64,
    pub maximum_branches: u64,
    pub maximum_concurrency: u64,
    pub maximum_depth: u64,
}

impl WorkloadParameters {
    pub fn validate(self, limits: WorkloadLimits) -> Result<ValidatedWorkload> {
        if self.records == 0
            || self.records > limits.maximum_records
            || self.retained_branches == 0
            || self.retained_branches > limits.maximum_branches
            || self.concurrent_requests == 0
            || self.concurrent_requests > limits.maximum_concurrency
            || self.changed_records_per_branch > self.records
            || self.branch_depth == 0
            || self.branch_depth > limits.maximum_depth
            || self.branch_depth > self.retained_branches
        {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        self.retained_branches
            .checked_mul(self.changed_records_per_branch)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?;
        Ok(ValidatedWorkload(self))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValidatedWorkload(WorkloadParameters);

impl ValidatedWorkload {
    pub const fn parameters(self) -> WorkloadParameters {
        self.0
    }
}
