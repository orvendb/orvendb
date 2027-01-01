use crate::{BoundScript, ExecutionError, PinnedCatalog};
use orven_core::{cancellation::CancellationToken, clock::ClockContext, page::PageReader};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LifecycleCacheKey {
    pub(crate) roots: Vec<Option<orven_storage::tree::TreeRoot>>,
    pub(crate) clock: Option<ClockContext>,
}
impl LifecycleCacheKey {
    pub fn clock(&self) -> Option<ClockContext> {
        self.clock
    }
    pub fn requires_time_evaluation(&self) -> bool {
        self.clock.is_some()
    }
}
impl<R: PageReader + ?Sized> PinnedCatalog<'_, '_, R> {
    pub fn lifecycle_cache_key(
        &self,
        cancel: &CancellationToken,
    ) -> Result<LifecycleCacheKey, ExecutionError> {
        let mut roots = Vec::new();
        for name in ["records", "active_policy", "policies"] {
            roots.push(orven_catalog::CatalogRoots::lookup(
                self.reader(),
                self.root(),
                &orven_tx::lifecycle_root(name)?,
                cancel,
            )?);
        }
        let managed = roots.iter().any(Option::is_some);
        Ok(LifecycleCacheKey {
            roots,
            clock: managed.then_some(self.lifecycle_time().context()),
        })
    }
}
impl BoundScript<'_, '_> {
    pub(crate) fn time_dependent_query(
        &self,
        statement: usize,
        cancel: &CancellationToken,
    ) -> Result<bool, ExecutionError> {
        Ok(self.read_request(statement)?.include_invalid
            || self.metadata_dependent_query(
                statement,
                &["VALID", "valid", "lifecycle"],
                cancel,
            )?)
    }
    pub(crate) fn state_dependent_query(
        &self,
        statement: usize,
        cancel: &CancellationToken,
    ) -> Result<bool, ExecutionError> {
        self.metadata_dependent_query(
            statement,
            &["state", "stateVersion", "stateRevision"],
            cancel,
        )
    }
    fn metadata_dependent_query(
        &self,
        statement: usize,
        fields: &[&str],
        cancel: &CancellationToken,
    ) -> Result<bool, ExecutionError> {
        let Some(body) = self
            .script
            .statements()
            .get(statement - 1)
            .and_then(|s| s.body().expression())
        else {
            return Ok(false);
        };
        let mut stack = vec![body];
        let mut steps = 0;
        while let Some(id) = stack.pop() {
            crate::lexer::check_cancel(cancel, 0)?;
            steps += 1;
            if steps > 65536 {
                return Err(crate::execution_error::failure(crate::ErrorCode::Limit));
            }
            match self.script.arena().syntax(id)?.kind(){
                crate::ExprKind::Path(p) if p.root()==crate::PathRoot::Metadata && p.segments().first().is_some_and(|s|matches!(s,crate::PathSegment::Field(n) if fields.contains(&n.as_str())))=>return Ok(true),
                crate::ExprKind::Group(i)|crate::ExprKind::Unary{operand:i,..}|crate::ExprKind::Call{argument:i,..}=>stack.push(*i),
                crate::ExprKind::Binary{left,right,..}=>{stack.push(*left);stack.push(*right);},
                crate::ExprKind::Array(a)=>stack.extend(a.iter().copied()),
                crate::ExprKind::Object(fields)=>stack.extend(fields.iter().map(|f|f.value())),_=>{}
            }
        }
        Ok(false)
    }
}
