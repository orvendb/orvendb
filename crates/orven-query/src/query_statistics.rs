#[derive(Clone, Default, Debug, serde::Serialize)]
pub struct QueryStatistics {
    pub source_entries_examined: usize,
    pub filter_input_rows: usize,
    pub filter_output_rows: usize,
    pub sort_input_rows: usize,
    pub returned_rows: usize,
    pub aggregate_groups: usize,
    pub logical_page_read_requests: Option<u64>,
    pub logical_page_bytes_returned: Option<u64>,
    pub physical_io_reads: Option<u64>,
    pub physical_io_bytes: Option<u64>,
    pub elapsed_micros: u128,
    pub encoded_result_bytes: usize,
    pub memory: crate::QueryMemoryUsage,
}
impl crate::QueryOutput {
    pub(crate) fn finish_statistics(
        &mut self,
        start: std::time::Instant,
        pages: Option<(u64, u64)>,
    ) {
        self.statistics.source_entries_examined = self.scanned_records;
        self.statistics.returned_rows = self.rows.len();
        self.statistics.aggregate_groups = self.aggregate.as_ref().map_or(0, |v| match v {
            orven_core::value::DocumentValue::Array(groups) => groups.len(),
            _ => 1,
        });
        self.statistics.logical_page_read_requests = pages.map(|(r, _)| r);
        self.statistics.logical_page_bytes_returned = pages.map(|(_, b)| b);
        self.statistics.elapsed_micros = start.elapsed().as_micros();
        self.statistics.encoded_result_bytes = self.encoded_result_bytes;
        self.statistics.memory = self.memory;
    }
}
