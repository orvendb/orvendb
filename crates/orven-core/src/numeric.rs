use crate::value::Decimal;
use std::cmp::Ordering;

pub fn compare_decimal(left: Decimal, right: Decimal) -> Ordering {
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
