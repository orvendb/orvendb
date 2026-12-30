use orven_core::page::PageId;

use crate::{PageError, PageSizeCandidate, decode_page_id, encode_page_id};

pub const PAGE_HEADER_BYTES: usize = 64;
const MAGIC: &[u8; 8] = b"ORVPAGE\0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum PageType {
    Internal = 1,
    Leaf = 2,
    Overflow = 3,
    Catalog = 4,
    Allocator = 5,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageHeader {
    id: PageId,
    type_tag: u8,
    payload_length: u32,
    payload_offset: u32,
}

impl PageHeader {
    pub fn new(id: PageId, page_type: PageType, payload_length: u32) -> Result<Self, PageError> {
        encode_page_id(id)?;
        Ok(Self {
            id,
            type_tag: page_type as u8,
            payload_length,
            payload_offset: PAGE_HEADER_BYTES as u32,
        })
    }

    pub fn id(self) -> PageId {
        self.id
    }

    pub fn type_tag(self) -> u8 {
        self.type_tag
    }

    pub fn page_type(self) -> Result<PageType, PageError> {
        match self.type_tag {
            1 => Ok(PageType::Internal),
            2 => Ok(PageType::Leaf),
            3 => Ok(PageType::Overflow),
            4 => Ok(PageType::Catalog),
            5 => Ok(PageType::Allocator),
            _ => Err(PageError::UnknownType),
        }
    }

    pub fn payload_length(self) -> u32 {
        self.payload_length
    }

    pub fn payload_offset(self) -> u32 {
        self.payload_offset
    }

    pub fn payload_range(
        self,
        page_size: PageSizeCandidate,
    ) -> Result<std::ops::Range<usize>, PageError> {
        if self.payload_offset != PAGE_HEADER_BYTES as u32 {
            return Err(PageError::InvalidPayloadRange);
        }
        let end = self
            .payload_offset
            .checked_add(self.payload_length)
            .ok_or(PageError::InvalidPayloadRange)?;
        if u64::from(end) > page_size.bytes() {
            return Err(PageError::InvalidPayloadRange);
        }
        let start =
            usize::try_from(self.payload_offset).map_err(|_| PageError::InvalidPayloadRange)?;
        let end = usize::try_from(end).map_err(|_| PageError::InvalidPayloadRange)?;
        Ok(start..end)
    }

    pub fn encode(self) -> Result<[u8; PAGE_HEADER_BYTES], PageError> {
        self.page_type()?;
        let id = encode_page_id(self.id)?;
        let length = self.payload_length.to_le_bytes();
        let offset = self.payload_offset.to_le_bytes();
        let fields: [&[u8]; 7] = [
            MAGIC,
            &[1, 0, 0, 0],
            &[self.type_tag],
            &[0; 3],
            &id,
            &length,
            &offset,
        ];
        let mut bytes = [0; PAGE_HEADER_BYTES];
        for (destination, source) in bytes.iter_mut().zip(fields.into_iter().flatten()) {
            *destination = *source;
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PageError> {
        if bytes.len() != PAGE_HEADER_BYTES {
            return Err(PageError::InvalidHeader);
        }
        if bytes.get(..8) != Some(MAGIC.as_slice()) {
            return Err(PageError::InvalidMagic);
        }
        if bytes.get(8..12) != Some([1, 0, 0, 0].as_slice()) {
            return Err(PageError::UnsupportedVersion);
        }
        if bytes.get(13..16) != Some([0; 3].as_slice())
            || bytes
                .get(44..)
                .is_none_or(|reserved| reserved.iter().any(|byte| *byte != 0))
        {
            return Err(PageError::InvalidHeader);
        }
        let header = Self {
            id: decode_page_id(bytes.get(16..32).ok_or(PageError::InvalidHeader)?)?,
            type_tag: *bytes.get(12).ok_or(PageError::InvalidHeader)?,
            payload_length: read_u32(bytes, 32..36)?,
            payload_offset: read_u32(bytes, 36..40)?,
        };
        header.page_type()?;
        Ok(header)
    }
}

fn read_u32(bytes: &[u8], range: std::ops::Range<usize>) -> Result<u32, PageError> {
    let bytes = bytes.get(range).ok_or(PageError::InvalidHeader)?;
    Ok(u32::from_le_bytes(
        bytes.try_into().map_err(|_| PageError::InvalidHeader)?,
    ))
}
