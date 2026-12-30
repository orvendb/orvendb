use crate::{Direction, IndexError, IndexField};
use orven_core::value::DocumentValue as V;

pub fn prefix_successor(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = prefix.to_vec();
    let position = bytes.iter().rposition(|byte| *byte != 255)?;
    *bytes.get_mut(position)? += 1;
    bytes.truncate(position + 1);
    Some(bytes)
}
fn escaped(out: &mut Vec<u8>, bytes: &[u8]) {
    for byte in bytes {
        if *byte == 0 {
            out.extend_from_slice(&[0, 255]);
        } else {
            out.push(*byte);
        }
    }
    out.extend_from_slice(&[0, 0]);
}
pub fn component(field: &IndexField, value: Option<&V>) -> Result<Vec<u8>, IndexError> {
    let mut out = Vec::new();
    match value {
        None => out.push(0),
        Some(V::Null) => out.push(1),
        Some(value) => {
            if value.kind() != field.kind.label() {
                return Err(IndexError::Type);
            }
            out.push(2);
            match value {
                V::Boolean(v) => out.push(u8::from(*v)),
                V::Integer(v) => out.extend_from_slice(&((*v as u64) ^ (1 << 63)).to_be_bytes()),
                V::Unsigned(v) => out.extend_from_slice(&v.to_be_bytes()),
                V::Float(v) => {
                    let bits = if v.get() == 0.0 { 0 } else { v.get().to_bits() };
                    out.extend_from_slice(
                        &(if bits >> 63 != 0 {
                            !bits
                        } else {
                            bits ^ (1 << 63)
                        })
                        .to_be_bytes(),
                    );
                }
                V::Timestamp(v) => {
                    out.extend_from_slice(&((v.unix_micros() as u64) ^ (1 << 63)).to_be_bytes())
                }
                V::Uuid(v) => out.extend_from_slice(&v.to_bytes()),
                V::String(v) => {
                    if v.len() > 768 {
                        return Err(IndexError::Limit);
                    }
                    escaped(&mut out, v.as_bytes());
                }
                V::Binary(v) => {
                    if v.len() > 768 {
                        return Err(IndexError::Limit);
                    }
                    escaped(&mut out, v);
                }
                V::Decimal(v) => {
                    let coefficient = v.coefficient();
                    if coefficient == 0 {
                        out.push(1);
                    } else {
                        let negative = coefficient < 0;
                        out.push(if negative { 0 } else { 2 });
                        let digits = coefficient.unsigned_abs().to_string();
                        let exponent = (digits.len() as i16 - i16::from(v.scale()) + 64) as u8;
                        let encoded = std::iter::once(exponent)
                            .chain(digits.bytes())
                            .chain(std::iter::repeat_n(b'0', 39 - digits.len()));
                        out.extend(encoded.map(|byte| if negative { !byte } else { byte }));
                    }
                }
                V::Reference(v) => {
                    for part in [
                        v.store().as_str(),
                        v.database().namespace.as_str(),
                        v.database().database.as_str(),
                        v.collection().as_str(),
                        v.record().as_str(),
                    ] {
                        escaped(&mut out, part.as_bytes());
                    }
                }
                _ => return Err(IndexError::Type),
            }
        }
    }
    if out.len() > 768 {
        return Err(IndexError::Limit);
    }
    if field.direction == Direction::Descending {
        for byte in &mut out {
            *byte = !*byte;
        }
    }
    Ok(out)
}
