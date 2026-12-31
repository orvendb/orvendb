use crate::{BoundScript, ErrorCode, ExecutionError, ExprId, ExprKind, execution_error::failure};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use orven_document::{ValueLimits, decode_value, encode_value, measure_value};
use std::collections::BTreeMap;

struct Builder<'a, 'b, 'source, 'c> {
    bound: &'b BoundScript<'a, 'source>,
    context: Option<&'c dyn crate::EvaluationContext>,
    cancel: &'c CancellationToken,
    budget: crate::limits::Temporary,
    bytes: usize,
    nodes: usize,
}
impl BoundScript<'_, '_> {
    pub(crate) fn materialize(
        &self,
        id: ExprId,
        cancel: &CancellationToken,
    ) -> Result<V, ExecutionError> {
        self.materialize_with_context(id, None, cancel)
    }
    pub(crate) fn materialize_with_context(
        &self,
        id: ExprId,
        context: Option<&dyn crate::EvaluationContext>,
        cancel: &CancellationToken,
    ) -> Result<V, ExecutionError> {
        let mut builder = Builder {
            context,
            bound: self,
            cancel,
            budget: self
                .script
                .arena()
                .budget
                .temporary(0, self.script.arena().syntax(id)?.span())?,
            bytes: 0,
            nodes: 0,
        };
        let value = builder.value(id)?;
        measure_value(&value, ValueLimits::default())?;
        Ok(value)
    }
}
impl Builder<'_, '_, '_, '_> {
    fn charge(&mut self, bytes: usize, nodes: usize, memory: usize) -> Result<(), ExecutionError> {
        self.bytes = self.bytes.saturating_add(bytes);
        self.nodes = self.nodes.saturating_add(nodes);
        if self.bytes > 1_048_576 || self.nodes > 65536 {
            return Err(failure(ErrorCode::Limit));
        }
        self.budget.add(memory, crate::Span::at(0, 0))?;
        Ok(())
    }
    fn value(&mut self, id: ExprId) -> Result<V, ExecutionError> {
        let bound = self.bound;
        let node = bound.script.arena().syntax(id)?;
        crate::lexer::check_cancel(self.cancel, node.span().start())?;
        match node.kind() {
            ExprKind::Literal(_) | ExprKind::Binding(_) => {
                let value = bound.value(id)?;
                let footprint = measure_value(value, ValueLimits::default())?;
                self.charge(
                    footprint.encoded_bytes,
                    footprint.nodes,
                    footprint
                        .estimated_memory_bytes
                        .saturating_add(footprint.encoded_bytes),
                )?;
                Ok(decode_value(
                    &encode_value(value, ValueLimits::default())?,
                    ValueLimits::default(),
                )?)
            }
            ExprKind::Group(inner) => self.value(*inner),
            ExprKind::Array(values) => {
                self.charge(16, 1, values.len().saturating_mul(size_of::<V>()))?;
                let mut output = Vec::new();
                output.try_reserve_exact(values.len())?;
                for id in values {
                    output.push(self.value(*id)?);
                }
                Ok(V::Array(output))
            }
            ExprKind::Object(fields) => {
                self.charge(16, 1, 128)?;
                let mut output = BTreeMap::new();
                for field in fields {
                    if field.assignment_path().is_some() {
                        return Err(failure(ErrorCode::ExecutionUnsupported));
                    }
                    self.charge(
                        field.name().len().saturating_add(16),
                        0,
                        2048usize.saturating_add(field.name().len()),
                    )?;
                    let mut name = String::new();
                    name.try_reserve_exact(field.name().len())?;
                    name.push_str(field.name());
                    output.insert(name, self.value(field.value())?);
                }
                Ok(V::Object(output))
            }
            _ => {
                let context = self
                    .context
                    .ok_or_else(|| failure(ErrorCode::ExecutionUnsupported))?;
                let evaluated = bound.script.arena().evaluate(id, context, self.cancel)?;
                let value = evaluated
                    .value()
                    .ok_or_else(|| failure(ErrorCode::TypeMismatch))?;
                let footprint = measure_value(value, ValueLimits::default())?;
                self.charge(
                    footprint.encoded_bytes,
                    footprint.nodes,
                    footprint
                        .estimated_memory_bytes
                        .saturating_add(footprint.encoded_bytes),
                )?;
                Ok(decode_value(
                    &encode_value(value, ValueLimits::default())?,
                    ValueLimits::default(),
                )?)
            }
        }
    }
}
