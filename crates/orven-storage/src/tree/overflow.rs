use orven_core::page::PageId;

use super::TreeError;
use crate::{
    PAGE_HEADER_BYTES, PagePayloadDecoder, PagePayloadEncoder, PageSizeCandidate, decode_page_id,
    encode_page_id,
};

pub const OVERFLOW_DESCRIPTOR_BYTES: usize = 32;
pub const OVERFLOW_HEADER_BYTES: usize = 28;
pub const MAX_OVERFLOW_BYTES: u64 = 1_073_741_824;
pub const MAX_OVERFLOW_PAGES: u32 = 262_144;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverflowDescriptor {
    first: PageId,
    byte_length: u64,
    page_count: u32,
}

impl OverflowDescriptor {
    pub fn new(first: PageId, byte_length: u64, page_count: u32) -> Result<Self, TreeError> {
        encode_page_id(first)?;
        let maximum_chunk = 16384 - PAGE_HEADER_BYTES as u64 - OVERFLOW_HEADER_BYTES as u64;
        if byte_length == 0
            || byte_length > MAX_OVERFLOW_BYTES
            || page_count == 0
            || page_count > MAX_OVERFLOW_PAGES
            || u64::from(page_count) > byte_length
            || byte_length > u64::from(page_count) * maximum_chunk
        {
            return Err(TreeError::InvalidOverflowDescriptor);
        }
        Ok(Self {
            first,
            byte_length,
            page_count,
        })
    }

    pub fn first_page(self) -> PageId {
        self.first
    }
    pub fn byte_length(self) -> u64 {
        self.byte_length
    }
    pub fn page_count(self) -> u32 {
        self.page_count
    }

    pub fn check_page_size(self, page_size: PageSizeCandidate) -> Result<(), TreeError> {
        let maximum_chunk =
            page_size.bytes() - PAGE_HEADER_BYTES as u64 - OVERFLOW_HEADER_BYTES as u64;
        if self.byte_length > u64::from(self.page_count) * maximum_chunk {
            return Err(TreeError::MalformedOverflow);
        }
        Ok(())
    }

    pub fn encode(self) -> Result<[u8; OVERFLOW_DESCRIPTOR_BYTES], TreeError> {
        let mut bytes = [0; OVERFLOW_DESCRIPTOR_BYTES];
        let mut encoder = PagePayloadEncoder::new(&mut bytes);
        encoder.write_bytes(&encode_page_id(self.first)?)?;
        encoder.write_u64(self.byte_length)?;
        encoder.write_u32(self.page_count)?;
        encoder.write_u32(0)?;
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, TreeError> {
        if bytes.len() != OVERFLOW_DESCRIPTOR_BYTES {
            return Err(TreeError::MalformedOverflow);
        }
        let mut decoder = PagePayloadDecoder::new(bytes);
        let first = decode_page_id(decoder.read_bytes(16)?)?;
        let length = decoder.read_u64()?;
        let count = decoder.read_u32()?;
        if decoder.read_u32()? != 0 {
            return Err(TreeError::MalformedOverflow);
        }
        Self::new(first, length, count).map_err(|_| TreeError::MalformedOverflow)
    }
}
