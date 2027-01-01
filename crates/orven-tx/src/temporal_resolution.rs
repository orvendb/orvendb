use crate::{MergeConflictKind, MergePlan, TemporalError, TransactionError};
use orven_core::Revision;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergeChoice {
    KeepDestination,
    TakeSource,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MergeResolution {
    pub plan: Revision,
    pub conflict: usize,
    pub choice: MergeChoice,
}
impl MergePlan {
    pub fn resolution(
        &self,
        conflict: usize,
        choice: MergeChoice,
    ) -> Result<MergeResolution, TransactionError> {
        let resolution = MergeResolution {
            plan: self.id,
            conflict,
            choice,
        };
        self.check_resolution(&resolution)?;
        Ok(resolution)
    }
    fn check_resolution(&self, resolution: &MergeResolution) -> Result<(), TransactionError> {
        let conflict = self
            .conflicts
            .get(resolution.conflict)
            .ok_or(TemporalError::InvalidResolution)?;
        if resolution.plan != self.id
            || (resolution.choice == MergeChoice::TakeSource
                && !matches!(
                    conflict.kind,
                    MergeConflictKind::Insert
                        | MergeConflictKind::Update
                        | MergeConflictKind::UpdateDelete
                ))
        {
            return Err(TemporalError::InvalidResolution.into());
        }
        Ok(())
    }
    pub fn validate_resolutions(
        &self,
        resolutions: &[MergeResolution],
    ) -> Result<(), TransactionError> {
        if resolutions.len() != self.conflicts.len() {
            return Err(TemporalError::UnresolvedConflicts.into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for resolution in resolutions {
            self.check_resolution(resolution)?;
            if !seen.insert(resolution.conflict) {
                return Err(TemporalError::InvalidResolution.into());
            }
        }
        for record in self.changes.iter().map(|c| &c.record) {
            let mut selected = None;
            for resolution in resolutions {
                let conflict = self
                    .conflicts
                    .get(resolution.conflict)
                    .ok_or(TemporalError::InvalidResolution)?;
                if conflict.record.as_ref() == Some(record) {
                    if selected.is_some_and(|choice| choice != resolution.choice) {
                        return Err(TemporalError::InvalidResolution.into());
                    }
                    selected = Some(resolution.choice);
                }
            }
        }
        Ok(())
    }
}
