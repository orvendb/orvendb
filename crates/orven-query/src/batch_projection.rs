use crate::{
    BoundScript, ErrorCode, EvaluationContext, ExecutionError, PathRoot, PathSegment,
    PinnedCatalog, Projection, QueryPlan, QueryRow, RecordContext, RecordMetadata,
    execution_error::failure,
};
use orven_core::{
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use orven_document::{ValueLimits, decode_value, encode_value, measure_value};
use std::collections::BTreeMap;
impl BoundScript<'_, '_> {
    pub fn project_batch<R: PageReader + ?Sized>(
        &self,
        plan: &QueryPlan,
        catalog: &PinnedCatalog<'_, '_, R>,
        mut rows: Vec<QueryRow>,
        cancel: &CancellationToken,
    ) -> Result<Vec<QueryRow>, ExecutionError> {
        self.validate_plan(plan, catalog, cancel)?;
        self.check_batch(plan, &rows, cancel)?;
        let Projection::Fields(fields) = &self.read_request(plan.statement())?.projection else {
            return Ok(rows);
        };
        let move_fields = fields.iter().all(|f| {
            self.script
                .arena()
                .field_path(f.path)
                .is_ok_and(|p| p.root() == PathRoot::Document && p.segments().len() == 1)
        });
        let mut batch_bytes = 0usize;
        for row in &mut rows {
            crate::lexer::check_cancel(cancel, 0)?;
            let mut projected = BTreeMap::new();
            let mut bytes = 0usize;
            if move_fields {
                let V::Object(mut original) = std::mem::replace(&mut row.body, V::Null) else {
                    return Err(failure(ErrorCode::TypeMismatch));
                };
                for (i, field) in fields.iter().enumerate() {
                    let path = self.script.arena().field_path(field.path)?;
                    let Some(PathSegment::Field(name)) = path.segments().first() else {
                        return Err(failure(ErrorCode::InvalidArgument));
                    };
                    let repeated=fields.iter().skip(i+1).any(|next|self.script.arena().field_path(next.path).is_ok_and(|p|matches!(p.segments(),[PathSegment::Field(n)]if n.as_str()==name.as_str())));
                    let value = if repeated {
                        original
                            .get(name.as_str())
                            .map(|v| copy_value(v, &mut bytes))
                            .transpose()?
                    } else {
                        original.remove(name.as_str())
                    };
                    if let Some(value) = value {
                        projected.insert(field.output.clone(), value);
                    }
                }
            } else {
                let metadata = RecordMetadata::new(row.identity.record().clone(), row.revision)
                    .with_lifecycle(row.lifecycle.as_ref());
                let context = RecordContext::new(&row.body, &metadata, self.parameters(), cancel)?;
                for field in fields {
                    if let FieldValue::Present(value) =
                        context.field(self.script.arena().field_path(field.path)?)?
                    {
                        projected.insert(field.output.clone(), copy_value(value, &mut bytes)?);
                    }
                }
            }
            row.body = V::Object(projected);
            batch_bytes = batch_bytes
                .saturating_add(
                    measure_value(&row.body, ValueLimits::default())?.estimated_memory_bytes,
                )
                .saturating_add(1024);
            if batch_bytes > 16_777_216 {
                return Err(failure(ErrorCode::Limit));
            }
        }
        Ok(rows)
    }
}
fn copy_value(value: &V, bytes: &mut usize) -> Result<V, ExecutionError> {
    let size = measure_value(value, ValueLimits::default())?;
    *bytes = bytes.saturating_add(size.encoded_bytes);
    if *bytes > 1_048_576 {
        return Err(failure(ErrorCode::Limit));
    }
    Ok(decode_value(
        &encode_value(value, ValueLimits::default())?,
        ValueLimits::default(),
    )?)
}
