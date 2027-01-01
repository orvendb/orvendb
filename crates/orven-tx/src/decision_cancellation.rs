use crate::decision_authority::{DecisionCommitCheck, current_actor};
use crate::decision_storage::ensure_production;
use crate::{PendingDecision, Transaction, TransactionError};
use orven_branch::RootRegistry;
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRequirement,
    DecisionStatus, fresh_decision_revision,
};
use std::sync::Arc;
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn decision_write_authority(
        &self,
        registry: &RootRegistry,
        id: &DecisionId,
        operation: DecisionOperation,
        authority: Arc<dyn DecisionAuthorizer>,
    ) -> Result<DecisionCommitCheck, TransactionError> {
        ensure_production(self, registry)?;
        crate::decision_storage::decision_scope(id, self.identity().branch())?;
        let actor = current_actor(authority.as_ref())?;
        let mut requirements = Vec::new();
        for operation in [DecisionOperation::Read, operation] {
            let request = DecisionRequirement {
                operation,
                scope: id.scope().clone(),
                decision: Some(id.clone()),
                resource: None,
                capability: None,
            };
            if !authority.authorize(&actor, &request) {
                return Err(DecisionError::Denied.into());
            }
            requirements.push((actor.clone(), request));
        }
        Ok(DecisionCommitCheck {
            clock: self.lifecycle_commit.source.clone(),
            tracker: self.lifecycle_commit.tracker.clone(),
            floor: self.clock().effective_time(),
            deadline: None,
            registry: registry.clone(),
            authority,
            actor,
            requirements,
            pins: Vec::new(),
            heads: Vec::new(),
        })
    }
    pub fn cancel_decision(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDecision), TransactionError> {
        let check =
            self.decision_write_authority(registry, id, DecisionOperation::Cancel, authority)?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected || record.retired {
            return Err(DecisionError::Conflict.into());
        }
        record.status = record.status.transition(DecisionStatus::Cancelled)?;
        record.revision = fresh_decision_revision()?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.guard_decision_check(check)?;
        Ok((self, pending))
    }
}
