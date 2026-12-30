use crate::{DocumentBody, DocumentError, ValueLimits, check_field_name, measure_value};
use orven_core::value::DocumentValue;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathSegment {
    Field(String),
    Index(usize),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FieldPath(Vec<PathSegment>);
impl FieldPath {
    pub fn new(segments: Vec<PathSegment>) -> Result<Self, DocumentError> {
        if segments.is_empty() || segments.len() > 64 {
            return Err(DocumentError::TypeMismatch);
        }
        for segment in &segments {
            match segment {
                PathSegment::Field(name) => check_field_name(name)?,
                PathSegment::Index(index) if *index >= 65536 => return Err(DocumentError::Limit),
                _ => (),
            }
        }
        Ok(Self(segments))
    }
    pub fn segments(&self) -> &[PathSegment] {
        &self.0
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum PatchOperation {
    Set {
        path: FieldPath,
        value: DocumentValue,
    },
    Remove {
        path: FieldPath,
    },
}
fn parent<'a>(
    mut value: &'a mut DocumentValue,
    path: &[PathSegment],
) -> Result<&'a mut DocumentValue, DocumentError> {
    for segment in path {
        value = match (segment, value) {
            (PathSegment::Field(name), DocumentValue::Object(fields)) => {
                fields.get_mut(name).ok_or(DocumentError::Missing)?
            }
            (PathSegment::Index(index), DocumentValue::Array(values)) => {
                values.get_mut(*index).ok_or(DocumentError::Missing)?
            }
            _ => return Err(DocumentError::TypeMismatch),
        }
    }
    Ok(value)
}
pub fn patch_body(
    body: DocumentBody,
    operations: &[PatchOperation],
    limits: ValueLimits,
) -> Result<DocumentBody, DocumentError> {
    if operations.is_empty() || operations.len() > 256 {
        return Err(DocumentError::Limit);
    }
    let mut value = body.into_value();
    measure_value(&value, limits)?;
    for operation in operations {
        let path = match operation {
            PatchOperation::Set { path, .. } | PatchOperation::Remove { path } => path,
        };
        if let PatchOperation::Set { value: added, .. } = operation {
            let added = measure_value(added, limits)?;
            let current = measure_value(&value, limits)?;
            if path.0.len().saturating_add(added.depth) > limits.maximum_depth
                || current
                    .estimated_memory_bytes
                    .saturating_add(added.estimated_memory_bytes)
                    > limits.maximum_working_bytes
            {
                return Err(DocumentError::Limit);
            }
        }
        let (last, parents) = path.0.split_last().ok_or(DocumentError::TypeMismatch)?;
        let container = parent(&mut value, parents)?;
        match (operation, last, container) {
            (
                PatchOperation::Set { value, .. },
                PathSegment::Field(name),
                DocumentValue::Object(fields),
            ) => {
                fields.insert(name.clone(), value.clone());
            }
            (
                PatchOperation::Set { value, .. },
                PathSegment::Index(index),
                DocumentValue::Array(values),
            ) => {
                *values.get_mut(*index).ok_or(DocumentError::Missing)? = value.clone();
            }
            (
                PatchOperation::Remove { .. },
                PathSegment::Field(name),
                DocumentValue::Object(fields),
            ) => {
                fields.remove(name).ok_or(DocumentError::Missing)?;
            }
            (
                PatchOperation::Remove { .. },
                PathSegment::Index(index),
                DocumentValue::Array(values),
            ) => {
                if *index >= values.len() {
                    return Err(DocumentError::Missing);
                }
                values.remove(*index);
            }
            _ => return Err(DocumentError::TypeMismatch),
        }
        measure_value(&value, limits)?;
    }
    DocumentBody::new(value, limits)
}
