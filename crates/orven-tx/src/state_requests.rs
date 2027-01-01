use crate::{StateAuthorizer, StateGuardRequest, StateOperation, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateError, StateGuardClause, StateRequestReceipt, StateValue};
use std::sync::Arc;
fn request_key(
    branch: &orven_branch::BranchIdentity,
    record: &orven_dependency::DependencyRecord,
    request_id: &str,
) -> Result<Vec<u8>, StateError> {
    if request_id.is_empty()
        || request_id.len() > 64
        || !request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(StateError::Invalid);
    }
    let mut key = branch.id().as_str().as_bytes().to_vec();
    key.push(0);
    key.extend(crate::dependency_storage::index_prefix(record));
    key.extend_from_slice(request_id.as_bytes());
    Ok(key)
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    fn state_request_version(
        &mut self,
        receipt: &StateRequestReceipt,
        cancel: &CancellationToken,
    ) -> Result<orven_state::StateMachineVersion, TransactionError> {
        let version = self
            .state_machine_version(
                &receipt.outcome.binding.id,
                receipt.outcome.binding.policy.version(),
                cancel,
            )?
            .ok_or(StateError::Encoding)?;
        let key = crate::state_audit::audit_key(&receipt.outcome.record, receipt.outcome.revision);
        let bytes = self
            .read_bytes(&crate::state_root("audit")?, &key, 65536, cancel)?
            .ok_or(StateError::Encoding)?;
        let audit = orven_state::StateAudit::decode_in_scope(
            &bytes,
            crate::dependency_scope(self.identity().branch())?,
        )?;
        if version.binding() != receipt.outcome.binding
            || audit.after != receipt.outcome
            || audit.before.document != receipt.expected_document
            || audit.before.revision != receipt.expected_state
            || audit.rule.as_ref() != Some(&receipt.transition)
            || audit.actor != receipt.actor
        {
            return Err(StateError::Encoding.into());
        }
        Ok(version)
    }
    pub fn state_transition_request(
        &mut self,
        record: &orven_dependency::DependencyRecord,
        request_id: &str,
        authority: &dyn StateAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<Option<StateRequestReceipt>, TransactionError> {
        record.validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
        let key = request_key(self.identity().branch(), record, request_id)?;
        let receipt = self
            .read_bytes(&crate::state_root("requests")?, &key, 65536, cancel)?
            .map(|b| StateRequestReceipt::decode(&b))
            .transpose()?;
        if let Some(receipt) = &receipt {
            self.state_request_version(receipt, cancel)?;
            if &receipt.outcome.record != record {
                return Err(StateError::Encoding.into());
            }
            if authority.actor() != Some(receipt.actor.as_str()) {
                return Err(StateError::Denied.into());
            }
            let request = StateGuardRequest {
                record: record.clone(),
                transition: receipt.transition.clone(),
                expected_document: orven_core::Revision::from_bytes(receipt.expected_document),
                expected_state: orven_core::Revision::from_bytes(receipt.expected_state),
            };
            if !authority.authorize(&request.requirement(
                self.identity().branch(),
                &receipt.outcome.binding,
                StateOperation::ExecuteTransition,
            )) {
                return Err(StateError::Denied.into());
            }
        }
        Ok(receipt)
    }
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
        let key = request_key(self.identity().branch(), &request.record, request_id)?;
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
            let machine = self.state_request_version(&receipt, cancel)?;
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
