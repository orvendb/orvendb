use crate::{
    AggregateSpec, BoundScript, ErrorCode, ExecutionError, GroupKey, QueryRow, RecordContext,
    RecordMetadata, aggregate_execution::AggregateAccumulator, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use std::collections::BTreeMap;
pub(crate) struct GroupAccumulator {
    groups: BTreeMap<Vec<u8>, (V, AggregateAccumulator)>,
    maximum_groups: usize,
    maximum_bytes: usize,
    memory: usize,
}
impl GroupAccumulator {
    pub(crate) fn new(maximum_groups: usize, maximum_bytes: usize) -> Self {
        Self {
            groups: BTreeMap::new(),
            maximum_groups,
            maximum_bytes,
            memory: 0,
        }
    }
    pub(crate) fn observe(
        &mut self,
        bound: &BoundScript<'_, '_>,
        keys: &[GroupKey],
        specs: &[AggregateSpec],
        row: &QueryRow,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision)
            .with_lifecycle(row.lifecycle.as_ref());
        let context = RecordContext::new(&row.body, &metadata, bound.parameters(), cancel)?;
        let mut values = BTreeMap::new();
        for key in keys {
            crate::lexer::check_cancel(cancel, 0)?;
            let evaluated = bound
                .script
                .arena()
                .evaluate(key.expression, &context, cancel)?;
            if let Some(value) = evaluated.value() {
                if matches!(value, V::Array(_) | V::Object(_)) {
                    return Err(failure(ErrorCode::TypeMismatch));
                }
                values.insert(key.alias.clone(), value.clone());
            }
        }
        let value = V::Object(values);
        let encoded = orven_document::encode_value(&value, orven_document::ValueLimits::default())?;
        if !self.groups.contains_key(&encoded) {
            if self.groups.len() >= self.maximum_groups {
                return Err(failure(ErrorCode::Limit));
            }
            let state = AggregateAccumulator::new(specs, self.maximum_bytes)?;
            let bytes = encoded
                .len()
                .saturating_add(
                    orven_document::measure_value(&value, orven_document::ValueLimits::default())?
                        .estimated_memory_bytes,
                )
                .saturating_add(state.memory_bytes())
                .saturating_add(256);
            self.memory = self.memory.saturating_add(bytes);
            if self.memory > self.maximum_bytes {
                return Err(failure(ErrorCode::Limit));
            }
            self.groups.insert(encoded.clone(), (value, state));
        }
        let (_, state) = self
            .groups
            .get_mut(&encoded)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let before = state.memory_bytes();
        state.observe(bound, specs, row, cancel)?;
        self.memory = self
            .memory
            .saturating_sub(before)
            .saturating_add(state.memory_bytes());
        if self.memory > self.maximum_bytes {
            return Err(failure(ErrorCode::Limit));
        }
        Ok(())
    }
    pub(crate) fn memory_bytes(&self) -> usize {
        self.memory
    }
    pub(crate) fn finish(
        self,
        specs: &[AggregateSpec],
        limit: u64,
        cancel: &CancellationToken,
    ) -> Result<V, ExecutionError> {
        let mut result = Vec::new();
        result.try_reserve_exact(self.groups.len().min(limit as usize))?;
        for (_, (key, state)) in self.groups.into_iter().take(limit as usize) {
            crate::lexer::check_cancel(cancel, 0)?;
            result.push(V::Object(BTreeMap::from([
                ("key".into(), key),
                ("values".into(), state.finish(specs)?),
            ])));
        }
        Ok(V::Array(result))
    }
}
