use crate::{Transaction, TransactionError};
use orven_branch::{HeadVersion, RootPin, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{DecisionAuthorizer, DecisionError, DecisionRequirement};
use std::sync::Arc;
pub(crate) struct DecisionCommitCheck {
    pub clock: Option<Arc<dyn orven_core::clock::AuthoritativeClock>>,
    pub tracker: Arc<orven_lifecycle::ClockTracker>,
    pub floor: orven_core::clock::Timestamp,
    pub deadline: Option<orven_core::clock::Timestamp>,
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
        if let Some(deadline) = self.deadline {
            let clock = self.clock.as_ref().ok_or(DecisionError::ClockRequired)?;
            let now = self
                .tracker
                .capture(clock.as_ref(), Some(self.floor))?
                .time();
            if now >= deadline {
                return Err(DecisionError::Expired.into());
            }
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
            .iter()
            .try_fold(
                1024usize,
                |total, (_, requirement)| -> Result<usize, TransactionError> {
                    Ok(total.saturating_add(requirement.memory_bytes()?))
                },
            )?
            .saturating_add(check.pins.len().saturating_mul(1024));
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

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn decision_now(&self) -> Result<orven_core::clock::Timestamp, TransactionError> {
        if !matches!(
            self.clock(),
            orven_core::clock::ClockContext::Authoritative(_)
        ) {
            return Err(DecisionError::ClockRequired.into());
        }
        let clock = self
            .lifecycle_commit
            .source
            .as_ref()
            .ok_or(DecisionError::ClockRequired)?;
        Ok(self
            .lifecycle_commit
            .tracker
            .capture(clock.as_ref(), Some(self.clock().effective_time()))?
            .time())
    }
    pub(crate) fn decision_deadline(
        &self,
        check: &mut DecisionCommitCheck,
        deadline: i64,
    ) -> Result<(), TransactionError> {
        let now = self.decision_now()?;
        if now.unix_micros() >= deadline {
            return Err(DecisionError::Expired.into());
        }
        check.floor = now;
        check.clock = self.lifecycle_commit.source.clone();
        check.deadline = Some(orven_core::clock::Timestamp::from_unix_micros(deadline));
        Ok(())
    }
}
