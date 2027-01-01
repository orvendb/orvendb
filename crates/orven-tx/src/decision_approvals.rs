use crate::decision_authority::DecisionCommitCheck;
use crate::{PendingDecision, Transaction, TransactionError};
use orven_branch::RootRegistry;
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionApproval, DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation,
    DecisionRequirement, DecisionStatus, fresh_decision_revision,
};
use std::sync::Arc;
pub(crate) fn approval_permissions(
    check: &mut DecisionCommitCheck,
    record: &orven_decision::DecisionRecord,
    approval: &DecisionApproval,
) -> Result<(), TransactionError> {
    for capability in &approval.capabilities {
        let requirement = DecisionRequirement {
            operation: DecisionOperation::RequireCapability,
            scope: record.id.scope().clone(),
            decision: Some(record.id.clone()),
            resource: None,
            capability: Some(capability.clone()),
        };
        if !check.authority.authorize(&approval.actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        check
            .requirements
            .push((approval.actor.clone(), requirement));
    }
    let requirement = DecisionRequirement {
        operation: DecisionOperation::Approve,
        scope: record.id.scope().clone(),
        decision: Some(record.id.clone()),
        resource: None,
        capability: None,
    };
    if !check.authority.authorize(&approval.actor, &requirement) {
        return Err(DecisionError::Denied.into());
    }
    check
        .requirements
        .push((approval.actor.clone(), requirement));
    Ok(())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn approve_decision(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        capabilities: Vec<String>,
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDecision), TransactionError> {
        let mut check =
            self.decision_write_authority(registry, id, DecisionOperation::Approve, authority)?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected
            || record.retired
            || record.status.terminal()
            || record
                .approvals
                .iter()
                .any(|a| a.revoked.is_none() && a.actor == check.actor)
            || record.approvals.len() >= 64
        {
            return Err(DecisionError::Conflict.into());
        }
        self.decision_deadline(&mut check, record.request.deadline)?;
        let approval = DecisionApproval {
            actor: check.actor.clone(),
            capabilities,
            request_revision: record.request_revision,
            revision: fresh_decision_revision()?,
            approved_at: check.floor.unix_micros(),
            revoked: None,
        };
        approval.validate(&record.request.approvals)?;
        if approval.actor == record.proposer
            && record
                .request
                .approvals
                .requirements
                .iter()
                .any(|r| r.exclude_proposer && approval.capabilities.contains(&r.capability))
        {
            return Err(DecisionError::Denied.into());
        }
        approval_permissions(&mut check, &record, &approval)?;
        record.approvals.push(approval);
        let next = if record.request.approvals.satisfied(
            &record.approvals,
            &record.proposer,
            record.request_revision,
        )? {
            DecisionStatus::Approved
        } else {
            DecisionStatus::Pending
        };
        if record.status != next {
            record.status = record.status.transition(next)?;
        }
        record.revision = fresh_decision_revision()?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.guard_decision_check(check)?;
        Ok((self, pending))
    }
}

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn revoke_decision_approval(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        approval_revision: [u8; 16],
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDecision), TransactionError> {
        let mut check =
            self.decision_write_authority(registry, id, DecisionOperation::Revoke, authority)?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected || record.retired || record.status.terminal() {
            return Err(DecisionError::Conflict.into());
        }
        let approval = record
            .approvals
            .iter_mut()
            .find(|a| a.revision == approval_revision && a.revoked.is_none())
            .ok_or(DecisionError::Conflict)?;
        let requirement = DecisionRequirement {
            operation: DecisionOperation::Revoke,
            scope: id.scope().clone(),
            decision: Some(id.clone()),
            resource: Some(orven_decision::DecisionResource::Approval {
                revision: approval_revision,
                actor: approval.actor.clone(),
            }),
            capability: None,
        };
        if !check.authority.authorize(&check.actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        check.requirements.push((check.actor.clone(), requirement));
        approval.revoked = Some(fresh_decision_revision()?);
        let next = if record.request.approvals.satisfied(
            &record.approvals,
            &record.proposer,
            record.request_revision,
        )? {
            DecisionStatus::Approved
        } else {
            DecisionStatus::Pending
        };
        if next != record.status {
            record.status = record.status.transition(next)?;
        }
        record.revision = fresh_decision_revision()?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.guard_decision_check(check)?;
        Ok((self, pending))
    }
}
