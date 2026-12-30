use crate::{RecoveryLimits, TransactionError};

#[derive(Clone, Copy, Debug)]
pub struct ReclamationBudget {
    pub maximum_scan_slots: u64,
    pub maximum_reclaimed_pages: u64,
    pub maximum_write_bytes: u64,
    pub maximum_memory_bytes: u64,
    pub maximum_marked_pages: usize,
    pub maximum_roots: usize,
    pub maximum_page_reads: u64,
    pub maximum_journal_records: u64,
}
impl Default for ReclamationBudget {
    fn default() -> Self {
        Self {
            maximum_scan_slots: 1024,
            maximum_reclaimed_pages: 64,
            maximum_write_bytes: 4_194_304,
            maximum_memory_bytes: 268_435_456,
            maximum_marked_pages: 65_536,
            maximum_roots: 512,
            maximum_page_reads: 1_048_576,
            maximum_journal_records: 65_536,
        }
    }
}
impl ReclamationBudget {
    pub fn working_set_bound(&self) -> Result<u64, TransactionError> {
        (self.maximum_marked_pages as u64)
            .checked_mul(512)
            .and_then(|bytes| bytes.checked_add((self.maximum_roots as u64).checked_mul(32768)?))
            .and_then(|bytes| bytes.checked_add(self.maximum_journal_records.checked_mul(2048)?))
            .and_then(|bytes| bytes.checked_add(33_554_432))
            .ok_or(TransactionError::Limit)
    }
    pub fn validate(self) -> Result<RecoveryLimits, TransactionError> {
        if self.maximum_scan_slots == 0
            || self.maximum_scan_slots > 65_536
            || self.maximum_reclaimed_pages == 0
            || self.maximum_reclaimed_pages > 65_536
            || self.maximum_write_bytes == 0
            || self.maximum_write_bytes > 1_073_741_824
            || self.maximum_memory_bytes > 1_073_741_824
            || self.maximum_journal_records == 0
            || self.maximum_journal_records > 1_048_576
            || self.working_set_bound()? > self.maximum_memory_bytes
        {
            return Err(TransactionError::Limit);
        }
        let limits = RecoveryLimits {
            maximum_pages: self.maximum_marked_pages,
            maximum_reads: self.maximum_page_reads,
            maximum_roots: self.maximum_roots,
        };
        limits.validate()?;
        Ok(limits)
    }
}
