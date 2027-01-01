use crate::{
    AggregateKind, BoundScript, ExecutionError, ExprKind, PathRoot, PathSegment, PinnedCatalog,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue as V};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IncrementalEligibility {
    pub eligible: bool,
    pub reason: &'static str,
}
impl BoundScript<'_, '_> {
    pub fn incremental_eligibility<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<IncrementalEligibility, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        self.operation_types(catalog, cancel)?;
        let read = self.read_request(catalog.statement())?;
        let statement = self.script.statements().get(catalog.statement() - 1);
        let reason = if catalog
            .lifecycle_cache_key(cancel)?
            .requires_time_evaluation()
            || self.time_dependent_query(catalog.statement(), cancel)?
            || self.state_dependent_query(catalog.statement(), cancel)?
        {
            Some("time_dependent_lifecycle_requires_direct_evaluation")
        } else if statement.is_none_or(|s| s.using().is_some()) {
            Some("mutable_transaction")
        } else if read.aggregates.is_empty() || !read.group_by.is_empty() || read.cursor.is_some() {
            Some("requires_ungrouped_exact_aggregate")
        } else if !self.shareable_filter(catalog, cancel)? {
            Some("predicate_not_total_typed_flat_comparisons")
        } else {
            let mut reason = None;
            for spec in &read.aggregates {
                crate::lexer::check_cancel(cancel, 0)?;
                match spec.kind {
                    AggregateKind::Count if spec.field.is_none() => {}
                    AggregateKind::Sum | AggregateKind::Average => {
                        if spec
                            .field
                            .map(|id| self.exact_sum_field(id, catalog))
                            .transpose()?
                            .flatten()
                            .is_none()
                        {
                            reason = Some("sum_not_bounded_exact_field");
                            break;
                        }
                    }
                    _ => {
                        reason = Some("unsupported_incremental_aggregate");
                        break;
                    }
                }
            }
            reason
        };
        Ok(IncrementalEligibility {
            eligible: reason.is_none(),
            reason: reason.unwrap_or("exact_count_sum_average"),
        })
    }
    pub(crate) fn exact_sum_field<R: PageReader + ?Sized>(
        &self,
        id: crate::ExprId,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<Option<String>, ExecutionError> {
        let ExprKind::Path(path) = self.script.arena().syntax(id)?.kind() else {
            return Ok(None);
        };
        let [PathSegment::Field(name)] = path.segments() else {
            return Ok(None);
        };
        if path.root() != PathRoot::Document {
            return Ok(None);
        }
        let Some(rule) = catalog
            .schema()
            .and_then(|s| s.definition().fields().get(name.as_str()))
        else {
            return Ok(None);
        };
        let safe = match (&rule.minimum, &rule.maximum) {
            (Some(V::Integer(a)), Some(V::Integer(b))) => {
                i128::from(*a).abs().max(i128::from(*b).abs()) <= i128::from(i64::MAX) / 1_000_000
            }
            (_, Some(V::Unsigned(b))) => *b <= u64::MAX / 1_000_000,
            _ => false,
        };
        Ok(safe.then(|| name.as_str().to_owned()))
    }
}
