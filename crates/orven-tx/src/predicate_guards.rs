use crate::{DependencyPredicateObservation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyError, DependencyId, DependencyPolicyVersion, DependencyValue};
pub struct DependencyPredicateEvidence {
    branch: orven_branch::BranchIdentity,
    transaction: orven_core::identifier::TransactionId,
    id: DependencyId,
    policy: DependencyPolicyVersion,
    matched: usize,
}
impl DependencyPredicateEvidence {
    pub fn branch(&self) -> &orven_branch::BranchIdentity {
        &self.branch
    }
    pub fn transaction(&self) -> &orven_core::identifier::TransactionId {
        &self.transaction
    }
    pub fn id(&self) -> &DependencyId {
        &self.id
    }
    pub fn policy(&self) -> &DependencyPolicyVersion {
        &self.policy
    }
    pub fn matched_records(&self) -> usize {
        self.matched
    }
}
fn same_evidence(a: &DependencyPredicateObservation, b: &DependencyPredicateObservation) -> bool {
    a.predicate == b.predicate && a.reason == b.reason && a.records == b.records
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn guard_dependency_predicate(
        &mut self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<DependencyPredicateEvidence, TransactionError> {
        let predicate = self
            .dependency_predicate(id, cancel)?
            .ok_or(DependencyError::Missing)?;
        if self
            .dependency_predicate_policy_version(id, predicate.policy.version(), cancel)?
            .as_ref()
            != Some(&predicate)
        {
            return Err(DependencyError::Policy.into());
        }
        let observed = self.evaluate_dependency_predicate(&predicate, cancel)?;
        if !observed.is_satisfied() {
            return Err(DependencyError::Evidence.into());
        }
        let evidence = DependencyPredicateEvidence {
            branch: self.identity().branch().clone(),
            transaction: self.identity().id().clone(),
            id: id.clone(),
            policy: predicate.policy.clone(),
            matched: observed.records.len(),
        };
        if let Some(existing) = self
            .dependency_predicate_guards
            .iter()
            .find(|o| &o.predicate.definition.id == id)
        {
            if !same_evidence(existing, &observed) {
                return Err(DependencyError::Evidence.into());
            }
            return Ok(evidence);
        }
        let bytes = observed
            .records
            .len()
            .saturating_mul(256)
            .saturating_add(predicate.encode()?.len().saturating_mul(3))
            .saturating_add(1024);
        if self.dependency_predicate_guards.len() >= self.limits.maximum_keys()
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(DependencyError::Limit.into());
        }
        self.dependency_predicate_guards.try_reserve(1)?;
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        self.dependency_predicate_guards.push(observed);
        Ok(evidence)
    }
    pub(crate) fn validate_dependency_predicate_guards(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        for before in std::mem::take(&mut self.dependency_predicate_guards) {
            cancel.check()?;
            let id = &before.predicate.definition.id;
            let current = self
                .dependency_predicate(id, cancel)?
                .ok_or(DependencyError::Evidence)?;
            if current != before.predicate
                || self
                    .dependency_predicate_policy_version(id, current.policy.version(), cancel)?
                    .as_ref()
                    != Some(&current)
            {
                return Err(DependencyError::Policy.into());
            }
            let after = self.evaluate_dependency_predicate(&current, cancel)?;
            if !after.is_satisfied() || !same_evidence(&before, &after) {
                return Err(DependencyError::Evidence.into());
            }
        }
        Ok(())
    }
}
