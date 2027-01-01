use crate::{
    BoundScript, ExecutionError, LogicalOperator as O, LogicalScan, PathSegment, PinnedCatalog,
    PlannedProjection, QueryPlan, SortPath,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use serde_json::{Value, json};
impl BoundScript<'_, '_> {
    pub fn explain_plan<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Value, ExecutionError> {
        let plan = self.plan_query(catalog, cancel)?;
        self.render_plan(&plan, catalog, cancel)
    }
    pub fn render_plan<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Value, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        let mut operators = Vec::new();
        for operator in plan.operators() {
            crate::lexer::check_cancel(cancel, 0)?;
            operators.push(match operator{
            O::Scan(LogicalScan::Collection{collection,..})=>json!({"operator":"collection_scan","collection":collection.as_str()}),
            O::Scan(LogicalScan::Index{definition,..})=>json!({"operator":"index_scan","index":definition.name(),"generation":definition.generation().map_err(orven_tx::TransactionError::from)?.to_string(),"residual_filter":true,"effective_validity_recheck":!self.read_request(plan.statement())?.include_invalid}),
            O::GroupedAggregate{keys,aggregates}=>json!({"operator":"grouped_aggregate","keys":keys.iter().map(|k|&k.alias).collect::<Vec<_>>(),"aggregates":aggregates.iter().map(|a|a.kind.label()).collect::<Vec<_>>(),"default_group_limit":1024,"memory_policy":"reject_on_limit"}),
            O::Aggregate(specs)=>json!({"operator":"aggregate","aggregates":specs.iter().map(|s|json!({"alias":s.alias,"op":s.kind.label(),"has_expression":s.field.is_some()})).collect::<Vec<_>>()}),
            O::Filter{runtime_type_checks,..}=>json!({"operator":"filter","deterministic":true,"runtime_type_checks":runtime_type_checks}),
            O::Project(PlannedProjection::All)=>json!({"operator":"project","fields":"all"}),
            O::Project(PlannedProjection::Fields(fields))=>json!({"operator":"project","fields":fields.iter().map(|f|json!({"alias":f.alias,"type":f.value.kind.map(|k|k.label()),"nullable":f.value.nullable,"may_be_missing":f.value.may_be_missing})).collect::<Vec<_>>()}),
            O::Sort(order)=>{let mut keys=Vec::new();for key in &order.keys{let path=match key.path{SortPath::RecordId=>json!({"metadata":"id"}),SortPath::Field{expression,segments}=>{let path=self.script.arena().field_path(expression)?;json!({"root":if path.root()==crate::PathRoot::Metadata{"metadata"}else{"document"},"segments":path.segments().iter().take(segments).map(|s|match s{PathSegment::Field(n)=>json!({"field":n.as_str()}),PathSegment::Index(i)=>json!({"index":i})}).collect::<Vec<_>>()})}};keys.push(json!({"path":path,"direction":if key.direction==orven_index::Direction::Ascending{"asc"}else{"desc"}}));}json!({"operator":"sort","keys":keys,"tie_breaker":"record_id_asc","blocking":plan.blocking_sort(),"memory_policy":"reject_on_limit"})},
            O::Limit(limit)=>json!({"operator":"limit","limit":limit.limit,"offset":limit.offset,"safe_scan_row_bound":limit.scan_row_bound}),
        });
        }
        let estimates=plan.estimates().map(|e|json!({"collection":e.collection,"indexes":e.indexes.iter().map(|i|json!({"name":i.candidate.definition.name(),"eligible":i.candidate.bounds.is_some(),"reason":i.candidate.reason,"estimate":i.cost})).collect::<Vec<_>>(),"units":"conservative_modeled_work_not_runtime_counters"}));
        Ok(
            json!({"grammar_version":crate::GRAMMAR_VERSION,"executed":false,"scope":{"store":plan.branch().store_id().as_str(),"namespace":catalog.name().namespace().as_str(),"database":catalog.name().database().as_str(),"branch":catalog.name().branch(),"collection":plan.collection().as_str(),"schema_revision":plan.schema_revision().map(|r|r.to_string()),"historical":catalog.selection().historical()},"lifecycle":{"effective_filter":!self.read_request(plan.statement())?.include_invalid,"clock_micros":catalog.lifecycle_time().context().effective_time().unix_micros(),"worker_independent":true},"selection_reason":plan.selection_reason(),"operators":operators,"estimates":estimates}),
        )
    }
}
