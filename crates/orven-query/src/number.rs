use crate::{ErrorCode, LanguageError, Span};
use orven_core::value::{Decimal, DocumentValue, FiniteFloat};

#[derive(Clone, Copy)]
pub enum NumericLiteral {
    Integer(i64),
    Unsigned(u64),
    Float(FiniteFloat),
    Decimal(Decimal),
    DurationMillis(u64),
}
impl NumericLiteral {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Integer(_) => "integer",
            Self::Unsigned(_) => "unsigned",
            Self::Float(_) => "float",
            Self::Decimal(_) => "decimal",
            Self::DurationMillis(_) => "duration",
        }
    }
    pub fn document_value(self) -> Option<DocumentValue> {
        Some(match self {
            Self::Integer(v) => DocumentValue::Integer(v),
            Self::Unsigned(v) => DocumentValue::Unsigned(v),
            Self::Float(v) => DocumentValue::Float(v),
            Self::Decimal(v) => DocumentValue::Decimal(v),
            Self::DurationMillis(_) => return None,
        })
    }
}
impl std::fmt::Debug for NumericLiteral {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NumericLiteral")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}
pub fn parse_numeric(text: &str) -> Result<NumericLiteral, LanguageError> {
    let span = Span::at(0, text.len());
    let invalid = || LanguageError::new(ErrorCode::InvalidNumber, span);
    if text.is_empty() || text.len() > 128 || text.starts_with('+') {
        return Err(invalid());
    }
    for (unit, factor) in [("ms", 1u64), ("s", 1000), ("m", 60_000)] {
        if let Some(value) = text.strip_suffix(unit) {
            let error = || LanguageError::new(ErrorCode::InvalidDuration, span);
            if !whole_digits(value) {
                return Err(error());
            }
            let value = value
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(factor))
                .filter(|n| (1..=86_400_000).contains(n))
                .ok_or_else(error)?;
            return Ok(NumericLiteral::DurationMillis(value));
        }
    }
    if let Some(value) = text.strip_suffix('u') {
        if !whole_digits(value) {
            return Err(invalid());
        }
        return value
            .parse()
            .map(NumericLiteral::Unsigned)
            .map_err(|_| invalid());
    }
    if let Some(value) = text.strip_suffix('d') {
        let negative = value.starts_with('-');
        let magnitude = value.strip_prefix('-').unwrap_or(value);
        let mut parts = magnitude.split('.');
        let whole = parts.next().ok_or_else(invalid)?;
        let fraction = parts.next();
        if !whole_digits(whole)
            || parts.next().is_some()
            || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid());
        }
        let scale = fraction.map_or(0, str::len);
        if scale > 38 {
            return Err(invalid());
        }
        let mut coefficient = String::new();
        coefficient.try_reserve_exact(value.len())?;
        if negative {
            coefficient.push('-');
        }
        coefficient.push_str(whole);
        if let Some(fraction) = fraction {
            coefficient.push_str(fraction);
        }
        let value = coefficient.parse::<i128>().map_err(|_| invalid())?;
        return Decimal::new(value, scale as u8)
            .map(NumericLiteral::Decimal)
            .map_err(|_| invalid());
    }
    let magnitude = text.strip_prefix('-').unwrap_or(text);
    let exponent = magnitude.find(['e', 'E']);
    let mantissa = exponent
        .and_then(|i| magnitude.get(..i))
        .unwrap_or(magnitude);
    let mut parts = mantissa.split('.');
    let whole = parts.next().ok_or_else(invalid)?;
    let fraction = parts.next();
    if !whole_digits(whole)
        || parts.next().is_some()
        || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(invalid());
    }
    if let Some(position) = exponent {
        let exponent = magnitude.get(position + 1..).ok_or_else(invalid)?;
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
    }
    if fraction.is_some() || exponent.is_some() {
        let number = text.parse::<f64>().map_err(|_| invalid())?;
        if number == 0.0 && mantissa.bytes().any(|b| matches!(b, b'1'..=b'9')) {
            return Err(invalid());
        }
        return FiniteFloat::new(number)
            .map(NumericLiteral::Float)
            .map_err(|_| invalid());
    }
    text.parse()
        .map(NumericLiteral::Integer)
        .map_err(|_| invalid())
}
fn whole_digits(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text.len() == 1 || !text.starts_with('0'))
}
