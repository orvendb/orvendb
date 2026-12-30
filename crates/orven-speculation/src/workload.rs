use orven_branch::{BranchIdentity, RootRegistry};
use orven_core::{cancellation::CancellationToken, clock::ClockContext};

use crate::{EvaluationBatch, PinnedCandidates, ReferenceError, WorkEstimate};

#[derive(Clone, Copy, Debug)]
pub struct WorkloadParameters {
    pub baseline_rows: u64,
    pub retained_candidates: usize,
    pub changed_rows_per_candidate: u64,
    pub concurrent_requests: usize,
    pub repetitions: u32,
    pub encoded_row_bytes: usize,
}
#[derive(Clone, Copy, Debug)]
pub struct WorkloadBudget {
    pub maximum_reference_record_visits: u64,
    pub maximum_mutations: u64,
    pub maximum_logical_input_bytes: u64,
    pub maximum_memory_bytes: usize,
}
impl Default for WorkloadBudget {
    fn default() -> Self {
        Self {
            maximum_reference_record_visits: 100_000_000,
            maximum_mutations: 1_048_576,
            maximum_logical_input_bytes: 1_073_741_824,
            maximum_memory_bytes: 268_435_456,
        }
    }
}
pub struct ValidatedWorkload {
    parameters: WorkloadParameters,
    reference_record_visits: u64,
    mutations: u64,
    logical_input_bytes: u64,
    minimum_memory_bytes: usize,
    per_request_bytes: usize,
    buffer_bytes: usize,
}
impl WorkloadParameters {
    pub fn validate(self, budget: WorkloadBudget) -> Result<ValidatedWorkload, ReferenceError> {
        if self.baseline_rows == 0
            || self.baseline_rows > 1_048_576
            || self.retained_candidates == 0
            || self.retained_candidates > 4096
            || self.changed_rows_per_candidate > self.baseline_rows
            || self
                .baseline_rows
                .saturating_add(self.changed_rows_per_candidate)
                > 1_048_576
            || self.concurrent_requests == 0
            || self.concurrent_requests > 64
            || self.concurrent_requests > self.retained_candidates
            || self.repetitions == 0
            || self.repetitions > 1000
            || self.encoded_row_bytes == 0
            || self.encoded_row_bytes > 1_048_576
            || budget.maximum_memory_bytes == 0
            || budget.maximum_memory_bytes > 1_073_741_824
        {
            return Err(ReferenceError::Limit);
        }
        let candidates = self.retained_candidates as u64;
        let visits = self
            .baseline_rows
            .checked_add(self.changed_rows_per_candidate)
            .and_then(|rows| rows.checked_mul(candidates))
            .and_then(|rows| rows.checked_mul(u64::from(self.repetitions)))
            .filter(|rows| *rows <= budget.maximum_reference_record_visits)
            .ok_or(ReferenceError::Limit)?;
        let mutations = self
            .changed_rows_per_candidate
            .checked_mul(candidates)
            .filter(|rows| *rows <= budget.maximum_mutations)
            .ok_or(ReferenceError::Limit)?;
        let logical_input_bytes = self
            .baseline_rows
            .checked_add(mutations)
            .and_then(|rows| rows.checked_mul(self.encoded_row_bytes as u64))
            .filter(|bytes| *bytes <= budget.maximum_logical_input_bytes)
            .ok_or(ReferenceError::Limit)?;
        let per_request_bytes = (self.encoded_row_bytes * 2 + 65536).max(4_194_304);
        let buffer_bytes = self.retained_candidates * 8192 + self.concurrent_requests * 2_121_728;
        let minimum_memory_bytes = buffer_bytes
            .checked_add(self.concurrent_requests * per_request_bytes)
            .and_then(|bytes| bytes.checked_add(4_194_304))
            .filter(|bytes| *bytes <= budget.maximum_memory_bytes)
            .ok_or(ReferenceError::Limit)?;
        Ok(ValidatedWorkload {
            parameters: self,
            reference_record_visits: visits,
            mutations,
            logical_input_bytes,
            minimum_memory_bytes,
            per_request_bytes,
            buffer_bytes,
        })
    }
}
impl ValidatedWorkload {
    pub fn parameters(&self) -> WorkloadParameters {
        self.parameters
    }
    pub fn reference_record_visits(&self) -> u64 {
        self.reference_record_visits
    }
    pub fn mutations(&self) -> u64 {
        self.mutations
    }
    pub fn logical_input_bytes(&self) -> u64 {
        self.logical_input_bytes
    }
    pub fn minimum_memory_bytes(&self) -> usize {
        self.minimum_memory_bytes
    }
    pub fn capture(
        &self,
        registry: &RootRegistry,
        branches: &[BranchIdentity],
        estimate: WorkEstimate,
        clock: ClockContext,
        cancellation: &CancellationToken,
    ) -> Result<PinnedCandidates, ReferenceError> {
        if branches.len() != self.parameters.retained_candidates
            || estimate.memory_bytes() != self.per_request_bytes as u64
        {
            return Err(ReferenceError::Limit);
        }
        PinnedCandidates::capture(registry, branches, estimate, clock, cancellation)
    }
    pub fn per_request_bytes(&self) -> usize {
        self.per_request_bytes
    }
    pub fn batch(&self, candidates: PinnedCandidates) -> Result<EvaluationBatch, ReferenceError> {
        if candidates.len() != self.parameters.retained_candidates {
            return Err(ReferenceError::Limit);
        }
        EvaluationBatch::new(
            candidates,
            self.parameters.concurrent_requests,
            self.buffer_bytes,
        )
    }
}
