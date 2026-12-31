use crate::{DocumentError, ValueLimits, check_field_name, measure_value};
use orven_core::value::DocumentValue as V;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum ExpressionOp {
    Field(String),
    Literal(V),
    AddInteger,
    Concat,
    Coalesce,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PureExpression {
    ops: Vec<ExpressionOp>,
    stack: usize,
}
impl PureExpression {
    pub(crate) fn encoded_footprint(
        &self,
        limits: ValueLimits,
    ) -> Result<crate::ValueFootprint, DocumentError> {
        let mut size = crate::ValueFootprint {
            encoded_bytes: 13,
            nodes: 1,
            depth: 1,
            estimated_memory_bytes: 0,
        };
        if self.ops.len() > limits.maximum_array_entries {
            return Err(DocumentError::Limit);
        }
        for op in &self.ops {
            match op {
                ExpressionOp::Field(name) => {
                    if name.len() > limits.maximum_string_bytes {
                        return Err(DocumentError::Limit);
                    }
                    size.encoded_bytes = size.encoded_bytes.saturating_add(17 + name.len());
                    size.nodes += 2;
                    size.depth = size.depth.max(3);
                }
                ExpressionOp::Literal(value) => {
                    let literal = measure_value(value, limits)?;
                    size.encoded_bytes =
                        size.encoded_bytes.saturating_add(6 + literal.encoded_bytes);
                    size.nodes = size.nodes.saturating_add(1 + literal.nodes);
                    size.depth = size.depth.max(2 + literal.depth);
                }
                _ => {
                    size.encoded_bytes += match op {
                        ExpressionOp::AddInteger => 16,
                        ExpressionOp::Concat => 11,
                        _ => 13,
                    };
                    size.nodes += 1;
                    size.depth = size.depth.max(2);
                }
            }
            size = size.checked(limits)?;
        }
        Ok(size)
    }
    pub fn new(ops: Vec<ExpressionOp>) -> Result<Self, DocumentError> {
        if ops.is_empty() || ops.len() > 256 {
            return Err(DocumentError::Limit);
        }
        let mut depth = 0usize;
        let mut stack = 0;
        let mut bytes = 0usize;
        for op in &ops {
            match op {
                ExpressionOp::Field(name) => {
                    check_field_name(name)?;
                    bytes += name.len();
                    depth += 1
                }
                ExpressionOp::Literal(value) => {
                    bytes = bytes.saturating_add(
                        measure_value(value, ValueLimits::default())?.encoded_bytes,
                    );
                    depth += 1
                }
                _ => {
                    if depth < 2 {
                        return Err(DocumentError::TypeMismatch);
                    }
                    depth -= 1
                }
            }
            stack = stack.max(depth);
            if stack > 64 || bytes > 32768 {
                return Err(DocumentError::Limit);
            }
        }
        if depth != 1 {
            return Err(DocumentError::TypeMismatch);
        }
        Ok(Self { ops, stack })
    }
    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        self.ops.iter().filter_map(|op| {
            if let ExpressionOp::Field(name) = op {
                Some(name.as_str())
            } else {
                None
            }
        })
    }
    pub fn evaluate(
        &self,
        fields: &BTreeMap<String, V>,
        limits: ValueLimits,
    ) -> Result<V, DocumentError> {
        let base =
            crate::value_codec::measure_object_fields(fields, limits)?.estimated_memory_bytes;
        let mut stack: Vec<Option<V>> = Vec::new();
        stack.try_reserve_exact(self.stack)?;
        for op in &self.ops {
            let used = stack.iter().try_fold(base, |used, value| {
                Ok::<_, DocumentError>(
                    used.saturating_add(
                        value
                            .as_ref()
                            .map(|value| {
                                measure_value(value, limits).map(|size| size.estimated_memory_bytes)
                            })
                            .transpose()?
                            .unwrap_or(0),
                    ),
                )
            })?;
            let value = match op {
                ExpressionOp::Field(name) => {
                    if let Some(value) = fields.get(name)
                        && used.saturating_add(measure_value(value, limits)?.estimated_memory_bytes)
                            > limits.maximum_working_bytes
                    {
                        return Err(DocumentError::Limit);
                    }
                    fields.get(name).cloned()
                }
                ExpressionOp::Literal(value) => {
                    if used.saturating_add(measure_value(value, limits)?.estimated_memory_bytes)
                        > limits.maximum_working_bytes
                    {
                        return Err(DocumentError::Limit);
                    }
                    Some(value.clone())
                }
                _ => {
                    let right = stack.pop().ok_or(DocumentError::TypeMismatch)?;
                    let left = stack.pop().ok_or(DocumentError::TypeMismatch)?;
                    match op {
                        ExpressionOp::Coalesce => {
                            left.filter(|value| !matches!(value, V::Null)).or(right)
                        }
                        ExpressionOp::AddInteger => match (left, right) {
                            (Some(V::Integer(a)), Some(V::Integer(b))) => Some(V::Integer(
                                orven_core::arithmetic::add_integer(a, b)
                                    .map_err(|_| DocumentError::TypeMismatch)?,
                            )),
                            (None, _) | (_, None) => None,
                            _ => return Err(DocumentError::TypeMismatch),
                        },
                        ExpressionOp::Concat => match (left, right) {
                            (Some(V::String(mut a)), Some(V::String(b))) => {
                                let length = a
                                    .len()
                                    .checked_add(b.len())
                                    .filter(|length| {
                                        *length <= limits.maximum_string_bytes
                                            && used.saturating_add(length.saturating_mul(2))
                                                <= limits.maximum_working_bytes
                                    })
                                    .ok_or(DocumentError::Limit)?;
                                a.try_reserve_exact(length - a.len())?;
                                a.push_str(&b);
                                Some(V::String(a))
                            }
                            (None, _) | (_, None) => None,
                            _ => return Err(DocumentError::TypeMismatch),
                        },
                        _ => return Err(DocumentError::TypeMismatch),
                    }
                }
            };
            stack.push(value);
        }
        stack.pop().flatten().ok_or(DocumentError::Missing)
    }
    pub(crate) fn to_value(&self) -> V {
        V::Array(
            self.ops
                .iter()
                .map(|op| match op {
                    ExpressionOp::Field(name) => {
                        V::Object(BTreeMap::from([("field".into(), V::String(name.clone()))]))
                    }
                    ExpressionOp::Literal(value) => {
                        V::Object(BTreeMap::from([("literal".into(), value.clone())]))
                    }
                    ExpressionOp::AddInteger => V::String("add_integer".into()),
                    ExpressionOp::Concat => V::String("concat".into()),
                    ExpressionOp::Coalesce => V::String("coalesce".into()),
                })
                .collect(),
        )
    }
    pub(crate) fn from_value(value: &V) -> Result<Self, DocumentError> {
        let V::Array(values) = value else {
            return Err(DocumentError::Encoding);
        };
        if values.len() > 256 {
            return Err(DocumentError::Limit);
        }
        let mut ops = Vec::new();
        ops.try_reserve_exact(values.len())?;
        for value in values {
            ops.push(match value {
                V::String(op) => match op.as_str() {
                    "add_integer" => ExpressionOp::AddInteger,
                    "concat" => ExpressionOp::Concat,
                    "coalesce" => ExpressionOp::Coalesce,
                    _ => return Err(DocumentError::Encoding),
                },
                V::Object(fields) if fields.len() == 1 => {
                    if let Some(V::String(name)) = fields.get("field") {
                        ExpressionOp::Field(name.clone())
                    } else if let Some(value) = fields.get("literal") {
                        ExpressionOp::Literal(value.clone())
                    } else {
                        return Err(DocumentError::Encoding);
                    }
                }
                _ => return Err(DocumentError::Encoding),
            });
        }
        Self::new(ops)
    }
}
