use std::collections::BTreeMap;

use orven_core::{
    clock::Timestamp,
    value::{Decimal, DocumentValue, FiniteFloat},
};

use crate::{
    ReferenceError, ScanRow,
    row::{MAX_ROW_BYTES, MAX_ROW_FIELDS, check_field},
};

struct Writer(Vec<u8>);
impl Writer {
    fn raw(&mut self, bytes: &[u8]) -> Result<(), ReferenceError> {
        if self
            .0
            .len()
            .checked_add(bytes.len())
            .is_none_or(|length| length > MAX_ROW_BYTES)
        {
            return Err(ReferenceError::Limit);
        }
        self.0.try_reserve(bytes.len())?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    fn blob(&mut self, bytes: &[u8]) -> Result<(), ReferenceError> {
        self.raw(&(bytes.len() as u32).to_le_bytes())?;
        self.raw(bytes)
    }
}
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn raw(&mut self, length: usize) -> Result<&'a [u8], ReferenceError> {
        let bytes = self.0.get(..length).ok_or(ReferenceError::Encoding)?;
        self.0 = self.0.get(length..).ok_or(ReferenceError::Encoding)?;
        Ok(bytes)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], ReferenceError> {
        self.raw(N)?
            .try_into()
            .map_err(|_| ReferenceError::Encoding)
    }
    fn blob(&mut self) -> Result<&'a [u8], ReferenceError> {
        let length = u32::from_le_bytes(self.array()?) as usize;
        self.raw(length)
    }
}
fn copy(bytes: &[u8]) -> Result<Vec<u8>, ReferenceError> {
    let mut result = Vec::new();
    result.try_reserve_exact(bytes.len())?;
    result.extend_from_slice(bytes);
    Ok(result)
}
fn text(bytes: &[u8]) -> Result<String, ReferenceError> {
    let value = std::str::from_utf8(bytes).map_err(|_| ReferenceError::Encoding)?;
    let mut result = String::new();
    result.try_reserve_exact(value.len())?;
    result.push_str(value);
    Ok(result)
}
impl ScanRow {
    pub fn encode(&self) -> Result<Vec<u8>, ReferenceError> {
        if self.fields.len() > MAX_ROW_FIELDS {
            return Err(ReferenceError::Limit);
        }
        let mut out = Writer(Vec::new());
        out.raw(b"ORVROW01")?;
        out.raw(&(self.fields.len() as u16).to_le_bytes())?;
        for (name, value) in &self.fields {
            check_field(name)?;
            out.raw(&(name.len() as u16).to_le_bytes())?;
            out.raw(name.as_bytes())?;
            match value {
                DocumentValue::Null => out.raw(&[0])?,
                DocumentValue::Boolean(value) => out.raw(&[1, u8::from(*value)])?,
                DocumentValue::Integer(value) => {
                    out.raw(&[2])?;
                    out.raw(&value.to_le_bytes())?;
                }
                DocumentValue::Unsigned(value) => {
                    out.raw(&[3])?;
                    out.raw(&value.to_le_bytes())?;
                }
                DocumentValue::Decimal(value) => {
                    out.raw(&[4, value.scale()])?;
                    out.raw(&value.coefficient().to_le_bytes())?;
                }
                DocumentValue::String(value) => {
                    out.raw(&[5])?;
                    out.blob(value.as_bytes())?;
                }
                DocumentValue::Binary(value) => {
                    out.raw(&[6])?;
                    out.blob(value)?;
                }
                DocumentValue::Timestamp(value) => {
                    out.raw(&[7])?;
                    out.raw(&value.unix_micros().to_le_bytes())?;
                }
                DocumentValue::Float(value) => {
                    out.raw(&[8])?;
                    out.raw(
                        &if value.get() == 0.0 {
                            0f64
                        } else {
                            value.get()
                        }
                        .to_bits()
                        .to_le_bytes(),
                    )?;
                }
                _ => return Err(ReferenceError::Unsupported),
            }
        }
        Ok(out.0)
    }
    pub fn decode(key: &[u8], bytes: &[u8]) -> Result<Self, ReferenceError> {
        if key.is_empty() || key.len() > 1024 || bytes.len() > MAX_ROW_BYTES {
            return Err(ReferenceError::Encoding);
        }
        let mut input = Reader(bytes);
        if input.raw(8)? != b"ORVROW01" {
            return Err(ReferenceError::Encoding);
        }
        let count = u16::from_le_bytes(input.array()?) as usize;
        if count > MAX_ROW_FIELDS {
            return Err(ReferenceError::Limit);
        }
        let mut fields = BTreeMap::<String, DocumentValue>::new();
        for _ in 0..count {
            let length = u16::from_le_bytes(input.array()?) as usize;
            let name = text(input.raw(length)?)?;
            check_field(&name)?;
            if fields
                .last_key_value()
                .is_some_and(|(previous, _)| previous >= &name)
            {
                return Err(ReferenceError::Encoding);
            }
            let value = match input.array::<1>()? {
                [0] => DocumentValue::Null,
                [1] => DocumentValue::Boolean(match input.array::<1>()? {
                    [0] => false,
                    [1] => true,
                    _ => return Err(ReferenceError::Encoding),
                }),
                [2] => DocumentValue::Integer(i64::from_le_bytes(input.array()?)),
                [3] => DocumentValue::Unsigned(u64::from_le_bytes(input.array()?)),
                [4] => {
                    let [scale] = input.array()?;
                    let coefficient = i128::from_le_bytes(input.array()?);
                    let value =
                        Decimal::new(coefficient, scale).map_err(|_| ReferenceError::Encoding)?;
                    if value.scale() != scale || value.coefficient() != coefficient {
                        return Err(ReferenceError::Encoding);
                    }
                    DocumentValue::Decimal(value)
                }
                [5] => DocumentValue::String(text(input.blob()?)?),
                [6] => DocumentValue::Binary(copy(input.blob()?)?),
                [7] => DocumentValue::Timestamp(Timestamp::from_unix_micros(i64::from_le_bytes(
                    input.array()?,
                ))),
                [8] => {
                    let bits = u64::from_le_bytes(input.array()?);
                    let number = f64::from_bits(bits);
                    if number == 0.0 && bits != 0 {
                        return Err(ReferenceError::Encoding);
                    }
                    DocumentValue::Float(
                        FiniteFloat::new(number).map_err(|_| ReferenceError::Encoding)?,
                    )
                }
                _ => return Err(ReferenceError::Unsupported),
            };
            fields.insert(name, value);
        }
        if !input.0.is_empty() {
            return Err(ReferenceError::Encoding);
        }
        Ok(Self {
            key: copy(key)?,
            fields,
        })
    }
}
