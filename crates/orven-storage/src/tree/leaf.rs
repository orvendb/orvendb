use std::fmt;
use std::ops::Range;

use super::{OVERFLOW_DESCRIPTOR_BYTES, OverflowDescriptor, TreeError};
use crate::{PAGE_HEADER_BYTES, PagePayloadDecoder, PagePayloadEncoder, PageSizeCandidate};

pub const MAX_KEY_BYTES: usize = 1024;
const HEADER_BYTES: usize = 16;
const SLOT_BYTES: usize = 16;
const MAGIC: &[u8; 4] = b"ORVL";

#[derive(Clone, Copy)]
pub enum LeafValue<'a> {
    Inline(&'a [u8]),
    Overflow(OverflowDescriptor),
}

impl LeafValue<'_> {
    fn encoded_length(self) -> usize {
        match self {
            Self::Inline(bytes) => bytes.len(),
            Self::Overflow(_) => OVERFLOW_DESCRIPTOR_BYTES,
        }
    }
}

#[derive(Clone, Copy)]
pub struct LeafEntry<'a> {
    pub key: &'a [u8],
    pub value: LeafValue<'a>,
}

impl<'a> LeafEntry<'a> {
    pub fn overflow(key: &'a [u8], value: OverflowDescriptor) -> Self {
        Self {
            key,
            value: LeafValue::Overflow(value),
        }
    }

    pub fn inline(key: &'a [u8], value: &'a [u8]) -> Self {
        Self {
            key,
            value: LeafValue::Inline(value),
        }
    }
}

pub struct LeafNode<'a> {
    payload: &'a [u8],
    count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafSearch {
    Found(usize),
    InsertAt(usize),
}

struct LeafSlot {
    key: Range<usize>,
    value: Range<usize>,
    kind: u8,
}

pub(crate) fn validate_key(key: &[u8]) -> Result<(), TreeError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(TreeError::InvalidKey);
    }
    Ok(())
}

impl<'a> LeafNode<'a> {
    pub fn search(&self, key: &[u8]) -> Result<LeafSearch, TreeError> {
        validate_key(key)?;
        let mut lower = 0;
        let mut upper = self.count;
        while lower < upper {
            let middle = lower + (upper - lower) / 2;
            match self.entry(middle)?.key.cmp(key) {
                std::cmp::Ordering::Equal => return Ok(LeafSearch::Found(middle)),
                std::cmp::Ordering::Less => lower = middle + 1,
                std::cmp::Ordering::Greater => upper = middle,
            }
        }
        Ok(LeafSearch::InsertAt(lower))
    }

