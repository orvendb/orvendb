use orven_core::value::Decimal;

use crate::ReferenceError;

pub(crate) struct WideSum {
    digits: [u8; 100],
    negative: bool,
}
impl Default for WideSum {
    fn default() -> Self {
        Self {
            digits: [0; 100],
            negative: false,
        }
    }
}
impl WideSum {
    pub(crate) fn add(&mut self, value: Decimal, subtract: bool) -> Result<(), ReferenceError> {
        let mut incoming = [0u8; 100];
        let shift = usize::from(38 - value.scale());
        for (index, digit) in value
            .coefficient()
            .unsigned_abs()
            .to_string()
            .bytes()
            .rev()
            .enumerate()
        {
            *incoming
                .get_mut(index + shift)
                .ok_or(ReferenceError::NumericOverflow)? = digit - b'0';
        }
        let negative = (value.coefficient() < 0) ^ subtract;
        let same = self.negative == negative;
        let order = self.digits.iter().rev().cmp(incoming.iter().rev());
        let (larger, smaller, result_negative) = if same || order != std::cmp::Ordering::Less {
            (&self.digits, &incoming, self.negative)
        } else {
            (&incoming, &self.digits, negative)
        };
        let mut next = [0u8; 100];
        let mut carry = 0i16;
        for ((out, a), b) in next.iter_mut().zip(larger).zip(smaller) {
            let value = if same {
                i16::from(*a) + i16::from(*b) + carry
            } else {
                i16::from(*a) - i16::from(*b) - carry
            };
            let digit = if same {
                carry = value / 10;
                value % 10
            } else if value < 0 {
                carry = 1;
                value + 10
            } else {
                carry = 0;
                value
            };
            *out = u8::try_from(digit).map_err(|_| ReferenceError::NumericOverflow)?;
        }
        if carry != 0 {
            return Err(ReferenceError::NumericOverflow);
        }
        self.digits = next;
        self.negative = result_negative && self.digits.iter().any(|digit| *digit != 0);
        Ok(())
    }
    pub(crate) fn finish(&self) -> Result<Decimal, ReferenceError> {
        let removed = self
            .digits
            .iter()
            .take(38)
            .take_while(|digit| **digit == 0)
            .count();
        let mut value = 0i128;
        for digit in self.digits.iter().skip(removed).rev() {
            value = value
                .checked_mul(10)
                .and_then(|value| {
                    if self.negative {
                        value.checked_sub(i128::from(*digit))
                    } else {
                        value.checked_add(i128::from(*digit))
                    }
                })
                .ok_or(ReferenceError::NumericOverflow)?;
        }
        Ok(Decimal::new(
            value,
            38 - u8::try_from(removed).map_err(|_| ReferenceError::NumericOverflow)?,
        )?)
    }
}
