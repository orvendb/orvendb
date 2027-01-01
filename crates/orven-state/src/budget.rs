use crate::StateError;
#[derive(Clone, Copy, Debug)]
pub struct StateGuardLimits {
    pub maximum_clauses: usize,
    pub maximum_dependencies: usize,
    pub maximum_indexed_queries: usize,
    pub maximum_index_entries: usize,
    pub maximum_working_bytes: usize,
    pub maximum_checks: usize,
}
impl Default for StateGuardLimits {
    fn default() -> Self {
        Self {
            maximum_clauses: 64,
            maximum_dependencies: 64,
            maximum_indexed_queries: 64,
            maximum_index_entries: 4096,
            maximum_working_bytes: 16_777_216,
            maximum_checks: 64,
        }
    }
}
impl StateGuardLimits {
    pub fn validate(self) -> Result<(), StateError> {
        if !(1..=64).contains(&self.maximum_clauses)
            || self.maximum_dependencies > 64
            || self.maximum_indexed_queries > 64
            || self.maximum_index_entries > 4096
            || !(1..=16_777_216).contains(&self.maximum_working_bytes)
            || !(1..=64).contains(&self.maximum_checks)
        {
            return Err(StateError::Limit);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StateGuardWork {
    pub clauses: usize,
    pub dependencies: usize,
    pub indexed_queries: usize,
    pub index_entries: usize,
    pub working_bytes: usize,
}
