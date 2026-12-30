use orven_core::cancellation::CancellationToken;
use orven_core::page::PageId;
use orven_core::page::PageReader;
use std::collections::HashSet;
use std::io::Write;

use super::{TreeError, TreeReader};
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

pub struct OverflowPage<'a> {
    chunk: &'a [u8],
    next: Option<PageId>,
}

impl<'a> OverflowPage<'a> {
    pub fn encode(
        chunk: &[u8],
        next: Option<PageId>,
        page_size: PageSizeCandidate,
    ) -> Result<Vec<u8>, TreeError> {
        if chunk.is_empty() {
            return Err(TreeError::InvalidOverflowChunk);
        }
        let length = OVERFLOW_HEADER_BYTES
            .checked_add(chunk.len())
            .filter(|length| *length <= page_size.bytes() as usize - PAGE_HEADER_BYTES)
            .ok_or(TreeError::PageFull)?;
        let mut payload = Vec::new();
        payload.try_reserve_exact(length)?;
        payload.resize(length, 0);
        let mut encoder = PagePayloadEncoder::new(&mut payload);
        encoder.write_bytes(b"ORVO")?;
        encoder.write_u16(1)?;
        encoder.write_bytes(&[u8::from(next.is_some()), 0])?;
        encoder.write_u32(chunk.len() as u32)?;
        match next {
            Some(id) => encoder.write_bytes(&encode_page_id(id)?)?,
            None => encoder.write_bytes(&[0; 16])?,
        }
        encoder.write_bytes(chunk)?;
        Ok(payload)
    }

    pub fn decode(payload: &'a [u8]) -> Result<Self, TreeError> {
        if payload.len() < OVERFLOW_HEADER_BYTES || payload.len() > 16384 - PAGE_HEADER_BYTES {
            return Err(TreeError::MalformedOverflow);
        }
        let mut decoder = PagePayloadDecoder::new(payload);
        if decoder.read_bytes(4)? != b"ORVO" {
            return Err(TreeError::MalformedOverflow);
        }
        if decoder.read_u16()? != 1 {
            return Err(TreeError::UnsupportedVersion);
        }
        let has_next = *decoder
            .read_bytes(1)?
            .first()
            .ok_or(TreeError::MalformedOverflow)?;
        if decoder.read_bytes(1)? != [0] {
            return Err(TreeError::MalformedOverflow);
        }
        let length = decoder.read_u32()? as usize;
        let next_bytes = decoder.read_bytes(16)?;
        let next = match has_next {
            0 if next_bytes.iter().all(|byte| *byte == 0) => None,
            1 => Some(decode_page_id(next_bytes)?),
            _ => return Err(TreeError::MalformedOverflow),
        };
        if length == 0 || OVERFLOW_HEADER_BYTES.checked_add(length) != Some(payload.len()) {
            return Err(TreeError::MalformedOverflow);
        }
        let chunk = decoder.read_bytes(length)?;
        Ok(Self { chunk, next })
    }

    pub fn chunk(&self) -> &'a [u8] {
        self.chunk
    }
    pub fn next_page(&self) -> Option<PageId> {
        self.next
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverflowReadLimits {
    maximum_bytes: u64,
    maximum_pages: u32,
}

impl OverflowReadLimits {
    pub fn new(maximum_bytes: u64, maximum_pages: u32) -> Result<Self, TreeError> {
        if maximum_bytes == 0
            || maximum_bytes > MAX_OVERFLOW_BYTES
            || maximum_pages == 0
            || maximum_pages > MAX_OVERFLOW_PAGES
        {
            return Err(TreeError::InvalidLimits);
        }
        Ok(Self {
            maximum_bytes,
            maximum_pages,
        })
    }
}

impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    fn check_overflow_request(
        &self,
        descriptor: OverflowDescriptor,
        limits: OverflowReadLimits,
        cancellation: &CancellationToken,
    ) -> Result<usize, TreeError> {
        cancellation.check()?;
        descriptor.check_page_size(self.page_size())?;
        if descriptor.byte_length > limits.maximum_bytes
            || descriptor.page_count > limits.maximum_pages
        {
            return Err(TreeError::OverflowLimit);
        }
        usize::try_from(descriptor.byte_length).map_err(|_| TreeError::OverflowLimit)
    }

    pub fn read_overflow(
        &self,
        descriptor: OverflowDescriptor,
        limits: OverflowReadLimits,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u8>, TreeError> {
        let length = self.check_overflow_request(descriptor, limits, cancellation)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length)?;
        self.copy_overflow_checked(descriptor, cancellation, &mut bytes)?;
        Ok(bytes)
    }

    pub fn copy_overflow_to(
        &self,
        descriptor: OverflowDescriptor,
        limits: OverflowReadLimits,
        cancellation: &CancellationToken,
        writer: &mut impl Write,
    ) -> Result<u64, TreeError> {
        self.check_overflow_request(descriptor, limits, cancellation)?;
        self.copy_overflow_checked(descriptor, cancellation, writer)
    }

    fn copy_overflow_checked(
        &self,
        descriptor: OverflowDescriptor,
        cancellation: &CancellationToken,
        writer: &mut impl Write,
    ) -> Result<u64, TreeError> {
        let mut visited = HashSet::new();
        visited.try_reserve(descriptor.page_count as usize)?;
        let mut id = descriptor.first;
        let mut written = 0u64;
        let maximum_chunk =
            self.page_size().bytes() - PAGE_HEADER_BYTES as u64 - OVERFLOW_HEADER_BYTES as u64;
        for index in 0..descriptor.page_count {
            cancellation.check()?;
            if !visited.insert(id.slot) {
                return Err(TreeError::AtPage {
                    page: id,
                    source: Box::new(TreeError::Cycle),
                });
            }
            let page = self.read_frame(id, cancellation)?;
            let next = (|| {
                if page.header().page_type()? != crate::PageType::Overflow {
                    return Err(TreeError::NodeType);
                }
                let overflow = OverflowPage::decode(page.payload())?;
                if overflow
                    .next
                    .is_some_and(|next| visited.contains(&next.slot))
                {
                    return Err(TreeError::Cycle);
                }
                let after = written
                    .checked_add(overflow.chunk.len() as u64)
                    .filter(|count| *count <= descriptor.byte_length)
                    .ok_or(TreeError::OverflowLengthMismatch)?;
                let remaining = descriptor.byte_length - after;
                let pages_left = u64::from(descriptor.page_count - index - 1);
                if remaining < pages_left
                    || remaining > pages_left * maximum_chunk
                    || overflow.next.is_some() != (pages_left != 0)
                {
                    return Err(TreeError::OverflowLengthMismatch);
                }
                cancellation.check()?;
                writer
                    .write_all(overflow.chunk)
                    .map_err(TreeError::Output)?;
                written = after;
                Ok(overflow.next)
            })()
            .map_err(|source| TreeError::AtPage {
                page: id,
                source: Box::new(source),
            })?;
            if let Some(next) = next {
                id = next;
            }
        }
        cancellation.check()?;
        if written != descriptor.byte_length {
            return Err(TreeError::OverflowLengthMismatch);
        }
        Ok(written)
    }
}
