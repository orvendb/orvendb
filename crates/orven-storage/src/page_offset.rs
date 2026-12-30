use std::ops::Range;

use crate::{MAX_PAGE_SLOT, PageError, PageSizeCandidate};

pub fn checked_page_range(
    page_index: u64,
    page_size: PageSizeCandidate,
    file_length: u64,
) -> Result<Range<u64>, PageError> {
    if page_index > MAX_PAGE_SLOT {
        return Err(PageError::SlotOutOfRange);
    }
    let start = page_index
        .checked_mul(page_size.bytes())
        .ok_or(PageError::OffsetOverflow)?;
    let end = start
        .checked_add(page_size.bytes())
        .filter(|end| *end <= i64::MAX as u64)
        .ok_or(PageError::OffsetOverflow)?;
    if end > file_length || file_length > i64::MAX as u64 {
        return Err(PageError::OutsideFile);
    }
    Ok(start..end)
}