    pub fn encode(
        entries: &[LeafEntry<'_>],
        page_size: PageSizeCandidate,
    ) -> Result<Vec<u8>, TreeError> {
        let directory = HEADER_BYTES
            .checked_add(
                entries
                    .len()
                    .checked_mul(SLOT_BYTES)
                    .ok_or(TreeError::PageFull)?,
            )
            .ok_or(TreeError::PageFull)?;
        if directory > page_size.bytes() as usize - PAGE_HEADER_BYTES {
            return Err(TreeError::PageFull);
        }
        let mut length = directory;
        let mut previous: Option<&[u8]> = None;
        for entry in entries {
            validate_key(entry.key)?;
            if let LeafValue::Overflow(descriptor) = entry.value {
                descriptor.check_page_size(page_size)?;
            }
            if previous.is_some_and(|key| key >= entry.key) {
                return Err(TreeError::KeyOrder);
            }
            previous = Some(entry.key);
            length = length
                .checked_add(entry.key.len())
                .and_then(|size| size.checked_add(entry.value.encoded_length()))
                .ok_or(TreeError::PageFull)?;
        }
        if length > page_size.bytes() as usize - PAGE_HEADER_BYTES
            || entries.len() > u16::MAX as usize
        {
            return Err(TreeError::PageFull);
        }
        let mut payload = Vec::new();
        payload.try_reserve_exact(length)?;
        payload.resize(length, 0);
        let mut encoder = PagePayloadEncoder::new(&mut payload);
        encoder.write_bytes(MAGIC)?;
        encoder.write_u16(1)?;
        encoder.write_u16(entries.len() as u16)?;
        encoder.write_u32(directory as u32)?;
        encoder.write_u32(length as u32)?;
        let mut cursor = directory;
        for entry in entries {
            encoder.write_u16(cursor as u16)?;
            encoder.write_u16(entry.key.len() as u16)?;
            cursor += entry.key.len();
            encoder.write_u16(cursor as u16)?;
            encoder.write_u16(entry.value.encoded_length() as u16)?;
            encoder.write_bytes(&[match entry.value {
                LeafValue::Inline(_) => 0,
                LeafValue::Overflow(_) => 1,
            }])?;
            encoder.write_bytes(&[0; 7])?;
            cursor += entry.value.encoded_length();
        }
        for entry in entries {
            encoder.write_bytes(entry.key)?;
            match entry.value {
                LeafValue::Inline(value) => encoder.write_bytes(value)?,
                LeafValue::Overflow(descriptor) => encoder.write_bytes(&descriptor.encode()?)?,
            }
        }
        Ok(payload)
    }

    pub fn decode(payload: &'a [u8]) -> Result<Self, TreeError> {
        if payload.len() < HEADER_BYTES || payload.len() > 16384 - PAGE_HEADER_BYTES {
            return Err(TreeError::MalformedLeaf);
        }
        let mut decoder = PagePayloadDecoder::new(payload);
        if decoder.read_bytes(4)? != MAGIC {
            return Err(TreeError::MalformedLeaf);
        }
        if decoder.read_u16()? != 1 {
            return Err(TreeError::UnsupportedVersion);
        }
        let count = usize::from(decoder.read_u16()?);
        let directory = HEADER_BYTES
            .checked_add(
                count
                    .checked_mul(SLOT_BYTES)
                    .ok_or(TreeError::MalformedLeaf)?,
            )
            .ok_or(TreeError::MalformedLeaf)?;
        if decoder.read_u32()? as usize != directory
            || decoder.read_u32()? as usize != payload.len()
            || directory > payload.len()
        {
            return Err(TreeError::MalformedLeaf);
        }
        let node = Self { payload, count };
        let mut cursor = directory;
        let mut previous: Option<&[u8]> = None;
        for index in 0..count {
            let slot = node.slot(index)?;
            if slot.key.start != cursor || slot.value.start != slot.key.end {
                return Err(TreeError::MalformedLeaf);
            }
            let entry = node.entry(index)?;
            if validate_key(entry.key).is_err() || previous.is_some_and(|key| key >= entry.key) {
                return Err(TreeError::MalformedLeaf);
            }
            previous = Some(entry.key);
            cursor = slot.value.end;
        }
        if cursor != payload.len() {
            return Err(TreeError::MalformedLeaf);
        }
        Ok(node)
    }

    pub fn entry_count(&self) -> usize {
        self.count
    }

    pub fn entry(&self, index: usize) -> Result<LeafEntry<'a>, TreeError> {
        let slot = self.slot(index)?;
        let bytes = self
            .payload
            .get(slot.value)
            .ok_or(TreeError::MalformedLeaf)?;
        let value = match slot.kind {
            0 => LeafValue::Inline(bytes),
            1 => LeafValue::Overflow(OverflowDescriptor::decode(bytes)?),
            _ => return Err(TreeError::UnsupportedValueKind),
        };
        Ok(LeafEntry {
            key: self.payload.get(slot.key).ok_or(TreeError::MalformedLeaf)?,
            value,
        })
    }

    fn slot(&self, index: usize) -> Result<LeafSlot, TreeError> {
        if index >= self.count {
            return Err(TreeError::EntryIndex);
        }
        let start = HEADER_BYTES
            .checked_add(
                index
                    .checked_mul(SLOT_BYTES)
                    .ok_or(TreeError::MalformedLeaf)?,
            )
            .ok_or(TreeError::MalformedLeaf)?;
        let slot = self
            .payload
            .get(start..start + SLOT_BYTES)
            .ok_or(TreeError::MalformedLeaf)?;
        let mut decoder = PagePayloadDecoder::new(slot);
        let key_start = usize::from(decoder.read_u16()?);
        let key_length = usize::from(decoder.read_u16()?);
        let value_start = usize::from(decoder.read_u16()?);
        let value_length = usize::from(decoder.read_u16()?);
        let kind = *decoder
            .read_bytes(1)?
            .first()
            .ok_or(TreeError::MalformedLeaf)?;
        if decoder.read_bytes(7)?.iter().any(|byte| *byte != 0) {
            return Err(TreeError::MalformedLeaf);
        }
        let key_end = key_start
            .checked_add(key_length)
            .filter(|end| *end <= self.payload.len())
            .ok_or(TreeError::MalformedLeaf)?;
        let value_end = value_start
            .checked_add(value_length)
            .filter(|end| *end <= self.payload.len())
            .ok_or(TreeError::MalformedLeaf)?;
        if key_start < HEADER_BYTES + self.count * SLOT_BYTES || value_start < key_end {
            return Err(TreeError::MalformedLeaf);
        }
        Ok(LeafSlot {
            key: key_start..key_end,
            value: value_start..value_end,
            kind,
        })
    }
}

impl fmt::Debug for LeafNode<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LeafNode")
            .field("entries", &self.count)
            .finish_non_exhaustive()
    }
}
