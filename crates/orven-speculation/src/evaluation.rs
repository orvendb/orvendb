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
    elapsed: std::time::Duration,
    operations: crate::EvaluationOperations,
    baseline_source: Option<crate::BaselineSource>,
    attribution: crate::ResultAttribution,
    value: AggregateValue,
    progress: ScanProgress,
    strategy: EvaluationStrategy,
}
impl CandidateResult {
    pub fn elapsed(&self) -> std::time::Duration {
        self.elapsed
    }
    pub fn verify_against(&self, reference: &Self) -> Result<(), ReferenceError> {
        if reference.strategy != EvaluationStrategy::Direct(DirectReason::ForcedReference)
            || self.attribution.branch() != reference.attribution.branch()
            || self.attribution.root() != reference.attribution.root()
            || !self.attribution.compatible_with(&reference.attribution)
        {
            return Err(ReferenceError::Scope);
        }
        if self.value != reference.value {
            return Err(ReferenceError::ResultMismatch);
        }
        Ok(())
    }
    pub fn operations(&self) -> crate::EvaluationOperations {
        self.operations
    }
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
    fn check_scope(&self, work: &WorkContext) -> Result<(), ReferenceError> {
        if work.descriptor().branch().store_id() != self.baseline.root().store_id()
            || work.descriptor().branch().database() != self.baseline.root().database()
        {
            return Err(ReferenceError::Scope);
        }
        Ok(())
    }
    pub fn evaluate_reference<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
    ) -> Result<CandidateResult, ReferenceError> {
        let started = std::time::Instant::now();
        self.semantics.validate()?;
        self.check_scope(work)?;
        let before = reader.page_read_requests();
        let units = work.consumed_units();
        let (value, progress) = self
            .baseline
            .query()
            .evaluate(reader, work, self.scan_limits)?;
        Ok(CandidateResult {
            elapsed: started.elapsed(),
            operations: crate::EvaluationOperations {
                scan: progress,
                page_read_requests: reader.page_read_requests().saturating_sub(before),
                charged_units: work.consumed_units().saturating_sub(units),
                ..crate::EvaluationOperations::default()
            },
            baseline_source: None,
            attribution: crate::ResultAttribution::capture(
                work,
                self.baseline.query(),
                self.semantics,
            )?,
            value,
            progress,
            strategy: EvaluationStrategy::Direct(DirectReason::ForcedReference),
        })
    }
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
        self.check_scope(work)?;
        let started = std::time::Instant::now();
        let reads = reader.page_read_requests();
        let units = work.consumed_units();
        let mut operations = crate::EvaluationOperations::default();
        if let Some(coverage) = coverage {
            operations.coverage_batches_examined = coverage.examined_batches();
            operations.coverage_entries_examined = coverage.examined_entries();
            work.charge(
                coverage
                    .examined_batches()
                    .saturating_add(coverage.examined_entries()),
            )?;
        }
        let mut result = self.evaluate_inner(reader, work, coverage, policy, &mut operations)?;
        operations.page_read_requests = reader.page_read_requests().saturating_sub(reads);
        operations.charged_units = work.consumed_units().saturating_sub(units);
        operations.scan = result.progress;
        result.operations = operations;
        result.elapsed = started.elapsed();
        Ok(result)
    }
    fn evaluate_inner<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        work: &mut WorkContext,
        coverage: Option<&ChangeCoverage<'_>>,
        policy: crate::DeltaCostPolicy,
        operations: &mut crate::EvaluationOperations,
    ) -> Result<CandidateResult, ReferenceError> {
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
                    let mut compaction = crate::CompactionProgress::default();
                    let compacted = coverage.compact_counted(
                        self.compaction_limits,
                        work.descriptor().cancellation(),
                        &mut compaction,
                    );
                    operations.change_entries_inspected = compaction.entries_inspected;
                    operations.decoded_versions = compaction.decoded_versions;
                    match compacted {
                        Ok(CompactionOutcome::Ready(changes)) => {
                            operations.changed_records = changes.records().len() as u64;
                            operations.contribution_versions = changes
                                .records()
                                .iter()
                                .map(|record| {
                                    u64::from(record.before().is_some())
                                        + u64::from(record.after().is_some())
                                })
                                .sum();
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
                                        elapsed: std::time::Duration::ZERO,
                                        operations: *operations,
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
                                Err(ReferenceError::Scope) if !self.baseline.is_valid() => {
                                    Some(DirectReason::SemanticInvalidated)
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
            elapsed: std::time::Duration::ZERO,
            operations: *operations,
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
