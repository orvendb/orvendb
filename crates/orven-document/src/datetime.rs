use crate::DocumentError;
use orven_core::clock::Timestamp;

pub const TIMESTAMP_TEXT_FORMAT: &str =
    "UTC Gregorian years 0001-9999, RFC3339 Z, at most six fractional digits, no leap seconds";
fn before_year(year: i64) -> i64 {
    let previous = year - 1;
    previous * 365 + previous / 4 - previous / 100 + previous / 400
}
fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
fn month_offset(year: i64, month: usize) -> Result<i64, DocumentError> {
    let days = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    Ok(*days
        .get(month.checked_sub(1).ok_or(DocumentError::TypeMismatch)?)
        .ok_or(DocumentError::TypeMismatch)?
        + i64::from(month > 2 && leap(year)))
}
fn digits(text: &[u8]) -> Result<i64, DocumentError> {
    text.iter().try_fold(0i64, |value, byte| {
        if byte.is_ascii_digit() {
            Ok(value * 10 + i64::from(*byte - b'0'))
        } else {
            Err(DocumentError::TypeMismatch)
        }
    })
}
pub fn parse_utc_timestamp(text: &str) -> Result<Timestamp, DocumentError> {
    let bytes = text.as_bytes();
    if !(20..=27).contains(&bytes.len()) || bytes.last() != Some(&b'Z') {
        return Err(DocumentError::TypeMismatch);
    }
    for (index, expected) in [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')] {
        if bytes.get(index) != Some(&expected) {
            return Err(DocumentError::TypeMismatch);
        }
    }
    let part = |start, end| digits(bytes.get(start..end).ok_or(DocumentError::TypeMismatch)?);
    let year = part(0, 4)?;
    let month = usize::try_from(part(5, 7)?).map_err(|_| DocumentError::TypeMismatch)?;
    let day = part(8, 10)?;
    let hour = part(11, 13)?;
    let minute = part(14, 16)?;
    let second = part(17, 19)?;
    if !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(DocumentError::TypeMismatch);
    }
    let offset = month_offset(year, month)?;
    let next = if month == 12 {
        before_year(year + 1) - before_year(year)
    } else {
        month_offset(year, month + 1)?
    };
    if day < 1 || day > next - offset {
        return Err(DocumentError::TypeMismatch);
    }
    let fraction = if bytes.len() == 20 {
        0
    } else {
        if bytes.get(19) != Some(&b'.') {
            return Err(DocumentError::TypeMismatch);
        }
        let fraction = bytes
            .get(20..bytes.len() - 1)
            .ok_or(DocumentError::TypeMismatch)?;
        if fraction.is_empty() || fraction.len() > 6 {
            return Err(DocumentError::TypeMismatch);
        }
        digits(fraction)? * 10i64.pow((6 - fraction.len()) as u32)
    };
    let days = before_year(year) - before_year(1970) + offset + day - 1;
    Ok(Timestamp::from_unix_micros(
        (days * 86400 + hour * 3600 + minute * 60 + second) * 1_000_000 + fraction,
    ))
}
pub fn format_utc_timestamp(value: Timestamp) -> Result<String, DocumentError> {
    let micros = value.unix_micros();
    let seconds = micros.div_euclid(1_000_000);
    let fraction = micros.rem_euclid(1_000_000);
    let days = seconds.div_euclid(86400) + before_year(1970);
    if days < 0 || days >= before_year(10000) {
        return Err(DocumentError::TypeMismatch);
    }
    let mut lower = 1i64;
    let mut upper = 10000i64;
    while lower + 1 < upper {
        let middle = (lower + upper) / 2;
        if before_year(middle) <= days {
            lower = middle
        } else {
            upper = middle
        }
    }
    let mut month = 1usize;
    while month < 12 && month_offset(lower, month + 1)? <= days - before_year(lower) {
        month += 1;
    }
    let day = days - before_year(lower) - month_offset(lower, month)? + 1;
    let time = seconds.rem_euclid(86400);
    let suffix = if fraction == 0 {
        String::new()
    } else {
        format!(".{fraction:06}").trim_end_matches('0').to_owned()
    };
    Ok(format!(
        "{lower:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{suffix}Z",
        time / 3600,
        (time / 60) % 60,
        time % 60
    ))
}
pub fn timestamp_order_key(value: Timestamp) -> [u8; 8] {
    (value.unix_micros() as u64 ^ (1u64 << 63)).to_be_bytes()
}
