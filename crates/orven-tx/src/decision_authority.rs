use crate::{Transaction, TransactionError};
use orven_branch::{HeadVersion, RootPin, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{DecisionAuthorizer, DecisionError, DecisionRequirement};
use std::sync::Arc;
pub(crate) struct DecisionCommitCheck {
    pub registry: RootRegistry,
    pub authority: Arc<dyn DecisionAuthorizer>,
    pub actor: String,
    pub requirements: Vec<(String, DecisionRequirement)>,
    pub pins: Vec<RootPin>,
    pub heads: Vec<HeadVersion>,
}
impl DecisionCommitCheck {
    pub(crate) fn recheck(&self) -> Result<(), TransactionError> {
        if self.authority.actor() != Some(self.actor.as_str())
            || self
                .requirements
                .iter()
                .any(|(actor, requirement)| !self.authority.authorize(actor, requirement))
        {
            return Err(DecisionError::Denied.into());
        }
        let cancel = CancellationToken::default();
        for head in &self.heads {
            self.registry.check_head(head, &cancel)?;
        }
        if self.pins.iter().any(|pin| !self.registry.owns_pin(pin)) {
            return Err(DecisionError::Scope.into());
        }
        Ok(())
    }
}
pub(crate) fn current_actor(
    authority: &dyn DecisionAuthorizer,
) -> Result<String, TransactionError> {
    let actor = authority.actor().ok_or(DecisionError::Denied)?;
    orven_decision::check_actor(actor)?;
    Ok(actor.into())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn guard_decision_check(
        &mut self,
        check: DecisionCommitCheck,
    ) -> Result<(), TransactionError> {
        check.recheck()?;
        let bytes = check
            .requirements
            .len()
            .saturating_mul(2048)
            .saturating_add(check.pins.len().saturating_mul(1024))
            .saturating_add(1024);
        if self.lifecycle_commit.decision_checks.len() >= 128
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(DecisionError::Limit.into());
        }
        self.read_bytes = self.read_bytes.saturating_add(bytes);
        self.lifecycle_commit.decision_checks.try_reserve(1)?;
        self.lifecycle_commit.decision_checks.push(check);
        Ok(())
    }
}
