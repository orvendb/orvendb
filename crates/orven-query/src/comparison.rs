use crate::{BinaryOperator as B, ErrorCode, LanguageError, Span};
use orven_core::value::DocumentValue as V;
use orven_document::ValueType;
use std::cmp::Ordering;

pub fn value_type(value: &V) -> Option<ValueType> {
    Some(match value {
        V::Null => return None,
        V::Boolean(_) => ValueType::Boolean,
        V::Integer(_) => ValueType::Integer,
        V::Unsigned(_) => ValueType::Unsigned,
        V::Float(_) => ValueType::Float,
        V::Decimal(_) => ValueType::Decimal,
        V::String(_) => ValueType::String,
        V::Binary(_) => ValueType::Binary,
        V::Timestamp(_) => ValueType::Timestamp,
        V::Uuid(_) => ValueType::Uuid,
        V::Reference(_) => ValueType::Reference,
        V::Array(_) => ValueType::Array,
        V::Object(_) => ValueType::Object,
    })
}
pub fn comparison_types(
    operator: B,
    left: ValueType,
    right: ValueType,
) -> Result<(), LanguageError> {
    if !matches!(
        operator,
        B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
    ) || left != right
        || matches!(left, ValueType::Any | ValueType::Array | ValueType::Object)
    {
        return Err(mismatch());
    }
    Ok(())
}
pub fn compare_values(operator: B, left: &V, right: &V) -> Result<Option<bool>, LanguageError> {
    if !matches!(
        operator,
        B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
    ) {
        return Err(mismatch());
    }
    let (Some(left_type), Some(right_type)) = (value_type(left), value_type(right)) else {
        return Ok(None);
    };
    comparison_types(operator, left_type, right_type)?;
    let ordering = match (left, right) {
        (V::Boolean(a), V::Boolean(b)) => a.cmp(b),
        (V::Integer(a), V::Integer(b)) => a.cmp(b),
        (V::Unsigned(a), V::Unsigned(b)) => a.cmp(b),
        (V::Float(a), V::Float(b)) => a.get().partial_cmp(&b.get()).ok_or_else(mismatch)?,
        (V::Decimal(a), V::Decimal(b)) => orven_core::numeric::compare_decimal(*a, *b),
        (V::String(a), V::String(b)) => a.cmp(b),
        (V::Binary(a), V::Binary(b)) => a.cmp(b),
        (V::Timestamp(a), V::Timestamp(b)) => a.cmp(b),
        (V::Uuid(a), V::Uuid(b)) => a.cmp(b),
        (V::Reference(a), V::Reference(b)) => (
            a.store().as_str(),
            a.database().namespace.as_str(),
            a.database().database.as_str(),
            a.collection().as_str(),
            a.record().as_str(),
        )
            .cmp(&(
                b.store().as_str(),
                b.database().namespace.as_str(),
                b.database().database.as_str(),
                b.collection().as_str(),
                b.record().as_str(),
            )),
        _ => return Err(mismatch()),
    };
    Ok(Some(match operator {
        B::Equal => ordering == Ordering::Equal,
        B::NotEqual => ordering != Ordering::Equal,
        B::Less => ordering == Ordering::Less,
        B::LessEqual => ordering != Ordering::Greater,
        B::Greater => ordering == Ordering::Greater,
        B::GreaterEqual => ordering != Ordering::Less,
        _ => return Err(mismatch()),
    }))
}
fn mismatch() -> LanguageError {
    LanguageError::new(ErrorCode::TypeMismatch, Span::at(0, 0))
}
