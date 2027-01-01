use crate::{StateAuthorizer, StateGuardRequest, StateOperation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{StateError, StateMachineBinding, StateValidityEffect};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn authorize_state_effect(
        &self,
        request: &StateGuardRequest,
        binding: &StateMachineBinding,
        effect: StateValidityEffect,
        authority: &dyn StateAuthorizer,
    ) -> Result<(), TransactionError> {
        if effect == StateValidityEffect::Preserve {
            return Ok(());
        }
        let mut requirement = request.requirement(
            self.identity().branch(),
            binding,
            StateOperation::ApplyValidity,
        );
        requirement.validity = Some(effect);
        if !authority.authorize(&requirement) {
            return Err(StateError::Denied.into());
        }
        Ok(())
    }
    pub(crate) fn apply_state_effect(
        &mut self,
        request: &StateGuardRequest,
        effect: StateValidityEffect,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if effect == StateValidityEffect::Preserve {
            return Ok(());
        }
        use orven_lifecycle::{LifecycleState, RecordLifecycle, ValidityInterval};
        let reference = request.record.reference()?;
        let document = self
            .document(
                reference.collection(),
                reference.record(),
                orven_document::ValueLimits::default(),
                cancel,
            )?
            .ok_or(StateError::Missing)?;
        let mut meta = self
            .record_lifecycle(reference.collection(), reference.record(), cancel)?
            .unwrap_or(RecordLifecycle::new(
                document.revision(),
                crate::catalog::catalog_revision()?,
                ValidityInterval::new(None, None)?,
            ));
        meta.state = match effect {
            StateValidityEffect::Suspend => LifecycleState::Suspended,
            StateValidityEffect::Expire => LifecycleState::Expired,
            StateValidityEffect::Archive => LifecycleState::Archived,
            StateValidityEffect::Preserve => return Ok(()),
        };
        meta.reason = Some(format!("state_transition:{}", request.transition.name));
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(
            reference.collection(),
            reference.record(),
            &mut meta,
            cancel,
        )
    }
}
