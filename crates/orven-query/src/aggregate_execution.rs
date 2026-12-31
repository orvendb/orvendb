use crate::{
    AggregateKind, AggregateSpec, BoundScript, ErrorCode, ExecutionError, QueryRow, RecordContext,
    RecordMetadata, execution_error::failure,
};
use orven_core::{
    arithmetic::{ArithmeticOperator, arithmetic},
    cancellation::CancellationToken,
    value::DocumentValue as V,
};
use std::collections::BTreeMap;
struct AggregateSlot {
    count: u64,
    value: Option<V>,
}
pub(crate) struct AggregateAccumulator {
    slots: Vec<AggregateSlot>,
    memory_bytes: usize,
    maximum_bytes: usize,
    comparison_work: usize,
}
impl AggregateAccumulator {
    pub(crate) fn new(
        specs: &[AggregateSpec],
        maximum_bytes: usize,
    ) -> Result<Self, ExecutionError> {
        let base = specs.len().saturating_mul(size_of::<AggregateSlot>() + 128);
        if base > maximum_bytes {
            return Err(failure(ErrorCode::Limit));
        }
        Ok(Self {
            memory_bytes: base,
            maximum_bytes,
            comparison_work: 0,
            slots: specs
                .iter()
                .map(|_| AggregateSlot {
                    count: 0,
                    value: None,
                })
                .collect(),
        })
    }
    pub(crate) fn observe(
        &mut self,
        bound: &BoundScript<'_, '_>,
        specs: &[AggregateSpec],
        row: &QueryRow,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision)
            .with_lifecycle(row.lifecycle.as_ref());
        let context = RecordContext::new(&row.body, &metadata, bound.parameters(), cancel)?;
        for (spec, slot) in specs.iter().zip(&mut self.slots) {
            crate::lexer::check_cancel(cancel, 0)?;
            let evaluated = spec
                .field
                .map(|field| bound.script.arena().evaluate(field, &context, cancel))
                .transpose()?;
            let value = evaluated.as_ref().and_then(|v| v.value());
            if spec.field.is_some() && value.is_none_or(|v| matches!(v, V::Null)) {
                continue;
            }
            slot.count = slot
                .count
                .checked_add(1)
                .ok_or_else(|| failure(ErrorCode::NumericOverflow))?;
            match spec.kind {
                AggregateKind::Count => {}
                AggregateKind::Minimum | AggregateKind::Maximum => {
                    let value = value.ok_or_else(|| failure(ErrorCode::TypeMismatch))?;
                    if matches!(value, V::Object(_) | V::Array(_)) {
                        return Err(failure(ErrorCode::TypeMismatch));
                    }
                    let size = orven_document::measure_value(
                        value,
                        orven_document::ValueLimits::default(),
                    )?;
                    let previous_bytes = slot
                        .value
                        .as_ref()
                        .map(|v| {
                            orven_document::measure_value(v, orven_document::ValueLimits::default())
                                .map(|s| s.estimated_memory_bytes)
                        })
                        .transpose()?
                        .unwrap_or(0);
                    self.comparison_work = self.comparison_work.saturating_add(
                        size.encoded_bytes
                            .saturating_add(previous_bytes)
                            .saturating_mul(2),
                    );
                    if self.comparison_work > 67_108_864 {
                        return Err(failure(ErrorCode::Limit));
                    }
                    let replace = match &slot.value {
                        None => true,
                        Some(previous) => {
                            crate::compare_values(
                                if spec.kind == AggregateKind::Minimum {
                                    crate::BinaryOperator::Less
                                } else {
                                    crate::BinaryOperator::Greater
                                },
                                value,
                                previous,
                            )? == Some(true)
                        }
                    };
                    if replace {
                        let next = self
                            .memory_bytes
                            .saturating_sub(previous_bytes)
                            .saturating_add(size.estimated_memory_bytes);
                        if next > self.maximum_bytes {
                            return Err(failure(ErrorCode::Limit));
                        }
                        let copied = orven_document::decode_value(
                            &orven_document::encode_value(
                                value,
                                orven_document::ValueLimits::default(),
                            )?,
                            orven_document::ValueLimits::default(),
                        )?;
                        slot.value = Some(copied);
                        self.memory_bytes = next;
                    }
                }
                AggregateKind::Sum | AggregateKind::Average => {
                    let value = value.ok_or_else(|| failure(ErrorCode::TypeMismatch))?;
                    if !matches!(
                        value,
                        V::Integer(_) | V::Unsigned(_) | V::Float(_) | V::Decimal(_)
                    ) {
                        return Err(failure(ErrorCode::TypeMismatch));
                    }
                    slot.value = Some(match &slot.value {
                        None => value.clone(),
                        Some(previous) => arithmetic(ArithmeticOperator::Add, previous, value)
                            .map_err(|e| {
                                crate::evaluation::numeric_error(e, crate::Span::at(0, 0))
                            })?,
                    });
                }
            }
        }
        Ok(())
    }
    pub(crate) fn sums(&self, specs: &[AggregateSpec]) -> Vec<Option<V>> {
        self.slots
            .iter()
            .zip(specs)
            .map(|(s, p)| {
                if matches!(p.kind, AggregateKind::Sum | AggregateKind::Average) {
                    s.value.clone()
                } else {
                    None
                }
            })
            .collect()
    }
    pub(crate) fn counts(&self) -> Vec<u64> {
        self.slots.iter().map(|s| s.count).collect()
    }
    pub(crate) fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }
    pub(crate) fn finish(self, specs: &[AggregateSpec]) -> Result<V, ExecutionError> {
        let mut values = BTreeMap::new();
        for (spec, slot) in specs.iter().zip(self.slots) {
            let value = match spec.kind {
                AggregateKind::Count => V::Unsigned(slot.count),
                AggregateKind::Sum | AggregateKind::Minimum | AggregateKind::Maximum => {
                    slot.value.unwrap_or(V::Null)
                }
                AggregateKind::Average => average(slot.value, slot.count)?,
            };
            values.insert(spec.alias.clone(), value);
        }
        Ok(V::Object(values))
    }
}

pub(crate) fn average(sum: Option<V>, count: u64) -> Result<V, ExecutionError> {
    let Some(sum) = sum else {
        return Ok(V::Null);
    };
    if count == 0 {
        return Err(failure(ErrorCode::DivisionByZero));
    }
    let (sum, count) = match sum {
        V::Float(value) => (
            V::Float(value),
            V::Float(orven_core::value::FiniteFloat::new(count as f64)?),
        ),
        V::Integer(value) => (
            V::Decimal(orven_core::value::Decimal::new(i128::from(value), 0)?),
            V::Decimal(orven_core::value::Decimal::new(i128::from(count), 0)?),
        ),
        V::Unsigned(value) => (
            V::Decimal(orven_core::value::Decimal::new(i128::from(value), 0)?),
            V::Decimal(orven_core::value::Decimal::new(i128::from(count), 0)?),
        ),
        V::Decimal(value) => (
            V::Decimal(value),
            V::Decimal(orven_core::value::Decimal::new(i128::from(count), 0)?),
        ),
        _ => return Err(failure(ErrorCode::TypeMismatch)),
    };
    Ok(arithmetic(ArithmeticOperator::Divide, &sum, &count)
        .map_err(|e| crate::evaluation::numeric_error(e, crate::Span::at(0, 0)))?)
}
