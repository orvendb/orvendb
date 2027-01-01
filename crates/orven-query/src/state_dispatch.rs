use crate::{
    BoundScript, ErrorCode, ExecutionError, ParsedOperation as P, PinnedCatalog,
    StagedDocumentChange, execution_error::failure,
};
use orven_core::{RecordId, Revision, cancellation::CancellationToken, page::PageReader};
use orven_tx::{StateAuthorizer, StateGuardRequest, Transaction};
use std::sync::Arc;
impl BoundScript<'_, '_> {
    pub fn stage_state_transition<'r, 's, R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'r, 's, R>,
        mut tx: Transaction<'r, 's, R>,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Transaction<'r, 's, R>, StagedDocumentChange), ExecutionError> {
        catalog.check(self, catalog.statement())?;
        catalog.selection().require_writable()?;
        catalog.check_transaction(&tx)?;
        let statement = self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let P::StateTransition(call) = statement.parsed() else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        let collection = catalog
            .collection()
            .ok_or(orven_catalog::CatalogError::Missing)?
            .id();
        let id: RecordId = self
            .string(call.id)?
            .parse()
            .map_err(|_| self.bad(call.id))?;
        let view = tx
            .inspect_record_state(collection, &id, cancel)?
            .ok_or(orven_tx::state::StateError::Missing)?;
        let action = self.string(call.action)?;
        let prior = call
            .request_id
            .map(|key| {
                tx.state_transition_request(
                    &view.state.record,
                    self.string(key)?,
                    authority.as_ref(),
                    cancel,
                )
                .map_err(ExecutionError::from)
            })
            .transpose()?
            .flatten();
        let transition = match prior {
            Some(prior) if prior.transition.name == action => prior.transition,
            Some(_) => return Err(orven_tx::state::StateError::Conflict.into()),
            None => view
                .machine
                .definition
                .transitions
                .iter()
                .find(|r| r.id.name == action)
                .ok_or(orven_tx::state::StateError::Missing)?
                .id
                .clone(),
        };
        let request = StateGuardRequest {
            record: view.state.record,
            transition,
            expected_document: self
                .string(call.if_revision)?
                .parse::<Revision>()
                .map_err(|_| self.bad(call.if_revision))?,
            expected_state: self
                .string(call.if_state_revision)?
                .parse::<Revision>()
                .map_err(|_| self.bad(call.if_state_revision))?,
        };
        let (tx, state, replayed) = if let Some(key) = call.request_id {
            tx.execute_state_transition_idempotent(request, self.string(key)?, authority, cancel)?
        } else {
            let (tx, state) = tx.execute_state_transition(request, authority, cancel)?;
            (tx, state, false)
        };
        let write = if replayed {
            None
        } else {
            Some(
                tx.pending_state_transition(&state.record)
                    .ok_or(orven_tx::state::StateError::Encoding)?
                    .clone(),
            )
        };
        Ok((
            tx,
            StagedDocumentChange::StateTransition {
                state: Box::new(state),
                write,
                replayed,
            },
        ))
    }
}
