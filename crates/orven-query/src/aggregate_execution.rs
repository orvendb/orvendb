use crate::{
    AggregateSpec, BoundScript, ErrorCode, ExecutionError, QueryRow, RecordContext, RecordMetadata,
    execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use std::collections::BTreeMap;
pub(crate) struct AggregateAccumulator {
    counts: Vec<u64>,
}
impl AggregateAccumulator {
    pub(crate) fn new(specs: &[AggregateSpec]) -> Self {
        Self {
            counts: vec![0; specs.len()],
        }
    }
    pub(crate) fn observe(
        &mut self,
        bound: &BoundScript<'_, '_>,
        specs: &[AggregateSpec],
        row: &QueryRow,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision);
        let context = RecordContext::new(&row.body, &metadata, bound.parameters(), cancel)?;
        for (spec, count) in specs.iter().zip(&mut self.counts) {
            crate::lexer::check_cancel(cancel, 0)?;
            let present = match spec.field {
                None => true,
                Some(field) => bound
                    .script
                    .arena()
                    .evaluate(field, &context, cancel)?
                    .value()
                    .is_some_and(|v| !matches!(v, V::Null)),
            };
            if present {
                *count = count
                    .checked_add(1)
                    .ok_or_else(|| failure(ErrorCode::NumericOverflow))?;
            }
        }
        Ok(())
    }
    pub(crate) fn finish(self, specs: &[AggregateSpec]) -> Result<V, ExecutionError> {
        let mut values = BTreeMap::new();
        for (spec, count) in specs.iter().zip(self.counts) {
            values.insert(spec.alias.clone(), V::Unsigned(count));
        }
        Ok(V::Object(values))
    }
}
