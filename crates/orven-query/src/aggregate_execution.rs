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
}
impl AggregateAccumulator {
    pub(crate) fn new(specs: &[AggregateSpec]) -> Self {
        Self {
            slots: specs
                .iter()
                .map(|_| AggregateSlot {
                    count: 0,
                    value: None,
                })
                .collect(),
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
    pub(crate) fn finish(self, specs: &[AggregateSpec]) -> Result<V, ExecutionError> {
        let mut values = BTreeMap::new();
        for (spec, slot) in specs.iter().zip(self.slots) {
            let value = match spec.kind {
                AggregateKind::Count => V::Unsigned(slot.count),
                AggregateKind::Sum => slot.value.unwrap_or(V::Null),
                AggregateKind::Average => average(slot.value, slot.count)?,
            };
            values.insert(spec.alias.clone(), value);
        }
        Ok(V::Object(values))
    }
}

fn average(sum: Option<V>, count: u64) -> Result<V, ExecutionError> {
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
