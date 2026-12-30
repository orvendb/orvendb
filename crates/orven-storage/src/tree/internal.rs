use std::collections::HashSet;
use std::fmt;

use orven_core::page::PageId;

use super::{TreeError, leaf::validate_key};
use crate::{
    PAGE_HEADER_BYTES, PagePayloadDecoder, PagePayloadEncoder, PageSizeCandidate, decode_page_id,
    encode_page_id,
};

pub const MAX_TREE_HEIGHT: u8 = 32;
const HEADER_BYTES: usize = 32;
const SLOT_BYTES: usize = 24;
const MAGIC: &[u8; 4] = b"ORVI";

#[derive(Clone, Copy)]
pub struct InternalSeparator<'a> {
    pub key: &'a [u8],
    pub right_child: PageId,
}

pub struct InternalRoute<'a> {
    pub child: PageId,
    pub lower_inclusive: Option<&'a [u8]>,
    pub upper_exclusive: Option<&'a [u8]>,
}

pub struct InternalNode<'a> {
    payload: &'a [u8],
    count: usize,
    height: u8,
    first_child: PageId,
}

impl<'a> InternalNode<'a> {
    pub fn route(&self, key: &[u8]) -> Result<InternalRoute<'a>, TreeError> {
        validate_key(key)?;
        let mut lower = 0;
        let mut upper = self.count;
        while lower < upper {
            let middle = lower + (upper - lower) / 2;
            if self.separator(middle)?.key <= key {
                lower = middle + 1;
            } else {
                upper = middle;
            }
        }
        let left = if lower == 0 {
            None
        } else {
            Some(self.separator(lower - 1)?)
        };
        let right = if lower == self.count {
            None
        } else {
            Some(self.separator(lower)?)
        };
        Ok(InternalRoute {
            child: left.map_or(self.first_child, |separator| separator.right_child),
            lower_inclusive: left.map(|separator| separator.key),
            upper_exclusive: right.map(|separator| separator.key),
        })
    }

    pub fn encode(
        height: u8,
        first_child: PageId,
        separators: &[InternalSeparator<'_>],
        page_size: PageSizeCandidate,
    ) -> Result<Vec<u8>, TreeError> {
        if !(2..=MAX_TREE_HEIGHT).contains(&height) {
            return Err(TreeError::InvalidHeight);
        }
        if separators.is_empty() {
            return Err(TreeError::MalformedInternal);
        }
        encode_page_id(first_child)?;
        let directory = HEADER_BYTES
            .checked_add(
                separators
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
        let mut children = HashSet::new();
        children.try_reserve(separators.len() + 1)?;
        children.insert(first_child.slot);
        for separator in separators {
            validate_key(separator.key)?;
            encode_page_id(separator.right_child)?;
            if previous.is_some_and(|key| key >= separator.key) {
                return Err(TreeError::KeyOrder);
            }
            if !children.insert(separator.right_child.slot) {
                return Err(TreeError::DuplicateChild);
            }
            previous = Some(separator.key);
            length = length
                .checked_add(separator.key.len())
                .ok_or(TreeError::PageFull)?;
        }
        if length > page_size.bytes() as usize - PAGE_HEADER_BYTES {
            return Err(TreeError::PageFull);
        }
        let mut payload = Vec::new();
        payload.try_reserve_exact(length)?;
        payload.resize(length, 0);
        let mut encoder = PagePayloadEncoder::new(&mut payload);
        encoder.write_bytes(MAGIC)?;
        encoder.write_u16(1)?;
        encoder.write_u16(separators.len() as u16)?;
        encoder.write_bytes(&[height])?;
        encoder.write_bytes(&[0; 7])?;
        encoder.write_bytes(&encode_page_id(first_child)?)?;
        let mut cursor = directory;
        for separator in separators {
            encoder.write_u16(cursor as u16)?;
            encoder.write_u16(separator.key.len() as u16)?;
            encoder.write_u32(0)?;
            encoder.write_bytes(&encode_page_id(separator.right_child)?)?;
            cursor += separator.key.len();
        }
        for separator in separators {
            encoder.write_bytes(separator.key)?;
        }
        Ok(payload)
    }

    pub fn decode(payload: &'a [u8]) -> Result<Self, TreeError> {
        if payload.len() < HEADER_BYTES || payload.len() > 16384 - PAGE_HEADER_BYTES {
            return Err(TreeError::MalformedInternal);
        }
        let mut decoder = PagePayloadDecoder::new(payload);
        if decoder.read_bytes(4)? != MAGIC {
            return Err(TreeError::MalformedInternal);
        }
        if decoder.read_u16()? != 1 {
            return Err(TreeError::UnsupportedVersion);
        }
        let count = usize::from(decoder.read_u16()?);
        let height = *decoder
            .read_bytes(1)?
            .first()
            .ok_or(TreeError::MalformedInternal)?;
        if count == 0
            || !(2..=MAX_TREE_HEIGHT).contains(&height)
            || decoder.read_bytes(7)?.iter().any(|byte| *byte != 0)
        {
            return Err(TreeError::MalformedInternal);
        }
        let first_child = decode_page_id(decoder.read_bytes(16)?)?;
        let directory = HEADER_BYTES
            .checked_add(
                count
                    .checked_mul(SLOT_BYTES)
                    .ok_or(TreeError::MalformedInternal)?,
            )
            .filter(|offset| *offset <= payload.len())
            .ok_or(TreeError::MalformedInternal)?;
        let node = Self {
            payload,
            count,
            height,
            first_child,
        };
        let mut cursor = directory;
        let mut previous: Option<&[u8]> = None;
        let mut children = HashSet::new();
        children.try_reserve(count + 1)?;
        children.insert(first_child.slot);
        for index in 0..count {
            let (start, separator) = node.read_separator(index)?;
            if start != cursor
                || validate_key(separator.key).is_err()
                || previous.is_some_and(|key| key >= separator.key)
                || !children.insert(separator.right_child.slot)
            {
                return Err(TreeError::MalformedInternal);
            }
            cursor = start + separator.key.len();
            previous = Some(separator.key);
        }
        if cursor != payload.len() {
            return Err(TreeError::MalformedInternal);
        }
        Ok(node)
    }

    pub fn height(&self) -> u8 {
        self.height
    }
    pub fn first_child(&self) -> PageId {
        self.first_child
    }
    pub fn separator_count(&self) -> usize {
        self.count
    }
    pub fn separator(&self, index: usize) -> Result<InternalSeparator<'a>, TreeError> {
        self.read_separator(index).map(|(_, separator)| separator)
    }

    fn read_separator(&self, index: usize) -> Result<(usize, InternalSeparator<'a>), TreeError> {
        if index >= self.count {
            return Err(TreeError::EntryIndex);
        }
        let start = HEADER_BYTES
            .checked_add(
                index
                    .checked_mul(SLOT_BYTES)
                    .ok_or(TreeError::MalformedInternal)?,
            )
            .ok_or(TreeError::MalformedInternal)?;
        let slot = self
            .payload
            .get(start..start + SLOT_BYTES)
            .ok_or(TreeError::MalformedInternal)?;
        let mut decoder = PagePayloadDecoder::new(slot);
        let offset = usize::from(decoder.read_u16()?);
        let length = usize::from(decoder.read_u16()?);
        if decoder.read_u32()? != 0 || offset < HEADER_BYTES + self.count * SLOT_BYTES {
            return Err(TreeError::MalformedInternal);
        }
        let child = decode_page_id(decoder.read_bytes(16)?)?;
        let end = offset
            .checked_add(length)
            .ok_or(TreeError::MalformedInternal)?;
        let key = self
            .payload
            .get(offset..end)
            .ok_or(TreeError::MalformedInternal)?;
        Ok((
            offset,
            InternalSeparator {
                key,
                right_child: child,
            },
        ))
    }
}

impl fmt::Debug for InternalNode<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InternalNode")
            .field("height", &self.height)
            .field("separators", &self.count)
            .finish_non_exhaustive()
    }
}
