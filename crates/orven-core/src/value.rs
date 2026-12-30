use std::collections::BTreeMap;
use std::fmt;

use crate::clock::Timestamp;
use crate::{Error, ErrorKind, Result};

#[derive(Clone, Copy, PartialEq)]
pub struct FiniteFloat(f64);

impl FiniteFloat {
    pub fn new(value: f64) -> Result<Self> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err(Error::new(ErrorKind::InvalidInput))
        }
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

impl fmt::Debug for FiniteFloat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FiniteFloat([redacted])")
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Decimal {
    coefficient: i128,
    scale: u8,
}

impl Decimal {
    pub fn new(mut coefficient: i128, mut scale: u8) -> Result<Self> {
        if scale > 38 {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        while scale > 0 && coefficient % 10 == 0 {
            coefficient /= 10;
            scale -= 1;
        }
        Ok(Self { coefficient, scale })
    }

    pub const fn coefficient(self) -> i128 {
        self.coefficient
    }

    pub const fn scale(self) -> u8 {
        self.scale
    }
}

impl fmt::Debug for Decimal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Decimal([redacted])")
    }
}

#[derive(Clone, PartialEq)]
pub enum DocumentValue {
    Null,
    Boolean(bool),
    Integer(i64),
    Unsigned(u64),
    Float(FiniteFloat),
    Decimal(Decimal),
    String(String),
    Binary(Vec<u8>),
    Timestamp(Timestamp),
    Uuid(crate::Uuid),
    Reference(Box<crate::RecordReference>),
    Array(Vec<DocumentValue>),
    Object(BTreeMap<String, DocumentValue>),
}

impl DocumentValue {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean(_) => "boolean",
            Self::Integer(_) => "integer",
            Self::Unsigned(_) => "unsigned",
            Self::Float(_) => "float",
            Self::Decimal(_) => "decimal",
            Self::String(_) => "string",
            Self::Binary(_) => "binary",
            Self::Timestamp(_) => "timestamp",
            Self::Uuid(_) => "uuid",
            Self::Reference(_) => "reference",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        }
    }

    pub fn field(&self, name: &str) -> FieldValue<'_> {
        match self {
            Self::Object(fields) => fields
                .get(name)
                .map_or(FieldValue::Missing, FieldValue::Present),
            _ => FieldValue::Missing,
        }
    }
}

impl fmt::Debug for DocumentValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DocumentValue")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldValue<'a> {
    Missing,
    Present(&'a DocumentValue),
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
