use crate::decision_authority::current_actor;
use crate::{DocumentSnapshot, TransactionError};
use orven_core::{
    CollectionId, RecordId, cancellation::CancellationToken, clock::Timestamp, page::PageReader,
};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionEvidence, DecisionOperation, DecisionRequirement,
    DecisionResource,
};
pub(crate) fn evidence_access(
    authority: &dyn DecisionAuthorizer,
    scope: &orven_decision::DecisionScope,
    resource: DecisionResource,
) -> Result<(String, DecisionRequirement), TransactionError> {
    let actor = current_actor(authority)?;
    let requirement = DecisionRequirement {
        operation: DecisionOperation::ReadEvidence,
        scope: scope.clone(),
        decision: None,
        resource: Some(resource),
        capability: None,
    };
    if !authority.authorize(&actor, &requirement) {
        return Err(DecisionError::Denied.into());
    }
    Ok((actor, requirement))
}
pub(crate) fn evidence_return(
    authority: &dyn DecisionAuthorizer,
    actor: &str,
    requirement: &DecisionRequirement,
) -> Result<(), TransactionError> {
    if authority.actor() != Some(actor) || !authority.authorize(actor, requirement) {
        return Err(DecisionError::Denied.into());
    }
    Ok(())
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn capture_decision_revision(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        let scope = crate::dependency_scope(self.branch())?;
        let (actor, requirement) = evidence_access(
            authority,
            &scope,
            DecisionResource::Record {
                collection: collection.as_str().into(),
                record: id.as_str().into(),
            },
        )?;
        let record = self
            .comparison_record(collection, id, cancel)?
            .ok_or(DecisionError::Missing)?;
        let evidence = DecisionEvidence::Revision {
            scope,
            collection: collection.as_str().into(),
            record: id.as_str().into(),
            expected: record.revision().to_bytes(),
            deleted: record.is_deleted(),
        };
        evidence_return(authority, &actor, &requirement)?;
        Ok(evidence)
    }
    pub fn check_decision_evidence(
        &self,
        evidence: &DecisionEvidence,
        now: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        evidence.validate(&crate::dependency_scope(self.branch())?)?;
        match evidence {
            DecisionEvidence::Policy(policy) => {
                let key =
                    orven_catalog::RootKey::new(orven_catalog::RootKind::Internal, &policy.root)?;
                if crate::document_snapshot::snapshot_bytes(
                    self.reader,
                    self.root(),
                    &key,
                    &policy.key,
                    65536,
                    cancel,
                )? != policy.expected
                {
                    return Err(DecisionError::Stale.into());
                }
            }
            DecisionEvidence::Count(indexed) | DecisionEvidence::Range(indexed) => {
                if self.decision_index_records(&indexed.source, now, cancel)? != indexed.records {
                    return Err(DecisionError::Stale.into());
                }
            }
            DecisionEvidence::Budget(budget) => {
                if self.decision_index_records(&budget.constraint.source, now, cancel)?
                    != budget.records
                    || self.decision_budget_values(budget, cancel)? != budget.values
                {
                    return Err(DecisionError::Stale.into());
                }
            }
            DecisionEvidence::Exists {
                collection,
                record,
                present,
                ..
            } => {
                let collection = collection.parse().map_err(|_| DecisionError::Invalid)?;
                let id = record.parse().map_err(|_| DecisionError::Invalid)?;
                let observed = self
                    .comparison_record(&collection, &id, cancel)?
                    .is_some_and(|d| !d.is_deleted());
                if observed != *present {
                    return Err(DecisionError::Stale.into());
                }
            }
            DecisionEvidence::Revision {
                collection,
                record,
                expected,
                deleted,
                ..
            } => {
                let collection = collection.parse().map_err(|_| DecisionError::Invalid)?;
                let id = record.parse().map_err(|_| DecisionError::Invalid)?;
                let observed = self
                    .comparison_record(&collection, &id, cancel)?
                    .ok_or(DecisionError::Stale)?;
                if observed.revision().to_bytes() != *expected || observed.is_deleted() != *deleted
                {
                    return Err(DecisionError::Stale.into());
                }
            }
        }
        Ok(())
    }
}

impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn capture_decision_existence(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        present: bool,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        let scope = crate::dependency_scope(self.branch())?;
        let (actor, requirement) = evidence_access(
            authority,
            &scope,
            DecisionResource::Record {
                collection: collection.as_str().into(),
                record: id.as_str().into(),
            },
        )?;
        let observed = self
            .comparison_record(collection, id, cancel)?
            .is_some_and(|d| !d.is_deleted());
        if observed != present {
            return Err(DecisionError::Stale.into());
        }
        evidence_return(authority, &actor, &requirement)?;
        Ok(DecisionEvidence::Exists {
            scope,
            collection: collection.as_str().into(),
            record: id.as_str().into(),
            present,
        })
    }
}
