use crate::{
    BoundScript, ErrorCode, ExecutionError, ParsedOperation, PinnedCatalog,
    execution_error::failure,
};
use orven_branch::BranchIdentity;
use orven_catalog::RootKey;
use orven_core::{CollectionId, Revision, cancellation::CancellationToken, page::PageReader};
use orven_index::{IndexBounds, IndexDefinition};
use orven_storage::tree::TreeRoot;
#[derive(Clone)]
pub enum LogicalScan {
    Collection {
        collection: CollectionId,
        root: RootKey,
    },
    Index {
        definition: IndexDefinition,
        bounds: IndexBounds,
    },
}
pub struct PlannedField {
    pub path: crate::ExprId,
    pub alias: String,
    pub value: crate::InferredType,
}
pub enum PlannedProjection {
    All,
    Fields(Vec<PlannedField>),
}
pub struct PlannedOrdering {
    pub keys: Vec<crate::SortKey>,
    pub record_id_tiebreaker: orven_index::Direction,
    pub natural_collection_order: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlannedLimit {
    pub limit: u64,
    pub offset: u64,
    pub scan_row_bound: Option<u64>,
}
pub enum LogicalOperator {
    Scan(LogicalScan),
    Aggregate(Vec<crate::AggregateSpec>),
    GroupedAggregate {
        keys: Vec<crate::GroupKey>,
        aggregates: Vec<crate::AggregateSpec>,
    },
    Limit(PlannedLimit),
    Sort(PlannedOrdering),
    Project(PlannedProjection),
    Filter {
        predicate: crate::TypedFilter,
        runtime_type_checks: bool,
    },
}
pub struct QueryPlan {
    pub(crate) operators: Vec<LogicalOperator>,
    pub(crate) estimates: Option<crate::CostEstimates>,
    pub(crate) selection_reason: &'static str,
    pub(crate) registry: orven_branch::RootRegistry,
    pub(crate) session: crate::limits::Budget,
    pub(crate) statement: usize,
    pub(crate) branch: BranchIdentity,
    pub(crate) root: TreeRoot,
    pub(crate) collection: CollectionId,
    pub(crate) schema_revision: Option<Revision>,
}
impl QueryPlan {
    pub fn operators(&self) -> &[LogicalOperator] {
        &self.operators
    }
    pub fn statement(&self) -> usize {
        self.statement
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn schema_revision(&self) -> Option<Revision> {
        self.schema_revision
    }
    pub fn estimates(&self) -> Option<&crate::CostEstimates> {
        self.estimates.as_ref()
    }
    pub fn selection_reason(&self) -> &'static str {
        self.selection_reason
    }
    pub fn blocking_sort(&self) -> bool {
        matches!(self.scan(), Ok(LogicalScan::Index { .. }))
            || self
                .operators
                .iter()
                .any(|op| matches!(op,LogicalOperator::Sort(s)if !s.natural_collection_order))
    }
    pub fn scan(&self) -> Result<&LogicalScan, ExecutionError> {
        match self.operators.first() {
            Some(LogicalOperator::Scan(scan)) => Ok(scan),
            _ => Err(failure(ErrorCode::InvalidArgument)),
        }
    }
    pub fn belongs_to(&self, bound: &BoundScript<'_, '_>) -> bool {
        self.session.same_session(&bound.script.arena().budget)
    }
}
impl BoundScript<'_, '_> {
    pub fn logical_plan<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        crate::lexer::check_cancel(cancel, 0)?;
        if !matches!(
            self.script
                .statements()
                .get(catalog.statement() - 1)
                .map(|s| s.parsed()),
            Some(ParsedOperation::DocumentRead(_) | ParsedOperation::DocumentExplain(_))
        ) {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        let collection = catalog
            .collection()
            .ok_or(orven_catalog::CatalogError::Missing)?;
        self.script
            .arena()
            .budget
            .charge(2048, crate::Span::at(0, 0))?;
        let types = self.operation_types(catalog, cancel)?;
        let read = self.read_request(catalog.statement())?;
        let mut operators = vec![LogicalOperator::Scan(LogicalScan::Collection {
            collection: collection.id().clone(),
            root: collection.data_root_key()?,
        })];
        if let Some(predicate) = read.filter {
            operators.push(LogicalOperator::Filter {
                predicate,
                runtime_type_checks: types.requires_runtime_checks,
            });
        }
        let projection = match &read.projection {
            crate::Projection::All => PlannedProjection::All,
            crate::Projection::Fields(fields) => {
                let mut planned = Vec::new();
                planned.try_reserve_exact(fields.len())?;
                for field in fields {
                    let path = self.script.arena().field_path(field.path)?;
                    let value = catalog.path_type(path, path.segments().len())?;
                    let alias = self
                        .script
                        .arena()
                        .budget
                        .copy(&field.output, crate::Span::at(0, 0))?;
                    planned.push(PlannedField {
                        path: field.path,
                        alias,
                        value,
                    });
                }
                PlannedProjection::Fields(planned)
            }
        };
        let natural_collection_order = read.ordering.is_empty()
            || matches!(
                read.ordering.as_slice(),
                [crate::SortKey {
                    path: crate::SortPath::RecordId,
                    direction: orven_index::Direction::Ascending
                }]
            );
        let mut keys = Vec::new();
        keys.try_reserve_exact(read.ordering.len())?;
        keys.extend(read.ordering.iter().cloned());
        if !read.aggregates.is_empty() {
            if read.group_by.is_empty() {
                operators.push(LogicalOperator::Aggregate(read.aggregates.clone()));
            } else {
                operators.push(LogicalOperator::GroupedAggregate {
                    keys: read.group_by.clone(),
                    aggregates: read.aggregates.clone(),
                });
            }
        }
        operators.push(LogicalOperator::Sort(PlannedOrdering {
            keys,
            record_id_tiebreaker: orven_index::Direction::Ascending,
            natural_collection_order,
        }));
        let pagination = self.pagination(catalog.statement())?;
        let scan_row_bound = if read.filter.is_none()
            && natural_collection_order
            && read.cursor.is_none()
            && read.aggregates.is_empty()
        {
            Some(
                pagination
                    .offset
                    .checked_add(pagination.limit)
                    .ok_or_else(|| failure(ErrorCode::Limit))?,
            )
        } else {
            None
        };
        operators.push(LogicalOperator::Limit(PlannedLimit {
            limit: pagination.limit,
            offset: pagination.offset,
            scan_row_bound,
        }));
        operators.push(LogicalOperator::Project(projection));
        let plan = QueryPlan {
            estimates: None,
            selection_reason: "logical_collection_scan",
            registry: catalog.registry.clone(),
            operators,
            session: self.script.arena().budget.clone(),
            statement: catalog.statement(),
            branch: catalog.selection().branch().clone(),
            root: catalog.root().clone(),
            collection: collection.id().clone(),
            schema_revision: catalog.schema().map(|s| s.identity().revision()),
        };
        self.validate_plan(&plan, catalog, cancel)?;
        Ok(plan)
    }
}

impl BoundScript<'_, '_> {
    pub(crate) fn read_request(
        &self,
        statement: usize,
    ) -> Result<&crate::DocumentRead, ExecutionError> {
        match statement
            .checked_sub(1)
            .and_then(|i| self.script.statements().get(i))
            .map(|s| s.parsed())
        {
            Some(ParsedOperation::DocumentRead(read) | ParsedOperation::DocumentExplain(read)) => {
                Ok(read)
            }
            _ => Err(failure(ErrorCode::InvalidArgument)),
        }
    }
}
