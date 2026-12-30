use std::cmp::Ordering;
use std::fmt;

use orven_core::clock::Timestamp;
use orven_core::value::FiniteFloat;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum KeyType {
    Boolean = 1,
    Unsigned = 2,
    Integer = 3,
    Float = 4,
    Timestamp = 5,
    FixedBinary = 6,
}

impl KeyType {
    fn encoded_length(self) -> usize {
        match self {
            Self::Boolean => 2,
            Self::FixedBinary => 17,
            _ => 9,
        }
    }
}

#[derive(Clone, Copy)]
pub enum FixedKey {
    Boolean(bool),
    Unsigned(u64),
    Integer(i64),
    Float(FiniteFloat),
    Timestamp(Timestamp),
    FixedBinary([u8; 16]),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct OrderedKey {
    bytes: [u8; 17],
    kind: KeyType,
}

impl OrderedKey {
    pub fn encode(value: FixedKey) -> Self {
        match value {
            FixedKey::Boolean(value) => Self::from_bytes(KeyType::Boolean, &[u8::from(value)]),
            FixedKey::Unsigned(value) => Self::from_bytes(KeyType::Unsigned, &value.to_be_bytes()),
            FixedKey::Integer(value) => Self::from_bytes(
                KeyType::Integer,
                &((value as u64) ^ (1 << 63)).to_be_bytes(),
            ),
            FixedKey::Timestamp(value) => Self::from_bytes(
                KeyType::Timestamp,
                &((value.unix_micros() as u64) ^ (1 << 63)).to_be_bytes(),
            ),
            FixedKey::Float(value) => {
                let bits = if value.get() == 0.0 {
                    0
                } else {
                    value.get().to_bits()
                };
                let ordered = if bits & (1 << 63) != 0 {
                    !bits
                } else {
                    bits ^ (1 << 63)
                };
                Self::from_bytes(KeyType::Float, &ordered.to_be_bytes())
            }
            FixedKey::FixedBinary(value) => Self::from_bytes(KeyType::FixedBinary, &value),
        }
    }

    fn from_bytes(kind: KeyType, payload: &[u8]) -> Self {
        let mut bytes = [0; 17];
        for (destination, source) in bytes
            .iter_mut()
            .zip(std::iter::once(kind as u8).chain(payload.iter().copied()))
        {
            *destination = source;
        }
        Self { bytes, kind }
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.split_at(self.kind.encoded_length()).0
    }
    pub fn key_type(self) -> KeyType {
        self.kind
    }
}

impl Ord for OrderedKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_bytes().cmp(other.as_bytes())
    }
}
impl PartialOrd for OrderedKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl AsRef<[u8]> for OrderedKey {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}
impl fmt::Debug for OrderedKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OrderedKey")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
