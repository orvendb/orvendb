use crate::{ReferenceError, ScanProgress};

#[derive(Clone, Copy, Debug)]
pub struct DeltaCostPolicy {
    pub maximum_change_basis_points: u16,
    pub maximum_delta_records: u64,
    pub delta_record_weight: u32,
}
impl Default for DeltaCostPolicy {
    fn default() -> Self {
        Self {
            maximum_change_basis_points: 2500,
            maximum_delta_records: 65536,
            delta_record_weight: 3,
        }
    }
}
impl DeltaCostPolicy {
    pub fn validate(self) -> Result<(), ReferenceError> {
        if self.maximum_change_basis_points > 10000
            || self.maximum_delta_records == 0
            || self.maximum_delta_records > 65536
            || self.delta_record_weight == 0
            || self.delta_record_weight > 1024
        {
            return Err(ReferenceError::Limit);
        }
        Ok(())
    }
    pub fn prefers_delta(
        self,
        baseline: ScanProgress,
        changes: u64,
    ) -> Result<bool, ReferenceError> {
        self.validate()?;
        if changes == 0 {
            return Ok(true);
        }
        let ratio_ok = u128::from(changes) * 10000
            <= u128::from(baseline.rows) * u128::from(self.maximum_change_basis_points);
        let delta = u128::from(changes) * u128::from(self.delta_record_weight);
        let direct = u128::from(baseline.rows) + u128::from(baseline.page_reads) * 4;
        Ok(changes <= self.maximum_delta_records && ratio_ok && delta < direct)
    }
}
