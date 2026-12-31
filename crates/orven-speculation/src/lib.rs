mod exact_delta;
pub use exact_delta::ExactDeltaAccumulator;
mod aggregate;
mod attribution;
pub use attribution::ResultAttribution;
mod baseline;
mod baseline_cache;
mod candidates;
pub use baseline_cache::{
    BaselineCache, BaselineCacheLimits, BaselineCacheUsage, CacheAdmission, CacheInvalidation,
};
pub use candidates::PinnedCandidates;
mod identity;
pub use identity::{BaselineIdentity, SemanticScope};
mod query;
pub use baseline::{BaselineObservation, BaselineSnapshot};
pub use query::{AggregateValue, EvaluationQuery};
mod batch;
mod comparison;
mod pruning;
mod ranking;
pub use pruning::{PreparedPruning, PruningRequest, PublishedPruning};
pub use ranking::{NullOrder, RankedCandidates, RankingDirection};
mod completion;
pub use comparison::{ComparisonGroup, ResultComparison};
mod delta_cost;
mod descriptor;
mod diagnostics;
pub use delta_cost::DeltaCostPolicy;
pub use diagnostics::{
    DiagnosticStage, LatencySnapshot, MeasuredOutcome, PerformanceDiagnostics, StageTiming,
};
mod error;
mod filter;
pub use aggregate::{CountAccumulator, DirectResult, direct_count};
mod governor;
mod numeric;
mod pool;
mod queue;
mod reference_error;
mod row;
mod row_codec;
mod scan;
pub use filter::{Comparison, Filter, FilterOp, Truth};
pub use scan::{ScanLimits, ScanProgress, TypedScan};
mod change_history;
mod compaction;
mod contribution;
mod correction;
mod evaluation;
mod explanation;
pub use explanation::{BaselineSource, PlanExplanation};
mod evaluation_batch;
pub use evaluation::{CandidateEvaluator, CandidateResult, EvaluationStrategy};
pub use evaluation_batch::{EvaluationBatch, EvaluationBatchState, EvaluationOutcome};
mod sum;
mod task;
mod telemetry;
mod wide_sum;
pub use batch::{BatchLimits, BatchProgress, WorkItem};
pub use change_history::{
    ChangeCoverage, ChangeHistory, ChangeHistoryLimits, ChangeWindow, CoverageStatus, DirectReason,
    RetentionReport,
};
pub use compaction::{
    CompactedChanges, CompactionLimits, CompactionOutcome, CompactionProgress, RecordChange,
};
mod operations;
mod resources;
mod workload;
pub use contribution::{
    AggregateSpec, ContributionChange, RowContribution, delete_contribution, insert_contribution,
};
pub use contribution::{ContributionIter, RecordContribution, update_contribution};
pub use descriptor::{WorkClass, WorkContext, WorkDescriptor, WorkEstimate};
pub use governor::ScopeLimits;
pub use operations::EvaluationOperations;
pub use reference_error::ReferenceError;
pub use resources::{BranchResourceReport, ResourceInspectionLimits, inspect_branch_resources};
pub use row::ScanRow;
pub use sum::{SumAccumulator, SumValue, direct_sum};
pub use telemetry::{QueueTelemetry, SchedulerSnapshot, ScopeLoad};
pub use workload::{ValidatedWorkload, WorkloadBudget, WorkloadParameters};

pub use completion::WorkHandle;
pub use error::{Backpressure, ExecutionError};
pub use pool::{CpuExecutor, CpuPool, PoolConfig, Shutdown, ShutdownMode, WorkCancellation};
pub use queue::{BoundedQueue, QueueFull};
