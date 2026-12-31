use crate::{
    BoundScript, ErrorCode, ExecutionError, LogicalOperator as O, LogicalScan, PinnedCatalog,
    PlannedProjection, Projection, QueryPlan, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl BoundScript<'_, '_> {
    pub fn validate_plan<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        catalog.check(self, plan.statement())?;
        crate::lexer::check_cancel(cancel, 0)?;
        if !plan.belongs_to(self)
            || !plan.registry.same_authority(&catalog.registry)
            || plan.branch() != catalog.selection().branch()
            || !plan.root().same_version(catalog.root())
            || catalog.collection().map(|c| c.id()) != Some(plan.collection())
            || plan.schema_revision() != catalog.schema().map(|s| s.identity().revision())
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        self.operation_types(catalog, cancel)?;
        match plan.scan()? {
            LogicalScan::Collection { collection, root } => {
                if collection != plan.collection()
                    || catalog
                        .collection()
                        .map(|c| c.data_root_key())
                        .transpose()?
                        .as_ref()
                        != Some(root)
                {
                    return Err(failure(ErrorCode::InvalidTarget));
                }
            }
            LogicalScan::Index { definition, bounds } => {
                if definition
                    .collection()
                    .map_err(orven_tx::TransactionError::from)?
                    != *plan.collection()
                    || !catalog.indexes().contains(definition)
                {
                    return Err(failure(ErrorCode::PreconditionFailed));
                }
                bounds
                    .check_generation(definition)
                    .map_err(orven_tx::TransactionError::from)?;
            }
        }
        let read = self.read_request(plan.statement())?;
        let mut index = 1;
        if let Some(predicate) = read.filter {
            if !matches!(plan.operators().get(index),Some(O::Filter{predicate:p,..})if *p==predicate)
            {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            index += 1;
        }
        if !read.aggregates.is_empty() {
            if !(matches!(plan.operators().get(index),Some(O::Aggregate(specs))if specs==&read.aggregates && read.group_by.is_empty())
                || matches!(plan.operators().get(index),Some(O::GroupedAggregate{keys,aggregates})if keys==&read.group_by && aggregates==&read.aggregates))
            {
                return Err(failure(ErrorCode::InvalidArgument));
            }
            index += 1;
        }
        let Some(O::Sort(order)) = plan.operators().get(index) else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        if order.keys.len() != read.ordering.len()
            || order.record_id_tiebreaker != orven_index::Direction::Ascending
        {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        for (a, b) in order.keys.iter().zip(&read.ordering) {
            if a.direction != b.direction || !same_path(&a.path, &b.path) {
                return Err(failure(ErrorCode::InvalidArgument));
            }
        }
        index += 1;
        let pagination = self.pagination(plan.statement())?;
        let Some(O::Limit(limit)) = plan.operators().get(index) else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        if limit.limit != pagination.limit
            || limit.offset != pagination.offset
            || limit.scan_row_bound.is_some()
                && (read.filter.is_some()
                    || !order.natural_collection_order
                    || !matches!(plan.scan()?, LogicalScan::Collection { .. })
                    || limit.scan_row_bound != limit.offset.checked_add(limit.limit))
        {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        index += 1;
        match (plan.operators().get(index), &read.projection) {
            (Some(O::Project(PlannedProjection::All)), Projection::All) => {}
            (Some(O::Project(PlannedProjection::Fields(a))), Projection::Fields(b))
                if a.len() == b.len() =>
            {
                for (a, b) in a.iter().zip(b) {
                    if a.path != b.path || a.alias != b.output {
                        return Err(failure(ErrorCode::InvalidArgument));
                    }
                    let path = self.script.arena().field_path(a.path)?;
                    if catalog.path_type(path, path.segments().len())? != a.value {
                        return Err(failure(ErrorCode::TypeMismatch));
                    }
                }
            }
            _ => return Err(failure(ErrorCode::InvalidArgument)),
        }
        if index + 1 != plan.operators().len() {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        Ok(())
    }
}
fn same_path(a: &crate::SortPath, b: &crate::SortPath) -> bool {
    match (a, b) {
        (crate::SortPath::RecordId, crate::SortPath::RecordId) => true,
        (
            crate::SortPath::Field {
                expression: a,
                segments: al,
            },
            crate::SortPath::Field {
                expression: b,
                segments: bl,
            },
        ) => a == b && al == bl,
        _ => false,
    }
}
