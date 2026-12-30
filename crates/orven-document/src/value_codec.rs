use crate::{DocumentError, ValueFootprint, ValueLimits};
use orven_core::value::{Decimal, DocumentValue, FiniteFloat};

const MAGIC: &[u8; 8] = b"ORVDVAL1";
pub const OBJECT_KEY_ORDER: &str = "utf8-byte-ascending";
pub fn check_field_name(name: &str) -> Result<(), DocumentError> {
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        Err(DocumentError::TypeMismatch)
    } else {
        Ok(())
    }
}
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
        DocumentValue::Object(fields) => {
            if fields.len() > budget.limits.maximum_fields {
                return Err(DocumentError::Limit);
            }
            budget.add(4)?;
            for (name, value) in fields {
                check_field_name(name)?;
                budget.add(2 + name.len())?;
                measure_node(value, depth + 1, budget)?;
            }
            Ok(())
        }
        DocumentValue::Array(values) => {
            if values.len() > budget.limits.maximum_array_entries {
                return Err(DocumentError::Limit);
            }
            budget.add(4)?;
            for value in values {
                measure_node(value, depth + 1, budget)?;
            }
            Ok(())
        }
        DocumentValue::Timestamp(_) => budget.add(8),
        DocumentValue::Uuid(_) => budget.add(16),
        DocumentValue::Binary(value) => {
            if value.len() > budget.limits.maximum_binary_bytes {
                return Err(DocumentError::Limit);
            }
            budget.add(4 + value.len())
        }
        DocumentValue::Reference(value) => {
            for part in [
                value.store().as_str(),
                value.database().namespace.as_str(),
                value.database().database.as_str(),
                value.collection().as_str(),
                value.record().as_str(),
            ] {
                budget.add(2 + part.len())?;
            }
            Ok(())
        }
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
pub(crate) fn measure_object_fields(
    fields: &std::collections::BTreeMap<String, DocumentValue>,
    limits: ValueLimits,
) -> Result<ValueFootprint, DocumentError> {
    let mut budget = Budget::new(limits)?;
    budget.node(1)?;
    budget.add(4)?;
    if fields.len() > limits.maximum_fields {
        return Err(DocumentError::Limit);
    }
    for (name, value) in fields {
        check_field_name(name)?;
        budget.add(2 + name.len())?;
        measure_node(value, 2, &mut budget)?;
    }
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
        DocumentValue::Object(fields) => {
            out.push(8);
            out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            for (name, value) in fields {
                out.extend_from_slice(&(name.len() as u16).to_le_bytes());
                out.extend_from_slice(name.as_bytes());
                encode_node(value, out)?;
            }
        }
        DocumentValue::Array(values) => {
            out.push(9);
            out.extend_from_slice(&(values.len() as u32).to_le_bytes());
            for value in values {
                encode_node(value, out)?;
            }
        }
        DocumentValue::Timestamp(value) => {
            out.push(7);
            out.extend_from_slice(&value.unix_micros().to_le_bytes())
        }
        DocumentValue::Uuid(value) => {
            out.push(10);
            out.extend_from_slice(&value.to_bytes())
        }
        DocumentValue::Binary(value) => {
            out.push(11);
            out.extend_from_slice(&(value.len() as u32).to_le_bytes());
            out.extend_from_slice(value)
        }
        DocumentValue::Reference(value) => {
            out.push(12);
            for part in [
                value.store().as_str(),
                value.database().namespace.as_str(),
                value.database().database.as_str(),
                value.collection().as_str(),
                value.record().as_str(),
            ] {
                out.extend_from_slice(&(part.len() as u16).to_le_bytes());
                out.extend_from_slice(part.as_bytes());
            }
        }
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
            [8] => {
                let count = u32::from_le_bytes(self.array()?) as usize;
                if count > self.budget.limits.maximum_fields {
                    return Err(DocumentError::Limit);
                }
                self.budget.add(4)?;
                let mut fields = std::collections::BTreeMap::new();
                let mut previous: Option<&str> = None;
                for _ in 0..count {
                    let length = u16::from_le_bytes(self.array()?) as usize;
                    self.budget.add(2 + length)?;
                    let name = std::str::from_utf8(self.raw(length)?)
                        .map_err(|_| DocumentError::Encoding)?;
                    check_field_name(name).map_err(|_| DocumentError::Encoding)?;
                    if previous.is_some_and(|previous| previous >= name) {
                        return Err(DocumentError::Encoding);
                    }
                    previous = Some(name);
                    let value = self.node(depth + 1, build)?;
                    if build {
                        let mut owned = String::new();
                        owned.try_reserve_exact(name.len())?;
                        owned.push_str(name);
                        fields.insert(owned, value.ok_or(DocumentError::Encoding)?);
                    }
                }
                if build {
                    Some(DocumentValue::Object(fields))
                } else {
                    None
                }
            }
            [9] => {
                let count = u32::from_le_bytes(self.array()?) as usize;
                if count > self.budget.limits.maximum_array_entries
                    || count
                        > self
                            .budget
                            .limits
                            .maximum_nodes
                            .saturating_sub(self.budget.nodes)
                {
                    return Err(DocumentError::Limit);
                }
                self.budget.add(4)?;
                let mut values = Vec::new();
                if build {
                    values.try_reserve_exact(count)?;
                }
                for _ in 0..count {
                    let value = self.node(depth + 1, build)?;
                    if build {
                        values.push(value.ok_or(DocumentError::Encoding)?);
                    }
                }
                if build {
                    Some(DocumentValue::Array(values))
                } else {
                    None
                }
            }
            [7] => {
                self.budget.add(8)?;
                Some(DocumentValue::Timestamp(
                    orven_core::clock::Timestamp::from_unix_micros(i64::from_le_bytes(
                        self.array()?,
                    )),
                ))
            }
            [10] => {
                self.budget.add(16)?;
                Some(DocumentValue::Uuid(orven_core::Uuid::from_bytes(
                    self.array()?,
                )))
            }
            [11] => {
                let length = u32::from_le_bytes(self.array()?) as usize;
                if length > self.budget.limits.maximum_binary_bytes {
                    return Err(DocumentError::Limit);
                }
                self.budget.add(4 + length)?;
                let raw = self.raw(length)?;
                if build {
                    let mut bytes = Vec::new();
                    bytes.try_reserve_exact(raw.len())?;
                    bytes.extend_from_slice(raw);
                    Some(DocumentValue::Binary(bytes))
                } else {
                    None
                }
            }
            [12] => {
                let mut parts = [""; 5];
                for part in &mut parts {
                    let length = u16::from_le_bytes(self.array()?) as usize;
                    if length == 0 || length > 128 {
                        return Err(DocumentError::Encoding);
                    }
                    self.budget.add(2 + length)?;
                    *part = std::str::from_utf8(self.raw(length)?)
                        .map_err(|_| DocumentError::Encoding)?;
                }
                let [store, namespace, database, collection, record] = parts;
                let reference = orven_core::RecordReference::parse_parts(
                    store, namespace, database, collection, record,
                )
                .map_err(|_| DocumentError::Encoding)?;
                if build {
                    Some(DocumentValue::Reference(Box::new(reference)))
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
