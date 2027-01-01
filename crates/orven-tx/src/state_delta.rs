use crate::{CommittedChanges, TransactionError};
use orven_core::cancellation::CancellationToken;
use orven_state::{RecordState, StateError};
pub struct StateChangeEligibility {
    pub compatible: bool,
    pub records: Vec<orven_dependency::DependencyRecord>,
    pub inspected_entries: usize,
}
impl CommittedChanges {
    pub fn state_change_eligibility(
        &self,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<StateChangeEligibility, TransactionError> {
        if !(1..=65536).contains(&maximum) || self.entries().len() > 65536 {
            return Err(StateError::Limit.into());
        }
        let mut compatible = true;
        let mut records = std::collections::BTreeSet::new();
        for entry in self.entries() {
            cancel.check()?;
            if entry.root_key().kind() != orven_catalog::RootKind::Internal
                || !entry.root_key().name().starts_with("sm_")
            {
                continue;
            }
            match entry.root_key().name() {
                "sm_records" => {
                    let bytes = entry.after().ok_or(StateError::Encoding)?;
                    let state = RecordState::decode_in_scope(
                        bytes,
                        crate::dependency_scope(self.identity().branch())?,
                    )?;
                    if crate::lifecycle_storage::record_key(
                        state.record.collection(),
                        state.record.record().as_bytes(),
                    ) != entry.key()
                    {
                        return Err(StateError::Encoding.into());
                    }
                    records.insert(state.record);
                    if records.len() > maximum {
                        return Err(StateError::Limit.into());
                    }
                }
                "sm_audit" | "sm_events" | "sm_sequence" | "sm_requests" => {}
                _ => compatible = false,
            }
        }
        Ok(StateChangeEligibility {
            compatible,
            records: records.into_iter().collect(),
            inspected_entries: self.entries().len(),
        })
    }
}
