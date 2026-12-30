use crate::{PageError, PageSizeCandidate};

pub fn seal_page(bytes: &mut [u8], page_size: PageSizeCandidate) -> Result<(), PageError> {
    let checksum = checksum(bytes, page_size)?;
    bytes
        .get_mut(40..44)
        .ok_or(PageError::InvalidPageLength)?
        .copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn verify_page_checksum(bytes: &[u8], page_size: PageSizeCandidate) -> Result<(), PageError> {
    let expected = checksum(bytes, page_size)?;
    let encoded = bytes.get(40..44).ok_or(PageError::InvalidPageLength)?;
    let actual = u32::from_le_bytes(
        encoded
            .try_into()
            .map_err(|_| PageError::InvalidPageLength)?,
    );
    if actual != expected {
        return Err(PageError::ChecksumMismatch);
    }
    Ok(())
}

fn checksum(bytes: &[u8], page_size: PageSizeCandidate) -> Result<u32, PageError> {
    if u64::try_from(bytes.len()).map_err(|_| PageError::InvalidPageLength)? != page_size.bytes() {
        return Err(PageError::InvalidPageLength);
    }
    let (prefix, remainder) = bytes.split_at(40);
    let (_, suffix) = remainder.split_at(4);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(prefix);
    hasher.update(&[0; 4]);
    hasher.update(suffix);
    Ok(hasher.finalize())
}
