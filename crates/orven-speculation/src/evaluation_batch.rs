use std::{collections::VecDeque, sync::Arc};

use orven_branch::BranchIdentity;
use orven_storage::tree::TreeRoot;

use crate::{
    CandidateResult, CpuExecutor, ExecutionError, PinnedCandidates, ReferenceError, WorkContext,
    WorkHandle,
};

pub struct EvaluationOutcome {
    pub branch: BranchIdentity,
    pub root: TreeRoot,
    pub result: Result<Result<CandidateResult, ReferenceError>, ExecutionError>,
}
struct RunningCandidate {
    branch: BranchIdentity,
    root: TreeRoot,
    handle: WorkHandle<Result<CandidateResult, ReferenceError>>,
}
pub struct EvaluationBatch {
    pending: PinnedCandidates,
    running: Vec<RunningCandidate>,
    ready: VecDeque<EvaluationOutcome>,
    maximum_in_flight: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EvaluationBatchState {
    pub pending: usize,
    pub running: usize,
    pub ready: usize,
}
impl EvaluationBatch {
    pub fn new(
        pending: PinnedCandidates,
        maximum_in_flight: usize,
        maximum_bytes: usize,
    ) -> Result<Self, ReferenceError> {
        let required = pending
            .len()
            .saturating_mul(8192)
            .saturating_add(maximum_in_flight.saturating_mul(2_121_728));
        if maximum_in_flight == 0
            || maximum_in_flight > 64
            || maximum_bytes > 1_073_741_824
            || required > maximum_bytes
        {
            return Err(ReferenceError::Limit);
        }
        let mut running = Vec::new();
        running.try_reserve_exact(maximum_in_flight)?;
        let mut ready = VecDeque::new();
        ready.try_reserve_exact(maximum_in_flight)?;
        Ok(Self {
            pending,
            running,
            ready,
            maximum_in_flight,
        })
    }
    pub fn state(&self) -> EvaluationBatchState {
        EvaluationBatchState {
            pending: self.pending.len(),
            running: self.running.len(),
            ready: self.ready.len(),
        }
    }
    pub fn is_finished(&self) -> bool {
        self.pending.is_empty() && self.running.is_empty() && self.ready.is_empty()
    }
    pub fn try_next(&mut self) -> Option<EvaluationOutcome> {
        self.ready.pop_front()
    }
    pub fn advance<F>(
        &mut self,
        executor: &CpuExecutor,
        evaluate: Arc<F>,
    ) -> Result<(), ExecutionError>
    where
        F: Fn(&mut WorkContext) -> Result<CandidateResult, ReferenceError> + Send + Sync + 'static,
    {
        let mut position = 0;
        while position < self.running.len() {
            let running = self
                .running
                .get_mut(position)
                .ok_or(ExecutionError::Poisoned)?;
            let result = match running.handle.try_take() {
                Ok(Some(result)) => Some(Ok(result)),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            };
            if let Some(result) = result {
                let running = self.running.remove(position);
                let result = match result {
                    Ok(Ok(value))
                        if value.attribution().branch() != &running.branch
                            || value.attribution().root() != &running.root =>
                    {
                        Ok(Err(ReferenceError::Scope))
                    }
                    result => result,
                };
                self.ready.push_back(EvaluationOutcome {
                    branch: running.branch,
                    root: running.root,
                    result,
                });
            } else {
                position += 1;
            }
        }
        while self.running.len() + self.ready.len() < self.maximum_in_flight {
            let Some(descriptor) = self.pending.take_next() else {
                break;
            };
            let branch = descriptor.branch().clone();
            let root = descriptor.root().clone();
            let evaluate = evaluate.clone();
            match executor.submit(descriptor, move |work| Ok(evaluate(work))) {
                Ok(handle) => self.running.push(RunningCandidate {
                    branch,
                    root,
                    handle,
                }),
                Err(error) => {
                    self.ready.push_back(EvaluationOutcome {
                        branch,
                        root,
                        result: Err(error),
                    });
                    break;
                }
            }
        }
        Ok(())
    }
    pub fn cancel(&self) -> Result<(), ExecutionError> {
        self.pending.cancel()?;
        for running in &self.running {
            running.handle.cancel()?;
        }
        Ok(())
    }
}
