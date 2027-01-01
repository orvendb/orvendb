use crate::{DependencyError, DependencyRecord, DependencyTopology, DependencyValue};
use orven_core::cancellation::CancellationToken;
use std::collections::{BTreeSet, VecDeque};
pub struct DependencyWalk {
    pub records: Vec<DependencyRecord>,
    pub visited_records: usize,
    pub examined_links: usize,
}
impl DependencyTopology {
    pub fn reserve_union(
        &self,
        sources: &[DependencyRecord],
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyWalk, DependencyError> {
        cancel.check().map_err(|_| DependencyError::Cancelled)?;
        if maximum == 0 || maximum > 4096 || sources.len() > 4096 {
            return Err(DependencyError::Invalid);
        }
        let scope = self
            .outgoing
            .keys()
            .next()
            .map(|r| r.scope())
            .or_else(|| sources.first().map(|r| r.scope()));
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut affected = BTreeSet::new();
        let mut examined_links = 0usize;
        for source in sources {
            source.validate()?;
            if Some(source.scope()) != scope {
                return Err(DependencyError::Scope);
            }
            if visited.insert(source.clone()) {
                queue.try_reserve(1).map_err(|_| DependencyError::Limit)?;
                queue.push_back(source.clone());
            }
        }
        while let Some(record) = queue.pop_front() {
            cancel.check().map_err(|_| DependencyError::Cancelled)?;
            if let Some(dependents) = self.outgoing.get(&record) {
                for dependent in dependents {
                    examined_links = examined_links
                        .checked_add(1)
                        .ok_or(DependencyError::Limit)?;
                    affected.insert(dependent.clone());
                    if affected.len() > maximum {
                        return Err(DependencyError::FanOut);
                    }
                    if visited.insert(dependent.clone()) {
                        queue.try_reserve(1).map_err(|_| DependencyError::Limit)?;
                        queue.push_back(dependent.clone());
                    }
                }
            }
        }
        Ok(DependencyWalk {
            records: affected.into_iter().collect(),
            visited_records: visited.len(),
            examined_links,
        })
    }
    pub fn reserve_dependents(
        &self,
        source: &DependencyRecord,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyRecord>, DependencyError> {
        Ok(self
            .reserve_union(std::slice::from_ref(source), maximum, cancel)?
            .records)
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
