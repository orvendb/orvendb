use crate::{CommittedChanges, TransactionError};
use orven_core::cancellation::CancellationToken;
use orven_dependency::{DependencyError, DependencyRecord, DependencyState};
use std::collections::BTreeSet;
pub struct DependencyDerivedDelta {
    pub records: Vec<DependencyRecord>,
    pub inspected_entries: usize,
    pub complete: bool,
}
impl CommittedChanges {
    pub fn dependency_derived_delta(
        &self,
        maximum_records: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyDerivedDelta, TransactionError> {
        if maximum_records == 0 || maximum_records > 65536 || self.entries().len() > 65536 {
            return Err(DependencyError::Limit.into());
        }
        let scope = crate::dependency_scope(self.identity().branch())?;
        let mut records = BTreeSet::new();
        let mut complete = true;
        for entry in self.entries() {
            cancel.check()?;
            if entry.root_key().kind() != orven_catalog::RootKind::Internal
                || !entry.root_key().name().starts_with("dp_")
            {
                continue;
            }
            match entry.root_key().name() {
                "dp_states" => {
                    let before = match entry.before() {
                        Some(orven_storage::tree::LeafValue::Inline(bytes)) => {
                            Some(DependencyState::decode_in_scope(bytes, scope.clone())?)
                        }
                        Some(_) => return Err(DependencyError::Limit.into()),
                        None => None,
                    };
                    let after = entry
                        .after()
                        .map(|b| DependencyState::decode_in_scope(b, scope.clone()))
                        .transpose()?;
                    let record = after
                        .as_ref()
                        .or(before.as_ref())
                        .ok_or(DependencyError::Encoding)?
                        .record
                        .clone();
                    if before.as_ref().is_some_and(|s| s.record != record)
                        || crate::dependency_state::state_key(&record) != entry.key()
                    {
                        return Err(DependencyError::Encoding.into());
                    }
                    records.insert(record);
                    if records.len() > maximum_records {
                        return Err(DependencyError::Limit.into());
                    }
                }
                "dp_events" | "dp_sequence" => {}
                _ => complete = false,
            }
        }
        Ok(DependencyDerivedDelta {
            records: records.into_iter().collect(),
            inspected_entries: self.entries().len(),
            complete,
        })
    }
}
