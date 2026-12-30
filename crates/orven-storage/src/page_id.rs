use std::num::NonZeroU64;

use orven_core::page::PageId;

use crate::PageError;

pub const PAGE_ID_BYTES: usize = 16;
pub const MAX_PAGE_SLOT: u64 = (i64::MAX as u64) / 16_384 - 1;

pub fn encode_page_id(id: PageId) -> Result<[u8; PAGE_ID_BYTES], PageError> {
    if id.slot > MAX_PAGE_SLOT {
        return Err(PageError::SlotOutOfRange);
    }
    let mut bytes = [0; PAGE_ID_BYTES];
    for (destination, source) in bytes.iter_mut().zip(
        id.slot
            .to_le_bytes()
            .into_iter()
            .chain(id.generation.get().to_le_bytes()),
    ) {
        *destination = source;
    }
    Ok(bytes)
}

pub fn decode_page_id(bytes: &[u8]) -> Result<PageId, PageError> {
    if bytes.len() != PAGE_ID_BYTES {
        return Err(PageError::InvalidIdentifierLength);
    }
    let (slot, generation) = bytes.split_at(8);
    let slot = u64::from_le_bytes(
        slot.try_into()
            .map_err(|_| PageError::InvalidIdentifierLength)?,
    );
    if slot > MAX_PAGE_SLOT {
        return Err(PageError::SlotOutOfRange);
    }
    let generation = u64::from_le_bytes(
        generation
            .try_into()
            .map_err(|_| PageError::InvalidIdentifierLength)?,
    );
    Ok(PageId {
        slot,
        generation: NonZeroU64::new(generation).ok_or(PageError::ZeroGeneration)?,
    })
}
