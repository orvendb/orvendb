use crate::{StateAuthorizer, StateGuardRequest, Transaction, TransactionError};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::DependencyRecord;
use orven_state::{StateError, StateGuardLimits, StateTransitionId};
pub struct StateEligibility {
    pub transition: StateTransitionId,
    pub rejection: Option<StateError>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn inspect_state_eligibility(
        &mut self,
        record: &DependencyRecord,
        authority: &dyn StateAuthorizer,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<StateEligibility>, TransactionError> {
        if !(1..=64).contains(&maximum) {
            return Err(StateError::Limit.into());
        }
        record.validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
        let reference = record.reference()?;
        let view = self
            .inspect_record_state(reference.collection(), reference.record(), cancel)?
            .ok_or(StateError::Missing)?;
        self.authorize_state(
            crate::StateOperation::ReadDefinition,
            &view.state.binding.id,
            Some(record),
            &mut |r| authority.authorize(r),
        )?;
        let rules: Vec<_> = view
            .machine
            .definition
            .transitions
            .iter()
            .filter(|r| r.id.from == view.state.state)
            .map(|r| r.id.clone())
            .collect();
        if rules.len() > maximum {
            return Err(StateError::Limit.into());
        }
        let mut results = Vec::new();
        for transition in rules {
            cancel.check()?;
            let request = StateGuardRequest {
                record: record.clone(),
                transition: transition.clone(),
                expected_document: Revision::from_bytes(view.state.document),
                expected_state: Revision::from_bytes(view.state.revision),
            };
            let rejection = match self.evaluate_state_guard(
                &request,
                authority,
                StateGuardLimits::default(),
                cancel,
            ) {
                Ok(_) => None,
                Err(TransactionError::State(e))
                    if e.kind() != orven_core::ErrorKind::Corruption =>
                {
                    Some(e)
                }
                Err(e) => return Err(e),
            };
            if rejection
                .as_ref()
                .is_some_and(|e| e.kind() == orven_core::ErrorKind::PermissionDenied)
            {
                continue;
            }
            results.push(StateEligibility {
                transition,
                rejection,
            });
        }
        Ok(results)
    }
}
