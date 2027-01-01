use crate::{
    BindingValue, BoundScript, ErrorCode, ExecutionError, ExprKind, PinnedCatalog, QueryCursor,
    QueryPlan, execution_error::failure,
};
use orven_branch::{BranchIdentity, RootPin};
use orven_core::{CollectionId, Revision, cancellation::CancellationToken, page::PageReader};
use sha2::{Digest, Sha256};
use std::sync::Arc;
pub(crate) struct PinnedReadContext {
    pub(crate) pin: Arc<RootPin>,
    pub(crate) lifecycle_time: Arc<orven_tx::LifecycleReadTime>,
    branch: BranchIdentity,
    collection: CollectionId,
    schema: Option<Revision>,
    query: [u8; 32],
    parameters: [u8; 32],
    generations: Vec<Revision>,
}
impl PinnedReadContext {
    pub(crate) fn memory_bytes(&self) -> usize {
        4096 + self.generations.capacity() * size_of::<Revision>()
    }
    fn same(&self, other: &Self) -> bool {
        self.lifecycle_time.context() == other.lifecycle_time.context()
            && self.branch == other.branch
            && self.collection == other.collection
            && self.schema == other.schema
            && self.query == other.query
            && self.parameters == other.parameters
            && self.generations == other.generations
            && self.pin.root().same_version(other.pin.root())
    }
    pub(crate) fn selection(
        &self,
        registry: &orven_branch::RootRegistry,
        branch: &BranchIdentity,
    ) -> Result<crate::PinnedSelection, ExecutionError> {
        if !registry.owns_pin(&self.pin) || &self.branch != branch {
            return Err(failure(ErrorCode::CursorMismatch));
        }
        Ok(crate::PinnedSelection::retained(
            self.pin.clone(),
            branch.clone(),
        ))
    }
}
impl BoundScript<'_, '_> {
    pub(crate) fn supplied_cursor(
        &self,
        statement: usize,
    ) -> Result<Option<&QueryCursor>, ExecutionError> {
        let read = self.read_request(statement)?;
        let Some(id) = read.cursor else {
            return Ok(None);
        };
        let ExprKind::Binding(name) = self.script.arena().syntax(id)?.kind() else {
            return Err(failure(ErrorCode::CursorMismatch));
        };
        match self.parameters().get(name) {
            Some(BindingValue::Cursor(cursor)) => Ok(cursor),
            _ => Err(failure(ErrorCode::CursorMismatch)),
        }
    }
    pub(crate) fn cursor_context<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Arc<PinnedReadContext>, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        let query = self.normalized_query(plan.statement(), cancel)?;
        let parameters = Sha256::digest(self.parameters().canonical_data(cancel)?).into();
        let generations = catalog
            .indexes()
            .iter()
            .map(|i| i.generation().map_err(orven_tx::TransactionError::from))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Arc::new(PinnedReadContext {
            pin: catalog.selection().shared_pin(),
            lifecycle_time: catalog.lifecycle_time.clone(),
            branch: plan.branch().clone(),
            collection: plan.collection().clone(),
            schema: plan.schema_revision(),
            query,
            parameters,
            generations,
        }))
    }
    pub(crate) fn cursor_rank(
        &self,
        plan: &QueryPlan,
        current: &PinnedReadContext,
        cancel: &CancellationToken,
    ) -> Result<u64, ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let Some(cursor) = self.supplied_cursor(plan.statement())? else {
            return Ok(0);
        };
        if cursor
            .pinned
            .as_ref()
            .is_none_or(|stored| !stored.same(current))
        {
            return Err(failure(ErrorCode::CursorMismatch));
        }
        let rank = u64::from_be_bytes(
            cursor
                .continuation
                .as_slice()
                .try_into()
                .map_err(|_| failure(ErrorCode::CursorMismatch))?,
        );
        if rank == 0 || rank > 1_000_000 {
            return Err(failure(ErrorCode::CursorMismatch));
        }
        Ok(rank)
    }
}
