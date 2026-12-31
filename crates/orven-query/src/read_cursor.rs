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
        self.branch == other.branch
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
        let statement = self
            .script
            .statements()
            .get(plan.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let mut query = Sha256::new();
        query.update(crate::GRAMMAR_VERSION.to_be_bytes());
        if !self.script.source().is_empty() {
            query.update(
                self.script
                    .source()
                    .get(statement.span().start()..statement.span().end())
                    .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                    .as_bytes(),
            );
        } else {
            for node in self.script.arena().nodes() {
                crate::lexer::check_cancel(cancel, 0)?;
                query.update(node.kind().label().as_bytes());
                match node.kind() {
                    ExprKind::Literal(value) => query.update(orven_document::encode_value(
                        value,
                        orven_document::ValueLimits::default(),
                    )?),
                    ExprKind::DurationMillis(ms) => query.update(ms.to_be_bytes()),
                    ExprKind::Binding(name) => {
                        query.update((name.len() as u64).to_be_bytes());
                        query.update(name.as_bytes());
                    }
                    ExprKind::Path(path) => {
                        query.update([path.root() as u8]);
                        for segment in path.segments() {
                            match segment {
                                crate::PathSegment::Field(name) => {
                                    query.update([0]);
                                    query.update((name.as_str().len() as u64).to_be_bytes());
                                    query.update(name.as_str().as_bytes());
                                }
                                crate::PathSegment::Index(index) => {
                                    query.update([1]);
                                    query.update(index.to_be_bytes());
                                }
                            }
                        }
                    }
                    ExprKind::Group(id) => query.update((id.0 as u64).to_be_bytes()),
                    ExprKind::Unary { operator, operand } => {
                        query.update([*operator as u8]);
                        query.update((operand.0 as u64).to_be_bytes());
                    }
                    ExprKind::Binary {
                        operator,
                        left,
                        right,
                    } => {
                        query.update([*operator as u8]);
                        query.update((left.0 as u64).to_be_bytes());
                        query.update((right.0 as u64).to_be_bytes());
                    }
                    ExprKind::Call { function, argument } => {
                        query.update([*function as u8]);
                        query.update((argument.0 as u64).to_be_bytes());
                    }
                    ExprKind::Array(values) => {
                        query.update((values.len() as u64).to_be_bytes());
                        for id in values {
                            query.update((id.0 as u64).to_be_bytes());
                        }
                    }
                    ExprKind::Object(fields) => {
                        for field in fields {
                            query.update((field.name().len() as u64).to_be_bytes());
                            query.update(field.name().as_bytes());
                            query.update((field.value().0 as u64).to_be_bytes());
                            query.update(
                                field
                                    .assignment_path()
                                    .map_or(u64::MAX, |p| p.0 as u64)
                                    .to_be_bytes(),
                            );
                        }
                    }
                }
            }
            query.update(statement.operation().spelling().as_bytes());
            query.update((plan.statement() as u64).to_be_bytes());
        }
        let parameters = Sha256::digest(self.parameters().canonical_data(cancel)?).into();
        let generations = catalog
            .indexes()
            .iter()
            .map(|i| i.generation().map_err(orven_tx::TransactionError::from))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Arc::new(PinnedReadContext {
            pin: catalog.selection().shared_pin(),
            branch: plan.branch().clone(),
            collection: plan.collection().clone(),
            schema: plan.schema_revision(),
            query: query.finalize().into(),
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
