use crate::decision_storage::snapshot_reference;
use crate::{PendingDecision, Transaction, TransactionError};
use orven_branch::{BranchIdentity, CatalogEdit, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader, scope::SnapshotReference};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRecord,
    fresh_decision_revision,
};
use std::sync::Arc;
pub(crate) struct DecisionPinChange {
    pub owner: BranchIdentity,
    pub decision: String,
    pub reference: SnapshotReference,
    pub retain: bool,
}
impl DecisionPinChange {
    pub(crate) fn apply<R: PageReader + ?Sized>(
        &self,
        edit: &mut CatalogEdit<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if self.retain {
            edit.retain_decision_snapshot(&self.owner, &self.decision, &self.reference, cancel)?;
        } else {
            edit.release_decision_snapshot(&self.owner, &self.decision, &self.reference, cancel)?;
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn stage_decision_pins(
        &mut self,
        record: &DecisionRecord,
        retain: bool,
    ) -> Result<(), TransactionError> {
        let sources = record
            .request
            .source
            .as_ref()
            .map(|s| &s.snapshot)
            .into_iter()
            .chain(record.base.as_ref());
        let mut seen = std::collections::BTreeSet::new();
        for source in sources {
            if !seen.insert(source.snapshot.as_str()) {
                continue;
            }
            if self.decision_pin_changes.len() >= 512
                || self.tracked_bytes().saturating_add(1024) > self.limits.maximum_bytes()
            {
                return Err(DecisionError::Limit.into());
            }
            self.decision_pin_changes.try_reserve(1)?;
            self.decision_pin_changes.push(DecisionPinChange {
                owner: self.identity().branch().clone(),
                decision: record.id.name().into(),
                reference: snapshot_reference(source)?,
                retain,
            });
            self.read_bytes = self.read_bytes.saturating_add(1024);
        }
        Ok(())
    }
    pub fn retire_decision(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDecision), TransactionError> {
        let check =
            self.decision_write_authority(registry, id, DecisionOperation::Retire, authority)?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected || record.retired || !record.status.terminal() {
            return Err(DecisionError::Conflict.into());
        }
        self.stage_decision_pins(&record, false)?;
        record.retired = true;
        record.revision = fresh_decision_revision()?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.guard_decision_check(check)?;
        Ok((self, pending))
    }
}
