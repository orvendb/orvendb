use crate::decision_storage::{decision_scope, destination_roots};
use crate::{DocumentSnapshot, PendingDecision, Transaction, TransactionError};
use orven_branch::RootRegistry;
use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionReadiness,
    DecisionRecord, DecisionRequirement, DecisionResource, DecisionStaleness, DecisionStatus,
    fresh_decision_revision,
};
use std::sync::Arc;
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn decision_readiness(
        &self,
        record: &DecisionRecord,
        now: Timestamp,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionReadiness, TransactionError> {
        decision_scope(&record.id, self.branch())?;
        let (actor, read) =
            crate::decision_reads::authorize_read(authority, &record.id, DecisionOperation::Read)?;
        record.validate()?;
        if record.status == DecisionStatus::Committed {
            return Ok(DecisionReadiness::AlreadyCommitted);
        }
        if record.retired || record.status.terminal() {
            return Ok(DecisionReadiness::Terminal(record.status));
        }
        if record.request.deadline <= now.unix_micros() {
            return Ok(DecisionReadiness::Expired);
        }
        let roots = orven_catalog::CatalogRoots::load(self.reader, self.root(), cancel)?;
        if destination_roots(&roots)? != record.destination_roots {
            return Ok(DecisionReadiness::Stale(DecisionStaleness::Destination));
        }
        for (ordinal, evidence) in record.request.evidence.iter().enumerate() {
            for resource in evidence.required_reads()? {
                let requirement = DecisionRequirement {
                    operation: DecisionOperation::ReadEvidence,
                    scope: evidence.scope().clone(),
                    decision: Some(record.id.clone()),
                    resource: Some(resource),
                    capability: None,
                };
                if !authority.authorize(&actor, &requirement) {
                    return Err(DecisionError::Denied.into());
                }
            }
            match self.check_decision_evidence(evidence, now, cancel) {
                Ok(()) => {}
                Err(TransactionError::Decision(DecisionError::Stale)) => {
                    return Ok(DecisionReadiness::Stale(DecisionStaleness::Evidence {
                        ordinal: u16::try_from(ordinal).map_err(|_| DecisionError::Limit)?,
                    }));
                }
                Err(error) => return Err(error),
            }
        }
        let proposer = DecisionRequirement {
            operation: DecisionOperation::Create,
            scope: record.id.scope().clone(),
            decision: None,
            resource: Some(DecisionResource::Proposal {
                request: Box::new(record.request.clone()),
            }),
            capability: None,
        };
        if !authority.authorize(&record.proposer, &proposer) {
            return Ok(DecisionReadiness::Stale(DecisionStaleness::Proposer));
        }
        for approval in record.approvals.iter().filter(|a| a.revoked.is_none()) {
            let make = |operation, capability| DecisionRequirement {
                operation,
                scope: record.id.scope().clone(),
                decision: Some(record.id.clone()),
                resource: None,
                capability,
            };
            if !authority.authorize(&approval.actor, &make(DecisionOperation::Approve, None))
                || approval.capabilities.iter().any(|c| {
                    !authority.authorize(
                        &approval.actor,
                        &make(DecisionOperation::RequireCapability, Some(c.clone())),
                    )
                })
            {
                return Ok(DecisionReadiness::Stale(DecisionStaleness::Approval {
                    revision: approval.revision,
                }));
            }
        }
        crate::decision_evidence::evidence_return(authority, &actor, &read)?;
        if !record.request.approvals.satisfied(
            &record.approvals,
            &record.proposer,
            record.request_revision,
        )? {
            return Ok(DecisionReadiness::AwaitingApprovals);
        }
        Ok(DecisionReadiness::Ready)
    }
}
pub struct DecisionInvalidation {
    pub readiness: DecisionReadiness,
    pub pending: Option<PendingDecision>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn invalidate_decision(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, DecisionInvalidation), TransactionError> {
        let check =
            self.decision_write_authority(registry, id, DecisionOperation::Invalidate, authority)?;
        let now = self.decision_now()?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected {
            return Err(DecisionError::Conflict.into());
        }
        let readiness = DocumentSnapshot::new(self.reader, &self.pin)?.decision_readiness(
            &record,
            now,
            check.authority.as_ref(),
            cancel,
        )?;
        let next = match &readiness {
            DecisionReadiness::Expired => Some(DecisionStatus::Expired),
            DecisionReadiness::Stale(_) => Some(DecisionStatus::Stale),
            _ => None,
        };
        let pending = if let Some(status) = next {
            record.status = record.status.transition(status)?;
            record.stale_reason = match &readiness {
                DecisionReadiness::Stale(reason) => Some(reason.clone()),
                _ => None,
            };
            record.revision = fresh_decision_revision()?;
            Some(self.save_decision_record(&record, cancel)?)
        } else {
            None
        };
        self.guard_decision_check(check)?;
        Ok((self, DecisionInvalidation { readiness, pending }))
    }
    pub fn reject_decision(
        mut self,
        registry: &RootRegistry,
        id: &DecisionId,
        expected: [u8; 16],
        reason: &str,
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDecision), TransactionError> {
        let check =
            self.decision_write_authority(registry, id, DecisionOperation::Reject, authority)?;
        let mut record = self
            .read_decision_record(id, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.revision != expected || record.retired {
            return Err(DecisionError::Conflict.into());
        }
        record.status = record.status.transition(DecisionStatus::Rejected)?;
        record.note = Some(reason.into());
        record.revision = fresh_decision_revision()?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.guard_decision_check(check)?;
        Ok((self, pending))
    }
}
