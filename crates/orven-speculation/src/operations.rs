use crate::ScanProgress;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EvaluationOperations {
    pub scan: ScanProgress,
    pub page_read_requests: u64,
    pub coverage_batches_examined: u64,
    pub coverage_entries_examined: u64,
    pub change_entries_inspected: u64,
    pub decoded_versions: u64,
    pub changed_records: u64,
    pub contribution_versions: u64,
    pub charged_units: u64,
}
