use crate::value::{Decimal, DocumentValue as V, FiniteFloat};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArithmeticOperator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArithmeticError {
    Type,
    Overflow,
    DivisionByZero,
    Inexact,
}
pub fn add_integer(a: i64, b: i64) -> Result<i64, ArithmeticError> {
    a.checked_add(b).ok_or(ArithmeticError::Overflow)
}
pub fn arithmetic(op: ArithmeticOperator, left: &V, right: &V) -> Result<V, ArithmeticError> {
    use ArithmeticOperator as O;
    Ok(match (left, right) {
        (V::Integer(a), V::Integer(b)) => {
            if matches!(op, O::Divide | O::Remainder) && *b == 0 {
                return Err(ArithmeticError::DivisionByZero);
            }
            V::Integer(
                match op {
                    O::Add => Some(add_integer(*a, *b)?),
                    O::Subtract => a.checked_sub(*b),
                    O::Multiply => a.checked_mul(*b),
                    O::Divide => a.checked_div(*b),
                    O::Remainder => a.checked_rem(*b),
                }
                .ok_or(ArithmeticError::Overflow)?,
            )
        }
        (V::Unsigned(a), V::Unsigned(b)) => {
            if matches!(op, O::Divide | O::Remainder) && *b == 0 {
                return Err(ArithmeticError::DivisionByZero);
            }
            V::Unsigned(
                match op {
                    O::Add => a.checked_add(*b),
                    O::Subtract => a.checked_sub(*b),
                    O::Multiply => a.checked_mul(*b),
                    O::Divide => a.checked_div(*b),
                    O::Remainder => a.checked_rem(*b),
                }
                .ok_or(ArithmeticError::Overflow)?,
            )
        }
        (V::Float(a), V::Float(b)) => {
            let (a, b) = (a.get(), b.get());
            if matches!(op, O::Divide | O::Remainder) && b == 0.0 {
                return Err(ArithmeticError::DivisionByZero);
            }
            let value = match op {
                O::Add => a + b,
                O::Subtract => a - b,
                O::Multiply => a * b,
                O::Divide => a / b,
                O::Remainder => a % b,
            };
            if value == 0.0 && a != 0.0 && matches!(op, O::Divide)
                || value == 0.0 && a != 0.0 && b != 0.0 && op == O::Multiply
            {
                return Err(ArithmeticError::Overflow);
            }
            V::Float(FiniteFloat::new(value).map_err(|_| ArithmeticError::Overflow)?)
        }
        (V::Decimal(a), V::Decimal(b)) => V::Decimal(match op {
            O::Add => decimal_add(*a, *b, false)?,
            O::Subtract => decimal_add(*a, *b, true)?,
            O::Multiply => decimal_multiply(*a, *b)?,
            O::Divide => decimal_divide(*a, *b)?,
            O::Remainder => decimal_remainder(*a, *b)?,
        }),
        _ => return Err(ArithmeticError::Type),
    })
}
pub fn negate(value: &V) -> Result<V, ArithmeticError> {
    Ok(match value {
        V::Integer(n) => V::Integer(n.checked_neg().ok_or(ArithmeticError::Overflow)?),
        V::Float(n) => V::Float(FiniteFloat::new(-n.get()).map_err(|_| ArithmeticError::Overflow)?),
        V::Decimal(n) => V::Decimal(
            Decimal::new(
                n.coefficient()
                    .checked_neg()
                    .ok_or(ArithmeticError::Overflow)?,
                n.scale(),
            )
            .map_err(|_| ArithmeticError::Overflow)?,
        ),
        _ => return Err(ArithmeticError::Type),
    })
}
pub fn positive(value: &V) -> Result<V, ArithmeticError> {
    match value {
        V::Integer(n) => Ok(V::Integer(*n)),
        V::Unsigned(n) => Ok(V::Unsigned(*n)),
        V::Float(n) => Ok(V::Float(*n)),
        V::Decimal(n) => Ok(V::Decimal(*n)),
        _ => Err(ArithmeticError::Type),
    }
}
const WIDTH: usize = 160;
type Digits = [u8; WIDTH];
fn digits(mut magnitude: u128, shift: usize) -> Result<Digits, ArithmeticError> {
    let mut result = [0; WIDTH];
    let mut index = shift;
    while magnitude != 0 {
        *result.get_mut(index).ok_or(ArithmeticError::Overflow)? = (magnitude % 10) as u8;
        magnitude /= 10;
        index += 1;
    }
    Ok(result)
}
fn pack(value: Digits, scale: u16, negative: bool) -> Result<Decimal, ArithmeticError> {
    if value.iter().all(|d| *d == 0) {
        return Decimal::new(0, 0).map_err(|_| ArithmeticError::Overflow);
    }
    let removed = value
        .iter()
        .take(usize::from(scale))
        .take_while(|d| **d == 0)
        .count();
    let scale = scale.saturating_sub(removed as u16);
    if scale > 38 {
        return Err(ArithmeticError::Inexact);
    }
    let mut coefficient = 0i128;
    for digit in value.iter().skip(removed).rev() {
        coefficient = coefficient
            .checked_mul(10)
            .and_then(|v| {
                if negative {
                    v.checked_sub(i128::from(*digit))
                } else {
                    v.checked_add(i128::from(*digit))
                }
            })
            .ok_or(ArithmeticError::Overflow)?;
    }
    Decimal::new(coefficient, scale as u8).map_err(|_| ArithmeticError::Overflow)
}
fn subtract(left: &mut Digits, right: &Digits) {
    let mut borrow = 0i16;
    for (a, b) in left.iter_mut().zip(right) {
        let value = i16::from(*a) - i16::from(*b) - borrow;
        if value < 0 {
            *a = (value + 10) as u8;
            borrow = 1;
        } else {
            *a = value as u8;
            borrow = 0;
        }
    }
}
fn magnitude_cmp(a: &Digits, b: &Digits) -> Ordering {
    a.iter().rev().cmp(b.iter().rev())
}
fn decimal_add(a: Decimal, b: Decimal, subtract_right: bool) -> Result<Decimal, ArithmeticError> {
    let scale = a.scale().max(b.scale());
    let mut left = digits(
        a.coefficient().unsigned_abs(),
        usize::from(scale - a.scale()),
    )?;
    let right = digits(
        b.coefficient().unsigned_abs(),
        usize::from(scale - b.scale()),
    )?;
    let left_negative = a.coefficient() < 0;
    let right_negative = (b.coefficient() < 0) ^ subtract_right;
    if left_negative == right_negative {
        let mut carry = 0;
        for (a, b) in left.iter_mut().zip(right) {
            let value = *a + b + carry;
            *a = value % 10;
            carry = value / 10;
        }
        if carry != 0 {
            return Err(ArithmeticError::Overflow);
        }
        pack(left, u16::from(scale), left_negative)
    } else if magnitude_cmp(&left, &right) != Ordering::Less {
        subtract(&mut left, &right);
        pack(left, u16::from(scale), left_negative)
    } else {
        let mut result = right;
        subtract(&mut result, &left);
        pack(result, u16::from(scale), right_negative)
    }
}
pub fn add_decimal(a: Decimal, b: Decimal) -> Result<Decimal, ArithmeticError> {
    decimal_add(a, b, false)
}
fn decimal_multiply(a: Decimal, b: Decimal) -> Result<Decimal, ArithmeticError> {
    let left = digits(a.coefficient().unsigned_abs(), 0)?;
    let right = digits(b.coefficient().unsigned_abs(), 0)?;
    let mut result = [0; WIDTH];
    for (i, a) in left.iter().take(39).enumerate() {
        let mut carry = 0u16;
        for (j, b) in right.iter().take(39).enumerate() {
            let target = result.get_mut(i + j).ok_or(ArithmeticError::Overflow)?;
            let value = u16::from(*target) + u16::from(*a) * u16::from(*b) + carry;
            *target = (value % 10) as u8;
            carry = value / 10;
        }
        let target = result.get_mut(i + 39).ok_or(ArithmeticError::Overflow)?;
        *target = carry as u8;
    }
    pack(
        result,
        u16::from(a.scale()) + u16::from(b.scale()),
        (a.coefficient() < 0) ^ (b.coefficient() < 0),
    )
}
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let next = a % b;
        a = b;
        b = next;
    }
    a
}
fn multiply_small(value: &mut Digits, factor: u8) -> Result<(), ArithmeticError> {
    let mut carry = 0u16;
    for digit in value {
        let next = u16::from(*digit) * u16::from(factor) + carry;
        *digit = (next % 10) as u8;
        carry = next / 10;
    }
    if carry != 0 {
        return Err(ArithmeticError::Overflow);
    }
    Ok(())
}
fn decimal_divide(a: Decimal, b: Decimal) -> Result<Decimal, ArithmeticError> {
    if b.coefficient() == 0 {
        return Err(ArithmeticError::DivisionByZero);
    }
    let common = gcd(
        a.coefficient().unsigned_abs(),
        b.coefficient().unsigned_abs(),
    );
    let numerator = a.coefficient().unsigned_abs() / common;
    let mut denominator = b.coefficient().unsigned_abs() / common;
    let (mut twos, mut fives) = (0u16, 0u16);
    while denominator.is_multiple_of(2) {
        denominator /= 2;
        twos += 1;
    }
    while denominator.is_multiple_of(5) {
        denominator /= 5;
        fives += 1;
    }
    if denominator != 1 {
        return Err(ArithmeticError::Inexact);
    }
    let places = twos.max(fives);
    let scale = i32::from(places) + i32::from(a.scale()) - i32::from(b.scale());
    if scale > 38 {
        return Err(ArithmeticError::Inexact);
    }
    let mut value = digits(numerator, if scale < 0 { (-scale) as usize } else { 0 })?;
    for _ in twos..places {
        multiply_small(&mut value, 2)?;
    }
    for _ in fives..places {
        multiply_small(&mut value, 5)?;
    }
    pack(
        value,
        scale.max(0) as u16,
        (a.coefficient() < 0) ^ (b.coefficient() < 0),
    )
}
fn decimal_remainder(a: Decimal, b: Decimal) -> Result<Decimal, ArithmeticError> {
    if b.coefficient() == 0 {
        return Err(ArithmeticError::DivisionByZero);
    }
    let scale = a.scale().max(b.scale());
    let numerator = digits(
        a.coefficient().unsigned_abs(),
        usize::from(scale - a.scale()),
    )?;
    let denominator = digits(
        b.coefficient().unsigned_abs(),
        usize::from(scale - b.scale()),
    )?;
    let mut remainder = [0; WIDTH];
    for digit in numerator.iter().rev() {
        multiply_small(&mut remainder, 10)?;
        if let Some(first) = remainder.first_mut() {
            *first = *digit;
        }
        while magnitude_cmp(&remainder, &denominator) != Ordering::Less {
            subtract(&mut remainder, &denominator);
        }
    }
    pack(remainder, u16::from(scale), a.coefficient() < 0)
}
