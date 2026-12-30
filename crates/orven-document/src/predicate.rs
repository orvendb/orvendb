use crate::{DocumentBody, DocumentError, FieldPath, PathSegment, ValueLimits, measure_value};
use orven_core::value::DocumentValue;

#[derive(Clone, Debug, PartialEq)]
pub enum PredicateOp {
    All,
    Exists(FieldPath),
    IsNull(FieldPath),
    Equals {
        path: FieldPath,
        value: DocumentValue,
    },
    And,
    Or,
    Not,
}
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentPredicate {
    ops: Vec<PredicateOp>,
    stack: usize,
}
impl DocumentPredicate {
    pub fn all() -> Self {
        Self {
            ops: vec![PredicateOp::All],
            stack: 1,
        }
    }
    pub fn new(ops: Vec<PredicateOp>) -> Result<Self, DocumentError> {
        if ops.is_empty() || ops.len() > 256 {
            return Err(DocumentError::Limit);
        }
        let mut depth = 0usize;
        let mut stack = 0;
        let mut bytes = ops.len() * size_of::<PredicateOp>();
        for op in &ops {
            let path = match op {
                PredicateOp::Exists(path)
                | PredicateOp::IsNull(path)
                | PredicateOp::Equals { path, .. } => Some(path),
                _ => None,
            };
            if let Some(path) = path {
                for segment in path.segments() {
                    bytes = bytes.saturating_add(size_of::<PathSegment>());
                    if let PathSegment::Field(name) = segment {
                        bytes = bytes.saturating_add(name.len());
                    }
                }
            }
            match op {
                PredicateOp::All | PredicateOp::Exists(_) | PredicateOp::IsNull(_) => depth += 1,
                PredicateOp::Equals { value, .. } => {
                    bytes = bytes.saturating_add(
                        measure_value(value, ValueLimits::default())?.estimated_memory_bytes,
                    );
                    depth += 1;
                }
                PredicateOp::And | PredicateOp::Or => {
                    if depth < 2 {
                        return Err(DocumentError::TypeMismatch);
                    }
                    depth -= 1
                }
                PredicateOp::Not => {
                    if depth == 0 {
                        return Err(DocumentError::TypeMismatch);
                    }
                }
            }
            stack = stack.max(depth);
            if stack > 64 || bytes > 1_048_576 {
                return Err(DocumentError::Limit);
            }
        }
        if depth != 1 {
            return Err(DocumentError::TypeMismatch);
        }
        Ok(Self { ops, stack })
    }
    pub fn matches(&self, body: &DocumentBody) -> Result<bool, DocumentError> {
        let mut stack: Vec<Option<bool>> = Vec::new();
        stack.try_reserve_exact(self.stack)?;
        for op in &self.ops {
            let value = match op {
                PredicateOp::All => Some(true),
                PredicateOp::Exists(path) => Some(value_at(body.value(), path)?.is_some()),
                PredicateOp::IsNull(path) => Some(matches!(
                    value_at(body.value(), path)?,
                    Some(DocumentValue::Null)
                )),
                PredicateOp::Equals { path, value } => match value_at(body.value(), path)? {
                    None | Some(DocumentValue::Null) => None,
                    Some(_) if matches!(value, DocumentValue::Null) => None,
                    Some(left) => {
                        if left.kind() != value.kind() {
                            return Err(DocumentError::TypeMismatch);
                        }
                        Some(left == value)
                    }
                },
                PredicateOp::Not => {
                    let value = stack.pop().ok_or(DocumentError::TypeMismatch)?;
                    value.map(|value| !value)
                }
                PredicateOp::And | PredicateOp::Or => {
                    let right = stack.pop().ok_or(DocumentError::TypeMismatch)?;
                    let left = stack.pop().ok_or(DocumentError::TypeMismatch)?;
                    if matches!(op, PredicateOp::And) {
                        match (left, right) {
                            (Some(false), _) | (_, Some(false)) => Some(false),
                            (Some(true), Some(true)) => Some(true),
                            _ => None,
                        }
                    } else {
                        match (left, right) {
                            (Some(true), _) | (_, Some(true)) => Some(true),
                            (Some(false), Some(false)) => Some(false),
                            _ => None,
                        }
                    }
                }
            };
            stack.push(value);
        }
        Ok(stack.pop() == Some(Some(true)))
    }
}
pub(crate) fn value_at<'a>(
    mut value: &'a DocumentValue,
    path: &FieldPath,
) -> Result<Option<&'a DocumentValue>, DocumentError> {
    for segment in path.segments() {
        let next = match (segment, value) {
            (PathSegment::Field(name), DocumentValue::Object(fields)) => fields.get(name),
            (PathSegment::Index(index), DocumentValue::Array(values)) => values.get(*index),
            _ => return Err(DocumentError::TypeMismatch),
        };
        let Some(next) = next else { return Ok(None) };
        value = next;
    }
    Ok(Some(value))
}
