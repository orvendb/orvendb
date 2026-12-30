use std::cmp::Ordering;

use orven_core::value::{Decimal, DocumentValue};

use crate::ReferenceError;
pub(crate) fn add(left: Decimal, right: Decimal) -> Result<Decimal, ReferenceError> {
    if left.coefficient() == 0 {
        return Ok(right);
    }
    if right.coefficient() == 0 {
        return Ok(left);
    }
    let scale = left.scale().max(right.scale());
    let a = digits(left, scale)?;
    let b = digits(right, scale)?;
    let same_sign = (left.coefficient() < 0) == (right.coefficient() < 0);
    let magnitude = a.iter().rev().cmp(b.iter().rev());
    let (larger, smaller, negative) = if same_sign || magnitude != Ordering::Less {
        (&a, &b, left.coefficient() < 0)
    } else {
        (&b, &a, right.coefficient() < 0)
    };
    let mut result = [0u8; 78];
    let mut carry = 0i16;
    for (index, (a, b)) in larger.iter().zip(smaller).enumerate() {
        let value = if same_sign {
            i16::from(*a) + i16::from(*b) + carry
        } else {
            i16::from(*a) - i16::from(*b) - carry
        };
        let digit = if same_sign {
            carry = value / 10;
            value % 10
        } else if value < 0 {
            carry = 1;
            value + 10
        } else {
            carry = 0;
            value
        };
        *result
            .get_mut(index)
            .ok_or(ReferenceError::NumericOverflow)? =
            u8::try_from(digit).map_err(|_| ReferenceError::NumericOverflow)?;
    }
    if carry != 0 {
        return Err(ReferenceError::NumericOverflow);
    }
    let mut removed = 0usize;
    while removed < usize::from(scale) && result.get(removed) == Some(&0) {
        removed += 1;
    }
    let mut coefficient = 0i128;
    for digit in result.iter().skip(removed).rev() {
        coefficient = coefficient
            .checked_mul(10)
            .and_then(|value| {
                if negative {
                    value.checked_sub(i128::from(*digit))
                } else {
                    value.checked_add(i128::from(*digit))
                }
            })
            .ok_or(ReferenceError::NumericOverflow)?;
    }
    Ok(Decimal::new(
        coefficient,
        scale - u8::try_from(removed).map_err(|_| ReferenceError::NumericOverflow)?,
    )?)
}
fn digits(value: Decimal, scale: u8) -> Result<[u8; 78], ReferenceError> {
    let mut digits = [0u8; 78];
    let shift = usize::from(scale - value.scale());
    for (index, digit) in value
        .coefficient()
        .unsigned_abs()
        .to_string()
        .bytes()
        .rev()
        .enumerate()
    {
        *digits
            .get_mut(index + shift)
            .ok_or(ReferenceError::NumericOverflow)? = digit - b'0';
    }
    Ok(digits)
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
    let sign = left
        .coefficient()
        .signum()
        .cmp(&right.coefficient().signum());
    if sign != Ordering::Equal {
        return sign;
    }
    if left.coefficient() == 0 {
        return Ordering::Equal;
    }
    let a = left.coefficient().unsigned_abs().to_string();
    let b = right.coefficient().unsigned_abs().to_string();
    let weight = (a.len() as i16 - i16::from(left.scale()))
        .cmp(&(b.len() as i16 - i16::from(right.scale())));
    let magnitude = if weight != Ordering::Equal {
        weight
    } else {
        let mut result = Ordering::Equal;
        for index in 0..a.len().max(b.len()) {
            result = a
                .as_bytes()
                .get(index)
                .copied()
                .unwrap_or(b'0')
                .cmp(&b.as_bytes().get(index).copied().unwrap_or(b'0'));
            if result != Ordering::Equal {
                break;
            }
        }
        result
    };
    if left.coefficient() < 0 {
        magnitude.reverse()
    } else {
        magnitude
    }
}
