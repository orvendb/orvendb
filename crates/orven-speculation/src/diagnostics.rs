use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::{ExecutionError, ReferenceError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticStage {
    Fork,
    Mutate,
    Baseline,
    EvaluateShared,
    EvaluateDirect,
    Compare,
    Discard,
}
impl DiagnosticStage {
    fn index(self) -> usize {
        self as usize
    }
}
#[derive(Clone, Copy, Debug)]
pub struct StageTiming {
    pub stage: DiagnosticStage,
    pub elapsed: Duration,
    pub succeeded: bool,
}
pub struct MeasuredOutcome<T, E> {
    pub outcome: Result<T, E>,
    pub timing: Result<StageTiming, ExecutionError>,
}
struct StageState {
    samples: VecDeque<Duration>,
    observations: u64,
    successes: u64,
    failures: u64,
    total_elapsed: Duration,
}
pub struct PerformanceDiagnostics {
    maximum_samples: usize,
    stages: Mutex<[StageState; 7]>,
}
#[derive(Clone, Copy, Debug)]
pub struct LatencySnapshot {
    pub observations: u64,
    pub successes: u64,
    pub failures: u64,
    pub total_elapsed: Duration,
    pub retained_samples: usize,
    pub p50: Option<Duration>,
    pub p95: Option<Duration>,
    pub p99: Option<Duration>,
}
impl PerformanceDiagnostics {
    pub fn new(
        maximum_samples_per_stage: usize,
        maximum_bytes: usize,
    ) -> Result<Self, ReferenceError> {
        if maximum_samples_per_stage == 0
            || maximum_samples_per_stage > 65536
            || maximum_bytes > 16_777_216
        {
            return Err(ReferenceError::Limit);
        }
        let required =
            maximum_samples_per_stage * size_of::<Duration>() * 8 + size_of::<Self>() + 4096;
        if required > maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        let mut stages: [StageState; 7] = std::array::from_fn(|_| StageState {
            samples: VecDeque::new(),
            observations: 0,
            successes: 0,
            failures: 0,
            total_elapsed: Duration::ZERO,
        });
        for stage in &mut stages {
            stage.samples.try_reserve_exact(maximum_samples_per_stage)?;
        }
        let retained = stages
            .iter()
            .map(|stage| stage.samples.capacity() * size_of::<Duration>())
            .sum::<usize>()
            + maximum_samples_per_stage * size_of::<Duration>()
            + size_of::<Self>()
            + 4096;
        if retained > maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        Ok(Self {
            maximum_samples: maximum_samples_per_stage,
            stages: Mutex::new(stages),
        })
    }
    pub fn measure<T, E>(
        &self,
        stage: DiagnosticStage,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> MeasuredOutcome<T, E> {
        let start = Instant::now();
        let outcome = operation();
        let measured = StageTiming {
            stage,
            elapsed: start.elapsed(),
            succeeded: outcome.is_ok(),
        };
        let timing = self.record(measured).map(|()| measured);
        MeasuredOutcome { outcome, timing }
    }
    fn record(&self, timing: StageTiming) -> Result<(), ExecutionError> {
        let mut stages = self.stages.lock().map_err(|_| ExecutionError::Poisoned)?;
        let stage = stages
            .get_mut(timing.stage.index())
            .ok_or(ExecutionError::InvalidLimits)?;
        if stage.samples.len() == self.maximum_samples {
            stage.samples.pop_front();
        }
        stage.samples.push_back(timing.elapsed);
        stage.observations = stage.observations.saturating_add(1);
        if timing.succeeded {
            stage.successes = stage.successes.saturating_add(1);
        } else {
            stage.failures = stage.failures.saturating_add(1);
        }
        stage.total_elapsed = stage.total_elapsed.saturating_add(timing.elapsed);
        Ok(())
    }
    pub fn snapshot(&self, requested: DiagnosticStage) -> Result<LatencySnapshot, ReferenceError> {
        let stages = self.stages.lock().map_err(|_| ExecutionError::Poisoned)?;
        let stage = stages.get(requested.index()).ok_or(ReferenceError::Limit)?;
        let mut samples = Vec::new();
        samples.try_reserve_exact(stage.samples.len())?;
        samples.extend(stage.samples.iter().copied());
        samples.sort_unstable();
        let percentile = |percent: usize| {
            samples
                .get((samples.len() * percent).div_ceil(100).saturating_sub(1))
                .copied()
        };
        Ok(LatencySnapshot {
            observations: stage.observations,
            successes: stage.successes,
            failures: stage.failures,
            total_elapsed: stage.total_elapsed,
            retained_samples: samples.len(),
            p50: percentile(50),
            p95: percentile(95),
            p99: percentile(99),
        })
    }
}
