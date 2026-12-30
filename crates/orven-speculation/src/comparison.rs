use crate::{CandidateResult, ReferenceError};

pub struct ComparisonGroup {
    results: Vec<CandidateResult>,
}
impl ComparisonGroup {
    pub fn results(&self) -> &[CandidateResult] {
        &self.results
    }
}
pub struct ResultComparison {
    groups: Vec<ComparisonGroup>,
    memory_bytes: usize,
}
impl ResultComparison {
    pub fn groups(&self) -> &[ComparisonGroup] {
        &self.groups
    }
    pub fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }
    pub fn new(
        results: Vec<CandidateResult>,
        maximum_bytes: usize,
    ) -> Result<Self, ReferenceError> {
        if results.is_empty() || results.len() > 4096 || maximum_bytes > 1_073_741_824 {
            return Err(ReferenceError::Limit);
        }
        let memory_bytes = results.iter().try_fold(
            results
                .capacity()
                .saturating_mul(size_of::<CandidateResult>())
                .saturating_add(results.len().saturating_mul(1024)),
            |used, result| {
                used.checked_add(result.attribution().memory_bytes())
                    .filter(|used| *used <= maximum_bytes)
                    .ok_or(ReferenceError::Limit)
            },
        )?;
        let mut groups: Vec<ComparisonGroup> = Vec::new();
        groups.try_reserve_exact(results.len())?;
        for result in results {
            if let Some(group) = groups.iter_mut().find(|group| {
                group
                    .results
                    .first()
                    .is_some_and(|first| first.attribution().compatible_with(result.attribution()))
            }) {
                if group.results.iter().any(|previous| {
                    previous.attribution().branch() == result.attribution().branch()
                }) {
                    return Err(ReferenceError::Scope);
                }
                group.results.try_reserve_exact(1)?;
                group.results.push(result);
            } else {
                groups.push(ComparisonGroup {
                    results: vec![result],
                });
            }
        }
        Ok(Self {
            groups,
            memory_bytes,
        })
    }
}
