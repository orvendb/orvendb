use orven_core::scope::SnapshotReference;
use orven_storage::tree::TreeRoot;

use crate::{DirectReason, EvaluationStrategy, ResultAttribution, ScanProgress};

pub struct BaselineSource {
    pub snapshot: SnapshotReference,
    pub root: TreeRoot,
    pub original_scan: ScanProgress,
}
pub struct PlanExplanation<'a> {
    pub strategy: EvaluationStrategy,
    pub baseline: Option<&'a BaselineSource>,
    pub target: &'a ResultAttribution,
    pub reason: &'static str,
}
impl DirectReason {
    pub fn description(self) -> &'static str {
        match self {
            Self::ForcedReference => "ordinary evaluation was explicitly requested for comparison",
            Self::DeltaCost => "estimated change work exceeds the direct scan threshold",
            Self::SemanticInvalidated => "baseline semantic context was invalidated",
            Self::IncompatibleScope => "snapshot, query scope or clock is incompatible",
            Self::MissingBaseline => "compatible baseline has not been evaluated",
            Self::DeltaBudget => "delta exceeds the available resource budget",
            Self::InvalidChangeChain => "record changes do not form an exact chain",
            Self::MissingHistory => "complete change history is unavailable",
            Self::RetentionGap => "required change history has been evicted",
            Self::UnmaterializedBefore => "original values are unavailable",
            Self::MetadataChanged => "metadata changes require ordinary evaluation",
            Self::UnusableRows => "changed rows cannot be evaluated incrementally",
        }
    }
}
