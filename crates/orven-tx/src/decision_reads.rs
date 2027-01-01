use crate::decision_authority::current_actor;
use crate::decision_storage::{decision_root, decision_scope};
use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRecord,
    DecisionRequirement, MAXIMUM_DECISION_BYTES,
};
pub(crate) fn authorize_read(
    authority: &dyn DecisionAuthorizer,
    id: &DecisionId,
    operation: DecisionOperation,
) -> Result<(String, DecisionRequirement), TransactionError> {
    let actor = current_actor(authority)?;
    let requirement = DecisionRequirement {
        operation,
        scope: id.scope().clone(),
        decision: Some(id.clone()),
        resource: None,
        capability: None,
    };
    if !authority.authorize(&actor, &requirement) {
        return Err(DecisionError::Denied.into());
    }
    Ok((actor, requirement))
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn decision(
        &self,
        id: &DecisionId,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<Option<DecisionRecord>, TransactionError> {
        decision_scope(id, self.branch())?;
        let (actor, requirement) = authorize_read(authority, id, DecisionOperation::Read)?;
        let value = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &decision_root("records")?,
            &id.storage_key()?,
            MAXIMUM_DECISION_BYTES,
            cancel,
        )?
        .map(|b| DecisionRecord::decode(&b))
        .transpose()?;
        if value.as_ref().is_some_and(|r| r.id != *id) {
            return Err(DecisionError::Encoding.into());
        }
        if authority.actor() != Some(actor.as_str()) || !authority.authorize(&actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn decision(
        &mut self,
        id: &DecisionId,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<Option<DecisionRecord>, TransactionError> {
        decision_scope(id, self.identity().branch())?;
        let (actor, requirement) = authorize_read(authority, id, DecisionOperation::Read)?;
        let value = self.read_decision_record(id, cancel)?;
        if authority.actor() != Some(actor.as_str()) || !authority.authorize(&actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        Ok(value)
    }
}
