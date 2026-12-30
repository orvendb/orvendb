use crate::{DocumentError, ValueFootprint, ValueLimits};
use orven_core::value::{Decimal, DocumentValue, FiniteFloat};

const MAGIC: &[u8; 8] = b"ORVDVAL1";
struct Budget {
    limits: ValueLimits,
    bytes: usize,
    nodes: usize,
    depth: usize,
}
impl Budget {
    fn new(limits: ValueLimits) -> Result<Self, DocumentError> {
        limits.validate()?;
        Ok(Self {
            limits,
            bytes: 8,
            nodes: 0,
            depth: 0,
        })
    }
    fn node(&mut self, depth: usize) -> Result<(), DocumentError> {
        self.nodes = self.nodes.checked_add(1).ok_or(DocumentError::Limit)?;
        self.depth = self.depth.max(depth);
        if depth > self.limits.maximum_depth || self.nodes > self.limits.maximum_nodes {
            return Err(DocumentError::Limit);
        }
        self.add(1)
    }
    fn add(&mut self, bytes: usize) -> Result<(), DocumentError> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= self.limits.maximum_bytes)
            .ok_or(DocumentError::Limit)?;
        if self
            .bytes
            .saturating_mul(2)
            .saturating_add(self.nodes.saturating_mul(128))
            > self.limits.maximum_working_bytes
        {
            return Err(DocumentError::Limit);
        }
        Ok(())
    }
    fn finish(self) -> ValueFootprint {
        ValueFootprint {
            encoded_bytes: self.bytes,
            nodes: self.nodes,
            depth: self.depth,
            estimated_memory_bytes: self.bytes * 2 + self.nodes * 128,
        }
    }
}
fn measure_node(
    value: &DocumentValue,
    depth: usize,
    budget: &mut Budget,
) -> Result<(), DocumentError> {
    budget.node(depth)?;
    match value {
        DocumentValue::Null => Ok(()),
        DocumentValue::Boolean(_) => budget.add(1),
        DocumentValue::Integer(_) | DocumentValue::Unsigned(_) | DocumentValue::Float(_) => {
            budget.add(8)
        }
        DocumentValue::Decimal(_) => budget.add(17),
        DocumentValue::String(value) => {
            if value.len() > budget.limits.maximum_string_bytes {
                return Err(DocumentError::Limit);
            }
            budget.add(4 + value.len())
        }
        _ => Err(DocumentError::Unsupported),
    }
}
pub fn measure_value(
    value: &DocumentValue,
    limits: ValueLimits,
) -> Result<ValueFootprint, DocumentError> {
    let mut budget = Budget::new(limits)?;
    measure_node(value, 1, &mut budget)?;
    Ok(budget.finish())
}
fn encode_node(value: &DocumentValue, out: &mut Vec<u8>) -> Result<(), DocumentError> {
    match value {
        DocumentValue::Null => out.push(0),
        DocumentValue::Boolean(value) => out.extend_from_slice(&[1, u8::from(*value)]),
        DocumentValue::Integer(value) => {
            out.push(2);
            out.extend_from_slice(&value.to_le_bytes())
        }
        DocumentValue::Unsigned(value) => {
            out.push(3);
            out.extend_from_slice(&value.to_le_bytes())
        }
        DocumentValue::Float(value) => {
            out.push(4);
            let number = if value.get() == 0.0 { 0.0 } else { value.get() };
            out.extend_from_slice(&number.to_bits().to_le_bytes())
        }
        DocumentValue::Decimal(value) => {
            out.extend_from_slice(&[5, value.scale()]);
            out.extend_from_slice(&value.coefficient().to_le_bytes())
        }
        DocumentValue::String(value) => {
            out.push(6);
            out.extend_from_slice(&(value.len() as u32).to_le_bytes());
            out.extend_from_slice(value.as_bytes())
        }
        _ => return Err(DocumentError::Unsupported),
    }
    Ok(())
}
pub fn encode_value(value: &DocumentValue, limits: ValueLimits) -> Result<Vec<u8>, DocumentError> {
    let footprint = measure_value(value, limits)?;
    let mut out = Vec::new();
    out.try_reserve_exact(footprint.encoded_bytes)?;
    out.extend_from_slice(MAGIC);
    encode_node(value, &mut out)?;
    Ok(out)
}
struct Input<'a> {
    bytes: &'a [u8],
    budget: Budget,
}
impl<'a> Input<'a> {
    fn raw(&mut self, count: usize) -> Result<&'a [u8], DocumentError> {
        let value = self.bytes.get(..count).ok_or(DocumentError::Encoding)?;
        self.bytes = self.bytes.get(count..).ok_or(DocumentError::Encoding)?;
        Ok(value)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], DocumentError> {
        self.raw(N)?.try_into().map_err(|_| DocumentError::Encoding)
    }
    fn node(&mut self, depth: usize, build: bool) -> Result<Option<DocumentValue>, DocumentError> {
        self.budget.node(depth)?;
        let value = match self.array::<1>()? {
            [0] => Some(DocumentValue::Null),
            [1] => {
                self.budget.add(1)?;
                Some(DocumentValue::Boolean(match self.array::<1>()? {
                    [0] => false,
                    [1] => true,
                    _ => return Err(DocumentError::Encoding),
                }))
            }
            [2] => {
                self.budget.add(8)?;
                Some(DocumentValue::Integer(i64::from_le_bytes(self.array()?)))
            }
            [3] => {
                self.budget.add(8)?;
                Some(DocumentValue::Unsigned(u64::from_le_bytes(self.array()?)))
            }
            [4] => {
                self.budget.add(8)?;
                let bits = u64::from_le_bytes(self.array()?);
                let value = f64::from_bits(bits);
                if !value.is_finite() || (value == 0.0 && bits != 0) {
                    return Err(DocumentError::Encoding);
                }
                Some(DocumentValue::Float(FiniteFloat::new(value)?))
            }
            [5] => {
                self.budget.add(17)?;
                let [scale] = self.array()?;
                let coefficient = i128::from_le_bytes(self.array()?);
                let value =
                    Decimal::new(coefficient, scale).map_err(|_| DocumentError::Encoding)?;
                if value.coefficient() != coefficient || value.scale() != scale {
                    return Err(DocumentError::Encoding);
                }
                Some(DocumentValue::Decimal(value))
            }
            [6] => {
                let length = u32::from_le_bytes(self.array()?) as usize;
                if length > self.budget.limits.maximum_string_bytes {
                    return Err(DocumentError::Limit);
                }
                self.budget.add(4 + length)?;
                let text =
                    std::str::from_utf8(self.raw(length)?).map_err(|_| DocumentError::Encoding)?;
                if build {
                    let mut value = String::new();
                    value.try_reserve_exact(text.len())?;
                    value.push_str(text);
                    Some(DocumentValue::String(value))
                } else {
                    None
                }
            }
            _ => return Err(DocumentError::Encoding),
        };
        Ok(if build { value } else { None })
    }
}
fn read_value(
    bytes: &[u8],
    limits: ValueLimits,
    build: bool,
) -> Result<(Option<DocumentValue>, ValueFootprint), DocumentError> {
    limits.validate()?;
    if bytes.len() > limits.maximum_bytes {
        return Err(DocumentError::Limit);
    }
    let mut input = Input {
        bytes,
        budget: Budget::new(limits)?,
    };
    if input.raw(8)? != MAGIC {
        return Err(DocumentError::Version);
    }
    let value = input.node(1, build)?;
    if !input.bytes.is_empty() {
        return Err(DocumentError::Encoding);
    }
    Ok((value, input.budget.finish()))
}
pub fn inspect_encoded_value(
    bytes: &[u8],
    limits: ValueLimits,
) -> Result<ValueFootprint, DocumentError> {
    Ok(read_value(bytes, limits, false)?.1)
}
pub fn decode_value(bytes: &[u8], limits: ValueLimits) -> Result<DocumentValue, DocumentError> {
    inspect_encoded_value(bytes, limits)?;
    read_value(bytes, limits, true)?
        .0
        .ok_or(DocumentError::Encoding)
}
