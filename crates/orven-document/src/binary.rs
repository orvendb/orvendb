use crate::{DocumentError, ValueLimits};

pub const BINARY_JSON_REPRESENTATION: &str =
    "{\"type\":\"binary\",\"value\":\"lowercase hexadecimal\"}";
pub fn binary_hex(bytes: &[u8], limits: ValueLimits) -> Result<String, DocumentError> {
    limits.validate()?;
    if bytes.len() > limits.maximum_binary_bytes
        || bytes.len().saturating_mul(2) > limits.maximum_working_bytes
    {
        return Err(DocumentError::Limit);
    }
    let mut text = String::new();
    text.try_reserve_exact(bytes.len() * 2)?;
    for byte in bytes {
        for digit in [byte >> 4, byte & 15] {
            text.push(char::from(if digit < 10 {
                b'0' + digit
            } else {
                b'a' + digit - 10
            }));
        }
    }
    Ok(text)
}
pub fn decode_binary_hex(text: &str, limits: ValueLimits) -> Result<Vec<u8>, DocumentError> {
    limits.validate()?;
    if !text.len().is_multiple_of(2) {
        return Err(DocumentError::Encoding);
    }
    let length = text.len() / 2;
    if length > limits.maximum_binary_bytes || length > limits.maximum_working_bytes {
        return Err(DocumentError::Limit);
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(DocumentError::Encoding),
    };
    for byte in text.bytes() {
        nibble(byte)?;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length)?;
    for pair in text.as_bytes().chunks_exact(2) {
        let [high, low] = pair else {
            return Err(DocumentError::Encoding);
        };
        bytes.push(nibble(*high)? * 16 + nibble(*low)?);
    }
    Ok(bytes)
}
