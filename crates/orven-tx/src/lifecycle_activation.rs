use crate::{LifecycleRequirement, LifecycleToken, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    EffectiveValidity, LifecycleAction, LifecycleError, LifecycleState, RecordLifecycle,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn expire_lifecycle(
        mut self,
        token: &LifecycleToken,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        let (view, policy) =
            self.checked_lifecycle(token, LifecycleAction::Expire, authorize, cancel)?;
        if view.metadata.state == LifecycleState::Expired {
            return Err(LifecycleError::Expired.into());
        }
        if !matches!(
            view.metadata.state,
            LifecycleState::Enabled | LifecycleState::Pending
        ) {
            return Err(LifecycleError::Disallowed.into());
        }
        if orven_lifecycle::evaluate_validity(
            &view.document,
            Some(&view.metadata),
            policy.as_ref(),
            self.clock(),
        )? != EffectiveValidity::Expired
        {
            return Err(LifecycleError::ConditionFailed.into());
        }
        let mut metadata = view.metadata;
        metadata.state = LifecycleState::Expired;
        metadata.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut metadata, cancel)?;
        Ok((self, metadata))
    }
    pub fn activate_lifecycle(
        mut self,
        token: &LifecycleToken,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        let (view, policy) =
            self.checked_lifecycle(token, LifecycleAction::Activate, authorize, cancel)?;
        if view.metadata.state != LifecycleState::Pending {
            return Err(LifecycleError::Disallowed.into());
        }
        if orven_lifecycle::evaluate_validity(
            &view.document,
            Some(&view.metadata),
            policy.as_ref(),
            self.clock(),
        )? != EffectiveValidity::Active
        {
            return Err(LifecycleError::ConditionFailed.into());
        }
        self.guard_deadline(view.metadata.effective_interval().end());
        let mut metadata = view.metadata;
        metadata.state = LifecycleState::Enabled;
        metadata.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut metadata, cancel)?;
        Ok((self, metadata))
    }
}
