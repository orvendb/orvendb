use crate::{StateAuthorizer, StateGuardRequest, StateOperation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{
    StateError, StateGuardLimits, StateGuardWork, StateMachineBinding, StateTransition,
};
pub struct StateTransitionExplanation {
    pub binding: StateMachineBinding,
    pub rule: StateTransition,
    pub work: Option<StateGuardWork>,
    pub rejection: Option<StateError>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn explain_state_transition(
        &mut self,
        request: &StateGuardRequest,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<StateTransitionExplanation, TransactionError> {
        self.authorize_state(
            StateOperation::ReadDefinition,
            &request.transition.machine,
            Some(&request.record),
            &mut |r| authority.authorize(r),
        )?;
        let reference = request.record.reference()?;
        let view = self
            .inspect_record_state(reference.collection(), reference.record(), cancel)?
            .ok_or(StateError::Missing)?;
        let rule = view
            .machine
            .definition
            .transition(&request.transition, &view.state.state)?
            .clone();
        let (work, rejection) = match self.evaluate_state_guard(
            request,
            authority,
            StateGuardLimits::default(),
            cancel,
        ) {
            Ok(evaluation) => (Some(evaluation.work), None),
            Err(TransactionError::State(error))
                if error.kind() != orven_core::ErrorKind::Corruption =>
            {
                (None, Some(error))
            }
            Err(error) => return Err(error),
        };
        Ok(StateTransitionExplanation {
            binding: view.state.binding,
            rule,
            work,
            rejection,
        })
    }
}
