use crate::{DependencyError, DependencyRecord, DependencyTopology};
use orven_core::cancellation::CancellationToken;
use std::collections::{BTreeSet, VecDeque};
impl DependencyTopology {
    pub fn reserve_dependents(
        &self,
        source: &DependencyRecord,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyRecord>, DependencyError> {
        if maximum == 0 || maximum > 4096 {
            return Err(DependencyError::Invalid);
        }
        let mut visited = BTreeSet::from([source.clone()]);
        let mut queue = VecDeque::from([source.clone()]);
        let mut affected = Vec::new();
        while let Some(record) = queue.pop_front() {
            cancel.check().map_err(|_| DependencyError::Cancelled)?;
            if let Some(dependents) = self.outgoing.get(&record) {
                for dependent in dependents {
                    if visited.insert(dependent.clone()) {
                        if affected.len() >= maximum {
                            return Err(DependencyError::FanOut);
                        }
                        affected
                            .try_reserve(1)
                            .map_err(|_| DependencyError::Limit)?;
                        queue.try_reserve(1).map_err(|_| DependencyError::Limit)?;
                        affected.push(dependent.clone());
                        queue.push_back(dependent.clone());
                    }
                }
            }
        }
        Ok(affected)
    }
    pub fn validate_reservations(
        &self,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, DependencyError> {
        let mut largest = 0;
        for source in self.outgoing.keys() {
            largest = largest.max(self.reserve_dependents(source, maximum, cancel)?.len());
        }
        Ok(largest)
    }
}
