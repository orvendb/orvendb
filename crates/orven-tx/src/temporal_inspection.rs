use crate::{
    DocumentSnapshot, TemporalAuthorizer, TemporalError, TemporalOperation, TemporalRequirement,
    TransactionError,
};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
    value::DocumentValue,
};
use orven_document::{FieldPath, PathSegment, ValueLimits};
#[derive(Clone, PartialEq)]
pub enum InspectedValue {
    Missing,
    Present(DocumentValue),
}
pub struct HistoricalFieldDifference {
    pub path: FieldPath,
    pub before: InspectedValue,
    pub after: InspectedValue,
}
pub struct HistoricalFieldInspection {
    pub collection: CollectionId,
    pub record: RecordId,
    pub before_revision: Option<Revision>,
    pub after_revision: Option<Revision>,
    pub fields: Vec<HistoricalFieldDifference>,
    pub result_memory_bytes: usize,
}
fn value<'a>(mut body: Option<&'a DocumentValue>, path: &FieldPath) -> Option<&'a DocumentValue> {
    for segment in path.segments() {
        body = match (body, segment) {
            (Some(DocumentValue::Object(fields)), PathSegment::Field(name)) => fields.get(name),
            (Some(DocumentValue::Array(values)), PathSegment::Index(index)) => values.get(*index),
            _ => None,
        };
    }
    body
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn inspect_historical_fields(
        &self,
        other: &Self,
        collection: &CollectionId,
        record: &RecordId,
        fields: &[FieldPath],
        authority: &dyn TemporalAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<HistoricalFieldInspection, TransactionError> {
        self.comparison_scope(other)?;
        if fields.is_empty() || fields.len() > 64 {
            return Err(TransactionError::Limit);
        }
        let path_bytes = fields
            .iter()
            .flat_map(|p| p.segments())
            .map(|s| match s {
                PathSegment::Field(name) => name.len().saturating_add(64),
                PathSegment::Index(_) => 64,
            })
            .fold(0usize, usize::saturating_add);
        if path_bytes > 65536 {
            return Err(TransactionError::Limit);
        }
        let actor = crate::temporal_authority::actor(authority)?;
        let mut requirements = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            if fields
                .get(..index)
                .is_some_and(|prior| prior.contains(field))
            {
                return Err(TransactionError::InvalidKey);
            }
            for branch in [self.branch(), other.branch()] {
                requirements.push(TemporalRequirement {
                    operation: TemporalOperation::InspectField,
                    branch: branch.clone(),
                    collection: collection.clone(),
                    record: Some(record.clone()),
                    field: Some(field.clone()),
                    conflict: None,
                });
            }
        }
        if requirements.iter().any(|r| !authority.authorize(r)) {
            return Err(TemporalError::Denied.into());
        }
        let before = self.comparison_record(collection, record, cancel)?;
        let after = other.comparison_record(collection, record, cancel)?;
        let mut result = HistoricalFieldInspection {
            collection: collection.clone(),
            record: record.clone(),
            before_revision: before.as_ref().map(|d| d.revision()),
            after_revision: after.as_ref().map(|d| d.revision()),
            fields: Vec::new(),
            result_memory_bytes: path_bytes.saturating_mul(3),
        };
        for path in fields {
            cancel.check()?;
            let mut selected = Vec::new();
            for document in [&before, &after] {
                let raw = value(
                    document.as_ref().and_then(|d| d.body()).map(|b| b.value()),
                    path,
                );
                let memory = raw
                    .map(|v| {
                        orven_document::measure_value(v, ValueLimits::default())
                            .map(|f| f.estimated_memory_bytes)
                    })
                    .transpose()?
                    .unwrap_or(0)
                    .saturating_add(512);
                result.result_memory_bytes = result.result_memory_bytes.saturating_add(memory);
                if result.result_memory_bytes > 8_388_608 {
                    return Err(TransactionError::Limit);
                }
                selected.push(raw.map_or(InspectedValue::Missing, |v| {
                    InspectedValue::Present(v.clone())
                }));
            }
            let mut values = selected.into_iter();
            result.fields.push(HistoricalFieldDifference {
                path: path.clone(),
                before: values.next().ok_or(TransactionError::Poisoned)?,
                after: values.next().ok_or(TransactionError::Poisoned)?,
            });
        }
        if authority.actor() != Some(actor.as_str())
            || requirements.iter().any(|r| !authority.authorize(r))
        {
            return Err(TemporalError::Denied.into());
        }
        Ok(result)
    }
}
