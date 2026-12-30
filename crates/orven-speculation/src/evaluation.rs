use orven_core::page::PageReader;
use orven_storage::tree::TreeReader;

use crate::{
    AggregateSpec, AggregateValue, BaselineSnapshot, ChangeCoverage, CompactionLimits,
    CompactionOutcome, DirectReason, ReferenceError, ScanLimits, ScanProgress, SemanticScope,
    WorkContext,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EvaluationStrategy {
    Shared,
    Direct(DirectReason),
}
pub struct CandidateResult {
    baseline_source: Option<crate::BaselineSource>,
    attribution: crate::ResultAttribution,
    value: AggregateValue,
    progress: ScanProgress,
    strategy: EvaluationStrategy,
}
impl CandidateResult {
    pub fn explain(&self) -> crate::PlanExplanation<'_> {
        crate::PlanExplanation {
            strategy: self.strategy,
            baseline: self.baseline_source.as_ref(),
            target: &self.attribution,
            reason: match self.strategy {
                EvaluationStrategy::Shared => {
                    "complete compatible changes correct one pinned baseline"
                }
                EvaluationStrategy::Direct(reason) => reason.description(),
            },
        }
    }
    pub fn attribution(&self) -> &crate::ResultAttribution {
        &self.attribution
    }
    pub fn value(&self) -> AggregateValue {
        self.value
    }
    pub fn progress(&self) -> ScanProgress {
        self.progress
    }
    pub fn strategy(&self) -> EvaluationStrategy {
        self.strategy
    }
}
pub struct CandidateEvaluator<'a> {
    pub baseline: &'a BaselineSnapshot,
    pub semantics: SemanticScope,
    pub scan_limits: ScanLimits,
    pub compaction_limits: CompactionLimits,
}
impl CandidateEvaluator<'_> {
    pub fn evaluate<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        coverage: Option<&ChangeCoverage<'_>>,
    ) -> Result<CandidateResult, ReferenceError> {
        self.evaluate_with_policy(reader, work, coverage, crate::DeltaCostPolicy::default())
    }
    pub fn evaluate_with_policy<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        coverage: Option<&ChangeCoverage<'_>>,
        policy: crate::DeltaCostPolicy,
    ) -> Result<CandidateResult, ReferenceError> {
        policy.validate()?;
        self.semantics.validate()?;
        self.scan_limits.validate()?;
        work.check()?;
        let reason = if !self.baseline.is_valid() {
            Some(DirectReason::SemanticInvalidated)
        } else if self.semantics != self.baseline.identity().semantics()
            || work.descriptor().clock() != self.baseline.clock()
            || work.descriptor().branch().store_id() != self.baseline.root().store_id()
            || work.descriptor().branch().database() != self.baseline.root().database()
        {
            Some(DirectReason::IncompatibleScope)
        } else if self.baseline.observed()?.is_none() {
            Some(DirectReason::MissingBaseline)
        } else if let Some(coverage) = coverage {
            if coverage.window().branch() != work.descriptor().branch()
                || coverage.window().after_head().root() != work.descriptor().root()
                || coverage.window().before_head().root() != self.baseline.root()
                || coverage.collection() != self.baseline.query().collection()
            {
                Some(DirectReason::IncompatibleScope)
            } else if self.compaction_limits.maximum_bytes as u64
                > work.descriptor().estimate().memory_bytes()
            {
                Some(DirectReason::DeltaBudget)
            } else {
                let units = coverage.batches().iter().try_fold(0u64, |units, batch| {
                    units
                        .checked_add(batch.entries().len() as u64)
                        .ok_or(ReferenceError::Limit)
                })?;
                if !policy.prefers_delta(
                    self.baseline
                        .observed()?
                        .ok_or(ReferenceError::Scope)?
                        .progress,
                    units,
                )? {
                    Some(DirectReason::DeltaCost)
                } else {
                    work.charge(units)?;
                    match coverage.compact(self.compaction_limits, work.descriptor().cancellation())
                    {
                        Ok(CompactionOutcome::Ready(changes)) => {
                            let value = match self.baseline.query().aggregate() {
                                AggregateSpec::Count => self
                                    .baseline
                                    .correct_count(&changes, work)
                                    .map(AggregateValue::Count),
                                AggregateSpec::Sum { .. } => self
                                    .baseline
                                    .correct_sum(&changes, work)
                                    .map(AggregateValue::Sum),
                            };
                            match value {
                                Ok(value) => {
                                    return Ok(CandidateResult {
                                        baseline_source: Some(crate::BaselineSource {
                                            snapshot: self.baseline.snapshot().clone(),
                                            root: self.baseline.root().clone(),
                                            original_scan: self
                                                .baseline
                                                .observed()?
                                                .ok_or(ReferenceError::Scope)?
                                                .progress,
                                        }),
                                        attribution: crate::ResultAttribution::capture(
                                            work,
                                            self.baseline.query(),
                                            self.semantics,
                                        )?,
                                        value,
                                        progress: ScanProgress::default(),
                                        strategy: EvaluationStrategy::Shared,
                                    });
                                }
                                Err(ReferenceError::ChangeChain) => {
                                    Some(DirectReason::InvalidChangeChain)
                                }
                                Err(error) => return Err(error),
                            }
                        }
                        Ok(CompactionOutcome::DirectRequired(reason)) => Some(reason),
                        Err(ReferenceError::Limit | ReferenceError::Allocation(_)) => {
                            Some(DirectReason::DeltaBudget)
                        }
                        Err(ReferenceError::ChangeChain) => Some(DirectReason::InvalidChangeChain),
                        Err(error) => return Err(error),
                    }
                }
            }
        } else {
            Some(DirectReason::MissingHistory)
        };
        let (value, progress) = self
            .baseline
            .query()
            .evaluate(reader, work, self.scan_limits)?;
        Ok(CandidateResult {
            baseline_source: None,
            attribution: crate::ResultAttribution::capture(
                work,
                self.baseline.query(),
                self.semantics,
            )?,
            value,
            progress,
            strategy: EvaluationStrategy::Direct(reason.ok_or(ReferenceError::ChangeChain)?),
        })
    }
}
