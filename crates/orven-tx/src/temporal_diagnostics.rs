use crate::{MergeConflictKind, MergePlan, ThreeWayKind};
use orven_core::Revision;
pub struct MergeConflictCount {
    pub kind: MergeConflictKind,
    pub count: usize,
}
pub struct ReconciliationDiagnostics {
    pub plan: Revision,
    pub base_revision: Option<Revision>,
    pub source_revision: Revision,
    pub destination_revision: Revision,
    pub source_changed_records: usize,
    pub source_only_records: usize,
    pub diverged_records: usize,
    pub identical_records: usize,
    pub examined_keys: usize,
    pub compared_value_bytes: usize,
    pub internal_page_reads: u64,
    pub shared_subtrees: u64,
    pub conflicts: Vec<MergeConflictCount>,
}
impl MergePlan {
    pub fn diagnostics(&self) -> ReconciliationDiagnostics {
        let mut counts = std::collections::BTreeMap::new();
        for conflict in &self.conflicts {
            *counts.entry(conflict.kind).or_insert(0usize) += 1;
        }
        ReconciliationDiagnostics {
            plan: self.id,
            base_revision: self.base.reference().snapshot().map(|s| s.revision),
            source_revision: self.source_head.head().revision(),
            destination_revision: self.destination_head.head().revision(),
            source_changed_records: self.changes.len(),
            source_only_records: self
                .changes
                .iter()
                .filter(|c| c.kind == ThreeWayKind::SourceOnly)
                .count(),
            diverged_records: self
                .changes
                .iter()
                .filter(|c| c.kind == ThreeWayKind::Diverged)
                .count(),
            identical_records: self
                .changes
                .iter()
                .filter(|c| c.kind == ThreeWayKind::Identical)
                .count(),
            examined_keys: self.examined_keys,
            compared_value_bytes: self.compared_value_bytes,
            internal_page_reads: self.internal_page_reads,
            shared_subtrees: self.shared_subtrees,
            conflicts: counts
                .into_iter()
                .map(|(kind, count)| MergeConflictCount { kind, count })
                .collect(),
        }
    }
}
