use crate::{StateAuthorizer, StateGuardRequest, StateOperation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateGuardClause, StateRequestReceipt, StateValue};
use std::sync::Arc;
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn execute_state_transition_idempotent(
        mut self,
        request: StateGuardRequest,
        request_id: &str,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordState, bool), TransactionError> {
        if request_id.is_empty()
            || request_id.len() > 64
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(StateError::Invalid.into());
        }
        request
            .record
            .validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
        let actor = authority.actor().ok_or(StateError::Denied)?.to_owned();
        let mut key = self.identity().branch().id().as_str().as_bytes().to_vec();
        key.push(0);
        key.extend(crate::dependency_storage::index_prefix(&request.record));
        key.extend_from_slice(request_id.as_bytes());
        if let Some(bytes) =
            self.read_bytes(&crate::state_root("requests")?, &key, 65536, cancel)?
        {
            let receipt = StateRequestReceipt::decode(&bytes)?;
            if receipt.transition != request.transition
                || receipt.expected_document != request.expected_document.to_bytes()
                || receipt.expected_state != request.expected_state.to_bytes()
                || receipt.outcome.record != request.record
            {
                return Err(StateError::Conflict.into());
            }
            if receipt.actor != actor
                || !authority.authorize(&request.requirement(
                    self.identity().branch(),
                    &receipt.outcome.binding,
                    StateOperation::ExecuteTransition,
                ))
            {
                return Err(StateError::Denied.into());
            }
            let machine = self
                .state_machine_version(
                    &receipt.outcome.binding.id,
                    receipt.outcome.binding.policy.version(),
                    cancel,
                )?
                .ok_or(StateError::Encoding)?;
            let rule = machine
                .definition
                .transition(&request.transition, &request.transition.from)?;
            for clause in &rule.guard.all {
                if let StateGuardClause::Capability(capability) = clause {
                    let mut requirement = request.requirement(
                        self.identity().branch(),
                        &receipt.outcome.binding,
                        StateOperation::RequireCapability,
                    );
                    requirement.capability = Some(capability.clone());
                    if !authority.authorize(&requirement) {
                        return Err(StateError::Denied.into());
                    }
                }
            }
            return Ok((self, receipt.outcome, true));
        }
        let expected_document = request.expected_document.to_bytes();
        let expected_state = request.expected_state.to_bytes();
        let transition = request.transition.clone();
        let (mut transaction, outcome) =
            self.execute_state_transition(request, authority, cancel)?;
        let receipt = StateRequestReceipt {
            transition,
            expected_document,
            expected_state,
            actor,
            outcome: outcome.clone(),
        };
        transaction.stage_internal(
            &crate::state_root("requests")?,
            &key,
            Some(&receipt.encode()?),
            cancel,
        )?;
        Ok((transaction, outcome, false))
    }
}
