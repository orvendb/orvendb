use std::cmp::Ordering;

use orven_core::value::{Decimal, DocumentValue};

use crate::ReferenceError;
pub(crate) fn add(left: Decimal, right: Decimal) -> Result<Decimal, ReferenceError> {
    orven_core::arithmetic::add_decimal(left, right).map_err(|_| ReferenceError::NumericOverflow)
}
pub(crate) fn exact(value: &DocumentValue) -> Result<Decimal, ReferenceError> {
    match value {
        DocumentValue::Integer(value) => Ok(Decimal::new(i128::from(*value), 0)?),
        DocumentValue::Unsigned(value) => Ok(Decimal::new(i128::from(*value), 0)?),
        DocumentValue::Decimal(value) => Ok(*value),
        _ => Err(ReferenceError::TypeMismatch),
    }
}
pub(crate) fn is_exact(value: &DocumentValue) -> bool {
    matches!(
        value,
        DocumentValue::Integer(_) | DocumentValue::Unsigned(_) | DocumentValue::Decimal(_)
    )
}
pub(crate) fn compare(left: Decimal, right: Decimal) -> Ordering {
    orven_core::numeric::compare_decimal(left, right)
}
