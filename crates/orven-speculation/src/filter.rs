use std::cmp::Ordering;

use orven_core::value::{DocumentValue, FieldValue};

use crate::{ReferenceError, ScanRow, numeric, row::check_field};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparison {
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Truth {
    True,
    False,
    Unknown,
}
pub enum FilterOp {
    True,
    False,
    Compare {
        field: String,
        comparison: Comparison,
        value: DocumentValue,
    },
    Exists(String),
    IsNull(String),
    And,
    Or,
    Not,
}
pub struct Filter {
    ops: Vec<FilterOp>,
    stack: usize,
}
impl Filter {
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.ops.capacity() * size_of::<FilterOp>()
            + self
                .ops
                .iter()
                .map(|op| match op {
                    FilterOp::Compare { field, value, .. } => {
                        field.capacity()
                            + match value {
                                DocumentValue::String(value) => value.capacity(),
                                DocumentValue::Binary(value) => value.capacity(),
                                _ => 0,
                            }
                    }
                    FilterOp::Exists(field) | FilterOp::IsNull(field) => field.capacity(),
                    _ => 0,
                })
                .sum::<usize>()
    }
    pub(crate) fn operations(&self) -> &[FilterOp] {
        &self.ops
    }
    pub fn new(ops: Vec<FilterOp>) -> Result<Self, ReferenceError> {
        if ops.is_empty() || ops.len() > 1024 {
            return Err(ReferenceError::Predicate);
        }
        let mut depth = 0usize;
        let mut stack = 0;
        let mut bytes = ops.len() * size_of::<FilterOp>();
        for op in &ops {
            match op {
                FilterOp::True | FilterOp::False => depth += 1,
                FilterOp::Compare { field, value, .. } => {
                    check_field(field).map_err(|_| ReferenceError::Predicate)?;
                    bytes += field.len()
                        + match value {
                            DocumentValue::Array(_) | DocumentValue::Object(_) => {
                                return Err(ReferenceError::Unsupported);
                            }
                            DocumentValue::String(value) => value.len(),
                            DocumentValue::Binary(value) => value.len(),
                            _ => 0,
                        };
                    depth += 1;
                }
                FilterOp::Exists(field) | FilterOp::IsNull(field) => {
                    check_field(field).map_err(|_| ReferenceError::Predicate)?;
                    bytes += field.len();
                    depth += 1;
                }
                FilterOp::And | FilterOp::Or => {
                    if depth < 2 {
                        return Err(ReferenceError::Predicate);
                    }
                    depth -= 1;
                }
                FilterOp::Not => {
                    if depth == 0 {
                        return Err(ReferenceError::Predicate);
                    }
                }
            }
            stack = stack.max(depth);
            if stack > 64 || bytes > 1_048_576 {
                return Err(ReferenceError::Limit);
            }
        }
        if depth != 1 {
            return Err(ReferenceError::Predicate);
        }
        Ok(Self { ops, stack })
    }
    pub fn all() -> Self {
        Self {
            ops: vec![FilterOp::True],
            stack: 1,
        }
    }
    pub fn cost(&self) -> u64 {
        self.ops.len() as u64
    }
    pub fn matches(&self, row: &ScanRow) -> Result<bool, ReferenceError> {
        Ok(self.evaluate(row)? == Truth::True)
    }
    pub fn evaluate(&self, row: &ScanRow) -> Result<Truth, ReferenceError> {
        let mut stack = Vec::new();
        stack.try_reserve_exact(self.stack)?;
        for op in &self.ops {
            let truth = match op {
                FilterOp::True => Truth::True,
                FilterOp::False => Truth::False,
                FilterOp::Exists(field) => truth(!matches!(row.field(field), FieldValue::Missing)),
                FilterOp::IsNull(field) => truth(matches!(
                    row.field(field),
                    FieldValue::Present(DocumentValue::Null)
                )),
                FilterOp::Compare {
                    field,
                    comparison,
                    value,
                } => match row.field(field) {
                    FieldValue::Missing | FieldValue::Present(DocumentValue::Null) => {
                        Truth::Unknown
                    }
                    FieldValue::Present(_) if matches!(value, DocumentValue::Null) => {
                        Truth::Unknown
                    }
                    FieldValue::Present(left) => {
                        let order = compare_values(left, value)?;
                        truth(match comparison {
                            Comparison::Equal => order == Ordering::Equal,
                            Comparison::NotEqual => order != Ordering::Equal,
                            Comparison::Less => order == Ordering::Less,
                            Comparison::LessEqual => order != Ordering::Greater,
                            Comparison::Greater => order == Ordering::Greater,
                            Comparison::GreaterEqual => order != Ordering::Less,
                        })
                    }
                },
                FilterOp::Not => match stack.pop().ok_or(ReferenceError::Predicate)? {
                    Truth::True => Truth::False,
                    Truth::False => Truth::True,
                    Truth::Unknown => Truth::Unknown,
                },
                FilterOp::And | FilterOp::Or => {
                    let right = stack.pop().ok_or(ReferenceError::Predicate)?;
                    let left = stack.pop().ok_or(ReferenceError::Predicate)?;
                    match op {
                        FilterOp::And => {
                            if left == Truth::False || right == Truth::False {
                                Truth::False
                            } else if left == Truth::True && right == Truth::True {
                                Truth::True
                            } else {
                                Truth::Unknown
                            }
                        }
                        _ => {
                            if left == Truth::True || right == Truth::True {
                                Truth::True
                            } else if left == Truth::False && right == Truth::False {
                                Truth::False
                            } else {
                                Truth::Unknown
                            }
                        }
                    }
                }
            };
            stack.push(truth);
        }
        stack.pop().ok_or(ReferenceError::Predicate)
    }
}
fn truth(value: bool) -> Truth {
    if value { Truth::True } else { Truth::False }
}
fn compare_values(left: &DocumentValue, right: &DocumentValue) -> Result<Ordering, ReferenceError> {
    if numeric::is_exact(left) && numeric::is_exact(right) {
        return Ok(numeric::compare(
            numeric::exact(left)?,
            numeric::exact(right)?,
        ));
    }
    Ok(match (left, right) {
        (DocumentValue::Boolean(a), DocumentValue::Boolean(b)) => a.cmp(b),
        (DocumentValue::String(a), DocumentValue::String(b)) => a.cmp(b),
        (DocumentValue::Binary(a), DocumentValue::Binary(b)) => a.cmp(b),
        (DocumentValue::Timestamp(a), DocumentValue::Timestamp(b)) => a.cmp(b),
        (DocumentValue::Float(a), DocumentValue::Float(b)) => a
            .get()
            .partial_cmp(&b.get())
            .ok_or(ReferenceError::TypeMismatch)?,
        _ => return Err(ReferenceError::TypeMismatch),
    })
}
